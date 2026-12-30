// Scoped to the bundled, offscreen panel document. It cannot call lab_request.
(() => {
  if (window !== window.top || location.pathname !== '/overlay-panel.html') return;
  const {core,event}=window.__TAURI__;
  const tell=(name,value=null)=>core.invoke('panel_event',{name,value});
  const callbacks=new Map();
  const listening=event.listen('neuralframe-panel',({payload})=>{
    callbacks.get(payload.name)?.(payload.value);
  });
  Object.defineProperty(window,'overlayRuntime',{value:Object.freeze({
    onPreferences:fn=>callbacks.set('lab-overlay-preferences',fn),
    onStatus:fn=>callbacks.set('lab-overlay-status',fn),
    setControl:command=>tell('control',command),
    resize:height=>tell('resize',height)
  })});
  document.addEventListener('DOMContentLoaded',async()=>{
    await listening;
    const panel=document.querySelector('#panel');
    if (!panel) return;
    const measure=()=>tell('resize',Math.ceil(panel.getBoundingClientRect().height));
    await measure();
    await tell('ready');
    // Hidden WebView2 windows may throttle requestAnimationFrame. Listen for
    // real content changes so an idle or disconnected panel needs no timer.
    let pending=false;
    new MutationObserver(()=>{
      if (pending) return;
      pending=true;
      queueMicrotask(()=>{
        pending=false;
        measure();
        tell('paint');
      });
    }).observe(panel,{attributes:true,childList:true,subtree:true,characterData:true});
  },{once:true});
})();
