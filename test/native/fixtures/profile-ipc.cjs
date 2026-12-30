'use strict';
// An independent copy of the Electron renderer contract for the WebView test.
// This process receives only temporary paths, never loads a native binding and
// has no desktop, network, dialog or shell implementation.
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const {createRequire} = require('node:module');

async function run() {
  const {profile,calls,runtime} = JSON.parse(fs.readFileSync(0,'utf8'));
  // Import exactly the same licensed payload and C++ plugin as the live app.
  process.resourcesPath = runtime;
  const root = path.resolve(__dirname,'../../..');
  const main = path.join(root,'main.js');
  const load = createRequire(main);
  const handlers = new Map();
  let lab;
  const sender = {isDestroyed:()=>false, send(){}};
  const desktop = {
    app:{
      isPackaged:true, setAppUserModelId(){}, whenReady:()=>({then(){}}),
      on(){}, getPath:()=>profile
    },
    BrowserWindow:{fromWebContents:()=>null},
    ipcMain:{handle:(name,fn)=>handlers.set(name,fn)},
    ipcRenderer:{invoke:(name,...args)=>handlers.get(name)({sender},...args)},
    contextBridge:{exposeInMainWorld:(_name,value)=>{lab=value;}},
    // On Windows the shipped Electron host offers DPAPI. No key material is
    // supplied and the comparison never configures a credential.
    safeStorage:{isEncryptionAvailable:()=>true},
    net:{fetch(){throw Error('Unexpected online request');}}
  };
  const context = vm.createContext({
    require:name=>name==='electron'?desktop:load(name), __dirname:root,
    process, console:new console.Console(process.stderr), Buffer,
    clearTimeout,setTimeout,setImmediate,clearImmediate,URL,AbortController
  });
  for (const file of [main,path.join(root,'preload.js')]) {
    vm.runInContext(fs.readFileSync(file,'utf8'),context,{filename:file});
  }
  // Electron registers its overlay handlers only after app.whenReady.
  // Load the same module here without opening a window, tray or live pipe.
  load('./src/overlay-ipc')({app:desktop.app,ipcMain:desktop.ipcMain,window:()=>null});
  // React requests the library at mount. This also establishes the set of
  // known games used to enrich recents and the list of active scan roots.
  await lab.library();
  const values = [];
  for (const [name,...args] of calls) {
    try { values.push({value:structuredClone(await lab[name](...args))}); }
    catch (error) { values.push({error:error.message}); }
  }
  process.stdout.write(JSON.stringify(values));
}
run().catch(error=>{console.error(error);process.exitCode=1;});
