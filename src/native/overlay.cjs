'use strict';
const {EventEmitter}=require('node:events');
const {MAX_HEIGHT}=require('../overlay-protocol');

// The transport in overlay-bridge.js owns connection policy, input validation
// and session-scoped control values. This surface owns only the panel UI.
function createSurface({engine,send,callDesktop}) {
  const view = new EventEmitter();
  const state = new Map();
  let connected=false, opened=false, ready=false, busy=false, dirty=false;
  let closed=false, height=900, generation=0, failures=0;
  let scheduled, settle, opening;
  const deliver = (name,value)=>send({kind:'panel',name,value});
  const repaint = () => {
    if (closed || !connected || !opened || !ready) return;
    dirty=true;
    if (busy || scheduled) return;
    scheduled=setTimeout(async()=>{
      scheduled=null;
      if (!dirty || closed || !connected) return;
      dirty=false;
      busy=true;
      const ticket=generation;
      try {
        const png=await callDesktop('panel-capture',{height});
        if (!closed && connected && ticket===generation) {
          const bytes=Buffer.from(png,'base64');
          view.emit('frame',seq=>engine.overlayFrame(bytes,seq>>>0));
          failures=0;
        }
      } catch (error) {
        if (closed || !connected || ticket!==generation) return;
        if (!failures) console.warn('Overlay frame:',error.message);
        if (++failures<=3) dirty=true;
        else view.emit('render-process-gone',null,{reason:'panel capture failed'});
      } finally {
        busy=false;
        if (dirty) repaint();
      }
    },34);
  };
  function sync() {
    if (!opened || !ready || !connected || closed) return;
    for (const [name,value] of state) deliver(name,value);
    repaint();
  }
  return Object.assign(view,{
    webContents:view,
    isDestroyed:()=>closed,
    connect() {
      if (closed) return;
      connected=true;
      generation++;
      failures=0;
      if (opened) return sync();
      if (opening) return;
      opening=callDesktop('panel-open',{}).then(()=>{
        opened=true;
        sync();
      },error=>{
        if (!closed) view.emit('render-process-gone',null,{reason:error.message});
      }).finally(()=>{opening=null;});
    },
    disconnect() {
      connected=false;
      generation++;
      dirty=false;
      clearTimeout(scheduled);
      clearTimeout(settle);
      scheduled=null;
      if (ready && opened && !closed) deliver('lab-overlay-status',null);
    },
    receive(name,value) {
      if (closed) return;
      if (name==='ready') {
        ready=true;
        sync();
      } else if (name==='resize' || (name==='control' && connected && ready)) {
        view.emit('lab-overlay-'+name,{sender:view},value);
      } else if (name==='paint') repaint();
    },
    send(name,value) {
      if (closed) return;
      state.set(name,value);
      if (connected && ready && opened) {
        deliver(name,value);
        repaint();
      }
    },
    resize(value) {
      if (Number.isInteger(value) && value>=54 && value<=MAX_HEIGHT) {
        height=value;
        repaint();
      }
    },
    sendInputEvent(input) {
      if (!opened || !ready || closed) return;
      if (connected || input.type==='mouseUp') deliver('input',input);
      repaint();
      clearTimeout(settle);
      if (connected) settle=setTimeout(repaint,200);
    },
    invalidate:repaint,
    destroy() {
      if (closed) return;
      view.disconnect();
      closed=true;
      state.clear();
      if (opened) deliver('close',null);
    },
  });
}
module.exports={createSurface};
