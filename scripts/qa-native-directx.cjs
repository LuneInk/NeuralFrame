'use strict';
// The smoke build opens F8 in its own hidden host. The profile, ReShade
// configuration and the two D3D devices are local to this test.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const runHost = require('node:util').promisify(require('node:child_process').execFile);
const {setTimeout:delay} = require('node:timers/promises');
const {prepareSmokeTest,prepareHost} = require('./test-overlay-repaint.cjs');
const profileName = require('../package.json').distribution.userDataDirectory+'-Native';

async function exercisePanel(page,green) {
  await page.waitForFunction(async()=>{
    const state=(await window.lab.overlayBridge()).value;
    return state?.connected && state.game;
  },undefined,{polling:100,timeout:6500});
  let panel;
  for (let i=0;i<50&&!panel;i++) {
    panel=page.context().pages().find(p=>p.url().endsWith('/overlay-panel.html'));
    if (!panel) await delay(60);
  }
  assert.ok(panel,'F8 WebView2 opened by the C++ add-on');
  await panel.waitForSelector('#panel[data-overlay-hotkey]',{state:'attached',timeout:4000});
  // Mark this specific webview frame. A waiting message, a blank panel,
  // ReShade's splash or the previous connection must not pass the test.
  await panel.evaluate(green=>{
    const mark=document.querySelector('#nf-dx-marker')||document.createElement('span');
    mark.id='nf-dx-marker';
    mark.style.cssText='position:fixed;left:142px;top:8px;width:64px;height:38px;z-index:2147483647;opacity:1;background:'+
      (green?'#00ff00':'#ff00ff');
    document.body.append(mark);
    document.querySelector('#panel').dataset.qaMarker=String(green);
    if (document.elementFromPoint(165,25)!==mark) throw Error('F8 marker is obscured');
  },green);

  // Toggle effects only in this disposable host. Discard the local click's
  // optimistic state, then wait for a fresh C++ status packet to update it.
  const selector='input[data-live-id="0"]:enabled';
  await panel.waitForSelector(selector,{state:'attached',timeout:3500});
  const value=await panel.evaluate(selector=>{
    const fx=document.querySelector(selector);
    const old=fx.checked;
    fx.click();
    fx.checked=old;
    return !old;
  },selector);
  await panel.waitForFunction(({selector,value})=>document.querySelector(selector)?.checked===value,
    {selector,value},{polling:100,timeout:4000});
}

function checkFrame(dir,green,noFence) {
  const logFile=fs.readdirSync(dir).find(f=>f.toLowerCase().endsWith('.log'));
  assert.ok(logFile,'ReShade created its own log');
  const log=fs.readFileSync(path.join(dir,logFile),'utf8');
  assert.match(log,/LAB_STATUS epoch=/);
  assert.match(log,/LAB_LIVE_COMMAND_APPLIED/);
  assert.match(log,/LAB_SMOKE_SHARED_SURFACE_DRAWN/);
  if (noFence) assert.match(log,/LAB_SMOKE_FENCE_UNAVAILABLE/);
  const bmp=fs.readFileSync(path.join(dir,'native-overlay.bmp'));
  const offset=bmp.readUInt32LE(10);
  assert.equal(bmp.readInt32LE(18),800);
  assert.equal(bmp.readInt32LE(22),-1200);
  assert.equal(bmp.length,offset+800*1200*4);
  let matches=0;
  for (let i=offset;i<bmp.length;i+=4) {
    if (green ? bmp[i]<10 && bmp[i+1]>245 && bmp[i+2]<10
              : bmp[i]>245 && bmp[i+1]<10 && bmp[i+2]>245) matches++;
  }
  if (matches<=500) {
    const sample=offset+(25*800+165)*4;
    console.error('DirectX sample (BGRA):',bmp.subarray(sample,sample+4),
      log.split(/\r?\n/).filter(l=>/LAB_STATUS|LAB_SMOKE_|ERROR/.test(l)).slice(-8));
  }
  assert.ok(matches>500,'F8 WebView2 marker missing from captured DirectX surface, matched '+matches+' pixels');
  return matches;
}

module.exports=async function checkDirectX(run,tmp) {
  const inputs=prepareSmokeTest(true);
  const profile=path.join(tmp,profileName);
  fs.mkdirSync(profile);
  fs.writeFileSync(path.join(profile,'library.json'),JSON.stringify({closeToTray:false,lang:'zh'}));
  await run(async page=>{
    for (const [api,noFence,green] of [['d3d11',false,true],['d3d12',false,false],['d3d12',true,true]]) {
      const dir=fs.mkdtempSync(path.join(tmp,'nf-'+api+'-'));
      const host=prepareHost(inputs,api,dir);
      const env={...process.env,DLSS_LAB_SMOKE_PROFILE:profile,DLSS_LAB_SMOKE_LIVE:'1'};
      if (noFence) env.DLSS_LAB_SMOKE_NO_FENCE='1';
      else delete env.DLSS_LAB_SMOKE_NO_FENCE;
      // Always let the child exit before the runner releases its directory.
      const [processResult,panelResult]=await Promise.allSettled([
        runHost(host,[],{cwd:dir,windowsHide:true,timeout:45000,env}),
        exercisePanel(page,green)
      ]);
      if (processResult.status==='rejected') throw processResult.reason;
      if (panelResult.status==='rejected') throw panelResult.reason;
      const matches=checkFrame(dir,green,noFence);
      await page.waitForFunction(async()=>!(await window.lab.overlayBridge()).value?.connected,
        undefined,{polling:100,timeout:4000});
      console.log('PASS',api,noFence?'without an upload fence':'with standard upload',
        'Rust WebView2 ↔ C++ F8, effects confirmed, captured marker pixels',matches);
    }
  },profile);
};
