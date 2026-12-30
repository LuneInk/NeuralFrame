'use strict';
// Reference desktop adapter for test/native/bridge.cjs. Only the test driver
// connects over stdio. The Windows application does not launch this process.
const { EventEmitter } = require('node:events');
const { Console } = require('node:console');
const { createInterface } = require('node:readline');
const { matchesArtwork, present } = require('./artwork.cjs');
const path = require('node:path');
const fs = require('node:fs');

const [runtime, executable] = process.argv.slice(2);
if (!runtime || !executable || !path.isAbsolute(runtime) || !path.isAbsolute(executable) ||
    !process.env.NEURALFRAME_USER_DATA || !path.isAbsolute(process.env.NEURALFRAME_USER_DATA)) {
  throw Error('Missing paths for the desktop compatibility fixture');
}
process.env.NEURALFRAME_USE_RUST = '1';
process.env.NEURALFRAME_NATIVE_TRANSFER = '1';
// Worker threads inherit the same hardware source as the desktop.
process.env.NEURALFRAME_NATIVE_HARDWARE = '1';
process.resourcesPath = runtime;
global.console = new Console(process.stderr, process.stderr);
const {engine} = require('../core/native-engine');
const profile = process.env.NEURALFRAME_USER_DATA;
const paths = {userData:profile, appData:path.dirname(profile), exe:executable,
  downloads:process.env.NEURALFRAME_DOWNLOADS || profile,
  documents:process.env.NEURALFRAME_DOCUMENTS || profile};
const handlers = new Map();
const waiting = new Map();
let nextRequest = 1;
let closed = false;
let active = false;
let display;
let bounds = {width:1440,height:900,x:0,y:0,maximized:false};

function send(message, callback) {
  if (process.stdout.destroyed) return;
  process.stdout.write(JSON.stringify(message) + '\n', callback);
}

function callDesktop(op, value) {
  if (closed) return Promise.reject(Error('Desktop is closing'));
  return new Promise((resolve,reject) => {
    const key = nextRequest++;
    waiting.set(key, {resolve,reject});
    try { send({kind:'host',key,op,value}); }
    catch (e) {waiting.delete(key); reject(e);}
  });
}

