'use strict';
// A simulated, local add-on. Verify both directions over the production pipe
// without loading the add-on, attaching to a game or sending OS-level input.
const fs = require('node:fs');
const net = require('node:net');
const path = require('node:path');
const assert = require('node:assert/strict');
const {once} = require('node:events');
const {setTimeout:delay} = require('node:timers/promises');
const protocol = require('../src/overlay-protocol');

async function until(test, description, attempts=130) {
  for (let i=0;i<attempts;i++) {
    const answer=await test();
    if (answer) return answer;
    await delay(100);
  }
  throw Error('Timed out: ' + description);
}

module.exports = async function exercisePanel(page,profile) {
  const endpoint=path.join(profile,'overlay-bridge.endpoint');
  await until(()=>fs.existsSync(endpoint),'native panel endpoint');
  const token=fs.readFileSync(endpoint,'utf8');
  assert.match(token,/^[a-f0-9]{32}$/);
  const panelPage=()=>page.context().pages().find(p=>p.url().endsWith('/overlay-panel.html'));
  assert.equal(panelPage(),undefined,'do not load a second webview until an add-on connects');
  const socket=net.connect('\\\\.\\pipe\\'+path.basename(profile)+'-overlay-'+token);
  let pending=Buffer.alloc(0),failure,hello=false,visible=false,frameCount=0;
  const commands=[];
  const status=(epoch,extra={})=>{
    const data=Buffer.from(JSON.stringify({epoch,effects:true,tools:[],...extra}));
    const header=Buffer.alloc(8);
    header.writeUInt32LE(0x31534c44,0);
    header.writeUInt32LE(data.length,4);
    socket.write(Buffer.concat([header,data]));
  };
  const input=(action,x=0,y=0,value=0)=>{
    const packet=Buffer.alloc(20);
    [protocol.INPUT_MAGIC,action,x,y,value].forEach((n,i)=>packet.writeInt32LE(n,i*4));
    socket.write(packet);
  };
  socket.on('error',err=>{failure=err;});
  socket.on('data',chunk=>{
    try {
      pending=Buffer.concat([pending,chunk]);
      while (pending.length>=24) {
        const type=pending.readUInt32LE(0);
        if (type===protocol.FRAME_MAGIC) {
          const seq=pending.readUInt32LE(8),width=pending.readUInt32LE(12);
          const height=pending.readUInt32LE(16),size=pending.readUInt32LE(20);
          assert.equal(width,protocol.WIDTH);
          assert.ok(height>=54 && height<=protocol.MAX_HEIGHT);
          assert.equal(size,width*height*4);
          if (pending.length<24+size) break;
          const frame=pending.subarray(24,24+size);
          let colored=0;
          for(let i=0;i<frame.length;i+=4*11) if(frame[i+3]>64 && frame[i]!==frame[i+2]) colored++;
          visible ||= colored>200;
          frameCount++;
          pending=pending.subarray(24+size);
          input(0,0,0,seq);
        } else {
          if (type===0x31484c44) hello=true;
          else if (type===0x31434c44) commands.push({
            epoch:pending.readUInt32LE(8),id:pending.readUInt32LE(12),
            kind:pending.readUInt32LE(16),value:pending.readFloatLE(20)
          });
          else throw Error('Unknown overlay reply: '+type.toString(16));
          pending=pending.subarray(24);
        }
      }
    } catch(err){failure=err;socket.destroy();}
  });
  const check=()=>{if(failure)throw failure;};
  try {
    await once(socket,'connect');
    input(0,0,0,protocol.HELLO_VALUE);
    status(41);
    const panel=await until(()=>{check();return panelPage();},'hidden WebView2');
    panel.setDefaultTimeout(8000);
    panel.on('pageerror',error=>{failure=error;});
    panel.on('console',msg=>{if(msg.type()==='error') console.error('Panel:',msg.text().slice(0,240));});
    await until(()=>{check();return hello && visible;},'first non-blank RGBA frame');
    const result=await page.evaluate(()=>window.lab.overlayBridge());
    assert.equal(result.value?.connected,true);
    assert.equal(result.value?.game,true);
    assert.equal(await panel.evaluate(async()=>{
      try {await window.__TAURI__.core.invoke('lab_request',{channel:'boot',args:[]});return false;}
      catch {return true;}
    }),true,'panel has no game-management permissions');
    async function click(selector) {
      const rect=await panel.evaluate(selector=>{
        const r=document.querySelector(selector)?.getBoundingClientRect();
        return r && [r.x+r.width/2,r.y+r.height/2,r.width,r.height];
      },selector);
      assert.ok(rect && rect[2] && rect[3], 'Missing control '+selector);
      for(const action of [1,2,3]) input(action,Math.round(rect[0]),Math.round(rect[1]));
    }
    await click('[data-overlay-tab="fx"]');
    await until(async()=>{check();return panel.evaluate(()=>document.querySelector('[data-overlay-tab="fx"]')?.getAttribute('aria-selected')==='true');},'input selects FX tab',45);
    await click('.ol-live-toggle:has([data-live-id="0"])');
    await until(()=>{check();return commands.length>0;},'returned panel command',50);
    assert.deepEqual(commands[0],{epoch:41,id:0,kind:3,value:0});
    // Like the native add-on, send a read-only master switch, integer
    // resolution, signed tri-state choices and fractional sliders.
    const feedTools=[
      [0,1,1,1],[50,100,1,95],[0,1,.01,.25],[-2,2,.01,1],[-2,2,.01,1],
      [-1,1,1,-1],[-1,1,1,0],[0,2,1,0],[-1,1,1,0],[50,1000,1,203],[0,1,.01,0],[0,1,.01,.04]
    ].map(([min,max,step,value],i)=>({id:301+i,kind:i?0:1,min,max,step,value,available:i!==0,
      effect:'Feeder 1.17.0',name:'Control '+i}));
    status(42,{feedTools,feedReason:'',feedPresent:true});
    const fed=async()=>{check();return panel.evaluate(()=>{
      const tool=id=>document.querySelector('[data-live-id="'+id+'"]');
      return tool(301)?.disabled && Number(tool(302)?.value)===95 && !tool(312)?.disabled;
    });};
    await until(fed,'Feeder status including the last control',50);
    const saved=await page.evaluate(()=>window.lab.overlayPreferences());
    assert.equal(saved.ok,true);
    const write=patch=>page.evaluate(p=>window.lab.saveOverlayPreferences(p),patch);
    try {
      assert.equal((await write({hotkey:{key:118,mods:0}})).ok,false);
      assert.equal((await write({theme:'purple',hotkey:{key:120,mods:0}})).ok,true);
      const themed=()=>panel.evaluate(()=>{
        const root=document.querySelector('#panel');
        return root?.dataset.overlayTheme==='purple' && root.dataset.overlayHotkey==='F9';
      });
      await until(themed,'updated theme and shortcut',50);
      // The game is idle. A reloaded panel must recover its last state
      // without waiting for another packet or another preference change.
      await panel.reload({waitUntil:'domcontentloaded'});
      await until(fed,'restored Feeder after panel reload',60);
      await until(themed,'restored shortcut after panel reload',50);
      await click('[data-overlay-tab="feed"]');
      await until(()=>panel.evaluate(()=>!document.querySelector('[data-overlay-pane="feed"]')?.hidden),'Feeder tab',45);
      await panel.evaluate(()=>{
        const number=document.querySelector('input[type="number"][data-live-id="302"]');
        number.value='79';
        number.dispatchEvent(new Event('change',{bubbles:true}));
      });
      await until(()=>{check();return commands.length>=2;},'Feeder control response',50);
      assert.deepEqual(commands[1],{epoch:42,id:302,kind:0,value:79});

      // Alternate tabs while WebView2 is capturing. In older builds a
      // screenshot briefly resized the document to 1x1 and clicks went to
      // the HTML element even when the last rendered frame looked correct.
      const tabs=await panel.evaluate(()=>{
        window.panelInputSamples=[];
        document.addEventListener('pointerdown',e=>window.panelInputSamples.push({
          tab:e.target.closest('[data-overlay-tab]')?.dataset.overlayTab,
          width:innerWidth,height:innerHeight
        }),true);
        return Object.fromEntries(['fx','feed'].map(id=>{
          const r=document.querySelector('[data-overlay-tab="'+id+'"]').getBoundingClientRect();
          return [id,[Math.round(r.x+r.width/2),Math.round(r.y+r.height/2)]];
        }));
      });
      const expected=Array.from({length:20},(_,i)=>i%2?'feed':'fx');
      for(const id of expected){
        for(const action of [1,2,3])input(action,...tabs[id]);
        await delay(18);
      }
      await until(async()=>{check();return (await panel.evaluate(()=>window.panelInputSamples.length))>=expected.length;},'all tab presses delivered',45);
      const samples=await panel.evaluate(()=>window.panelInputSamples);
      assert.deepEqual(samples.map(s=>s.tab),expected,JSON.stringify(samples));
      assert.ok(samples.every(s=>s.width===protocol.WIDTH&&s.height===protocol.MAX_HEIGHT),JSON.stringify(samples));
    } finally {
      assert.equal((await write(saved.value)).ok,true);
    }
    console.log('Panel connection, RGBA frames, FX, Feeder, preferences, reload and isolated privileges passed',frameCount);
    check();
  } catch(error) {
    console.error('Panel diagnostics:',{hello,frameCount,visible,commands:commands.length,reason:failure?.message});
    const panel=panelPage();
    if(panel)console.error(await panel.evaluate(()=>({title:document.title,bridge:typeof window.overlayRuntime,
      text:document.body.innerText.slice(0,220),box:document.querySelector('#panel')?.getBoundingClientRect().toJSON()})).catch(()=>null));
    throw error;
  } finally {socket.destroy();}
  await until(async()=>!(await page.evaluate(()=>window.lab.overlayBridge())).value?.connected,'panel disconnected',35);
};
