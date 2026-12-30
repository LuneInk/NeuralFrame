// Runs in a closure with the same bridge factory as Electron's sandbox.
if (window === window.top && (['http://tauri.localhost','https://tauri.localhost','tauri://localhost'].includes(location.origin) || location.origin === devOrigin)) {
  const {core, event} = window.__TAURI__;
  // Tauri 2 has two transports. For small read-only calls use its WebView2
  // message path to avoid a fetch per call. The same lab_request handler,
  // window checks, request tickets and Tauri callbacks apply to both paths.
  const post = typeof window.ipc?.postMessage === 'function' && window.ipc.postMessage.bind(window.ipc);
  const stringify = JSON.stringify;
  const unregister = window.__TAURI_INTERNALS__?.unregisterCallback;
  const register = core.transformCallback;
  const directReads = post && typeof register === 'function' && typeof unregister === 'function'
    ? new Set(['boot', 'settings', 'art-status', 'overlay-bridge']) : null;
  function read(channel) {
    return new Promise((resolve, reject) => {
      let callback, error;
      try {
        callback = register(value => { unregister(error); resolve(value); }, true);
        error = register(reason => { unregister(callback); reject(reason); }, true);
        post(stringify({
          __proto__: null,
          cmd: 'lab_request', callback, error,
          payload: {channel, args: [], omitted: []},
          __TAURI_INVOKE_KEY__: invokeKey,
        }));
      } catch (reason) {
        if (callback !== undefined) unregister(callback);
        if (error !== undefined) unregister(error);
        reject(reason);
      }
    });
  }
  const handlers = new Map();
  const listening = event.listen('neuralframe', ({payload:{channel,value}}) => {
    if (channel === 'native-drop' || channel === 'native-hover') {
      window.dispatchEvent(new CustomEvent(channel.replace('native-', 'neuralframe-'), {detail:value}));
      return;
    }
    for (const cb of handlers.get(channel) || []) {
      try { cb(undefined, value); } catch (err) { console.error(err); }
    }
  });
  const ipcRenderer = {
    async invoke(channel,...args) {
      while (args.length && args[args.length-1] === undefined) args.pop();
      await listening;
      try {
        if (!args.length && directReads?.has(channel)) {
          return await read(channel);
        }
        // JSON encodes undefined array members as null. A missing optional
        // argument must stay distinct from an explicit clear/reset request.
        const omitted = [];
        for (let i = 0; i < args.length; i++) if (args[i] === undefined) omitted.push(i);
        return await core.invoke('lab_request',{channel,args,omitted});
      } catch (e) {
        throw new Error(typeof e === 'string' ? e : e?.message || 'Native request failed');
      }
    },
    on(channel,listener) {
      if (!handlers.has(channel)) handlers.set(channel,new Set());
      handlers.get(channel).add(listener);
    },
    removeListener(channel,listener) { handlers.get(channel)?.delete(listener); },
  };
  exposeNeuralFrame({
    contextBridge: {exposeInMainWorld(name, api) {
      Object.defineProperty(window,name,{value:Object.freeze(api),enumerable:true});
    }},
    ipcRenderer,
    // WebView2 reports dropped paths as native events; never trust a File name
    // or a renderer-provided path property for this operation.
    webUtils: {getPathForFile(){return null;}},
  });
  document.addEventListener('mousedown',e=>{
    if (e.button === 0 && e.detail === 1 && e.target.closest('.titlebar') &&
        !e.target.closest('button, a, input, .window-controls')) {
      e.preventDefault();
      void ipcRenderer.invoke('window','drag');
    }
  });
  Object.defineProperty(window,'__NEURALFRAME_DESKTOP__',{value:'tauri'});
}