const app = Object.assign(new EventEmitter(),{
  isPackaged:true, native:true,
  getPath(key) {
    if (!paths[key]) throw Error('Unknown application directory ' + key);
    return paths[key];
  },
  whenReady: () => new Promise(resolve => setImmediate(resolve)),
  quit() {
    if (closed) return;
    let prevented = false;
    app.emit('before-quit', {preventDefault(){prevented=true;}});
    if (prevented) return;
    closed = true;
    sender.emit('destroyed');
    for (const task of waiting.values()) task.reject(Error('Desktop is closing'));
    waiting.clear();
    if (!process.stdout.writable) return process.exit(0);
    send({kind:'quitting'}, () => process.exit(0));
  }
});
const sender = Object.assign(new EventEmitter(), {
  mainFrame:Object.freeze({}),
  isDestroyed:()=>closed,
  send(channel,value) { if (!closed) send({kind:'event',channel,value}); }
});
const windowState = {
  webContents:sender, isDestroyed:()=>closed, isMaximized:()=>bounds.maximized,
  getBounds:()=>bounds, getContentSize:()=>[bounds.width,bounds.height],
};
function notifyError(error) {
  const message = error?.message || String(error);
  send({kind:'fatal',message}, () => process.exit(1));
}
const profileActions = new Map();
const ipcMain = {
  handle(name, handler) {
    if (handlers.has(name)) throw Error('Duplicate IPC registration: '+name);
    handlers.set(name,profileActions.get(name) || handler);
  }
};
const dialog = {
  showOpenDialog: (...args) => callDesktop('pick',args.at(-1)),
  showSaveDialog: (...args) => callDesktop('save',args.at(-1)),
  showMessageBox: (...args) => callDesktop('confirm',args.at(-1)),
  showErrorBox: (title,message) => notifyError(Error(title + ': '+message)),
};
const Menu = {
  buildFromTemplate(template) {
    return {async popup({x,y,callback}) {
      try {
        const entries = template.map(({id,type,label,enabled})=>({id,type,label,enabled}));
        const id = await callDesktop('menu',{entries,x,y});
        if (typeof id === 'string') template.find(row=>row.id===id && row.enabled!==false)?.click?.();
      } finally {callback();}
    }};
  }
};
const host = {
  native:true, app, ipcMain, dialog, Menu, window:windowState, matchesArtwork,
  publishPreflight:(id,value)=>send({kind:'preflight',id,value}),
  importPoster: (source,dest) => engine.importPoster(source,dest),
  loadProfile: file => JSON.parse(engine.loadProfile(file)),
  registerProfile({loadState,saveState,invalidateLibraryView,uiText,context,roots,favorite}) {
    for (const channel of engine.profileChannels()) {
      const handler = async (_event,...args) => {
        if (channel==='add-game' || channel==='add-folder') {
          const picked=await dialog.showOpenDialog({properties:['openDirectory'],title:channel==='add-game'
            ? uiText('添加游戏目录','Add one game') : uiText('扫描游戏文件夹','Scan this folder for games')});
          if (picked.canceled) return null;
          args=[picked.filePaths[0]];
        }
        // No await between reading state and committing the Rust transaction.
        const live=loadState();
        const {scans,posters,art,apiOverrides,reshadeProxy,optiscalerVersion,addonFiles,...state}=live;
        const result=JSON.parse(engine.profileAction(channel,JSON.stringify({state,args,context:context()})));
        if (!result.persist) return result.value;
        for (const key of result.deleted) delete live[key];
        Object.assign(live,result.patch);
        if (!saveState(live)) {
          if (channel==='set-skin' || channel==='set-rail') return {...result.value,ok:false};
          if (channel==='set-safe-graphics') return {ok:false,on:!result.value.on};
          if (channel==='toggle-favorite') return {ok:false,message:uiText('无法保存收藏设置','Could not save favorite setting')};
          if (channel==='acknowledge-driver' || channel==='touch') return result.value;
          if (channel==='add-folder') throw Error(uiText('无法保存扫描目录','Could not save the scan folder'));
          if (channel==='add-game' || channel==='add-game-path') throw Error(uiText('无法保存游戏目录','Could not save the game directory'));
          throw Error('Could not save settings');
        }
        if (channel==='set-remember-window') host.setRememberWindow(result.value);
        if (channel==='set-close-to-tray') host.setCloseToTray(result.value);
        if (channel==='reset-library') invalidateLibraryView();
        if (channel==='toggle-favorite') favorite(args[0],result.value.favorite);
        if (['exclude-root','remove-folder','set-auto-scan-drives'].includes(channel)) roots(result.roots);
        return result.value;
      };
      profileActions.set(channel,handler);
      if (handlers.has(channel)) handlers.set(channel,handler);
    }
  },
  BrowserWindow:{fromWebContents:contents=>contents===sender ? windowState : null},
  get screen() {
    return {getDisplayMatching:()=>display,getPrimaryDisplay:()=>display};
  },
  shell: {
    openPath: file => callDesktop('open',file).then(()=>'',e=>e.message),
    openExternal: url => callDesktop('external',url),
    showItemInFolder: file => callDesktop('open',path.dirname(file)),
  },
  net:{fetch:(...args)=>global.fetch(...args)},
  safeStorage:{
    isEncryptionAvailable:()=>typeof engine.protect === 'function',
    encryptString:value=>engine.protect(Buffer.from(value,'utf8')),
    decryptString:bytes=>engine.unprotect(bytes).toString('utf8'),
  },
  copyText: text => callDesktop('clipboard',text),
  setTrayLabels: value => send({kind:'trayLabels',value}),
  setCloseToTray: value => send({kind:'closeToTray',value}),
  setRememberWindow: value => send({kind:'rememberWindow',value}),
  ready(state) {
    active = true;
    send({kind:'ready',channels:[...handlers.keys()],closeToTray:state.closeToTray!==false,
      rememberWindow:state.rememberWindow===true,safeGraphics:state.safeGraphics===true,
      language:state.lang || 'zh'});
  },
};

async function dispatch(message) {
  if (message.kind === 'hardware') {
    require('../hardware-ipc').acceptSnapshot(message);
    return;
  }
  if (message.kind === 'result') {
    const promise = waiting.get(message.key);
    if (!promise) return;
    waiting.delete(message.key);
    if (message.error != null) promise.reject(Error(message.error));
    else promise.resolve(message.value);
    return;
  }
  if (message.kind === 'geometry') {
    if (message.display) display=message.display;
    if (message.bounds) bounds=message.bounds;
    return;
  }
  if (message.kind === 'quit') {app.quit();return;}
  const {id,channel,args}=message;
  try {
    if (message.kind !== 'invoke' || !active || closed || !handlers.has(channel) ||
        !Array.isArray(args) || args.length > 12 || !Number.isSafeInteger(id))
      throw Error('Unavailable desktop request');
    for (const index of message.omitted || []) {
      if (!Number.isInteger(index) || args[index] !== null) throw Error('Invalid omitted argument');
      args[index] = undefined;
    }
    const value = await handlers.get(channel)({sender,senderFrame:sender.mainFrame}, ...args);
    send({kind:'reply',id,value:present(channel,value,send)});
  } catch (error) {
    send({kind:'reply',id,error:error?.message || String(error),code:error?.code});
  }
}

module.exports.neuralFrameHost = host;
try {
  if (!fs.statSync(profile).isDirectory()) throw Error('Invalid native profile');
  require('../../main.js');
  const input = createInterface({input:process.stdin,crlfDelay:Infinity,terminal:false});
  input.on('line',line=>{
    try {void dispatch(JSON.parse(line)).catch(notifyError);}
    catch(error){notifyError(error);}
  });
  input.once('close',()=>app.quit());
  process.stdout.on('error',()=>app.quit());
} catch(error){notifyError(error);}
