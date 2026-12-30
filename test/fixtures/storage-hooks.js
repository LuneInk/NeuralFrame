'use strict';
const fs = require('node:fs');
const { engine } = require('../../src/core/native-engine');

// The same failure must be injected at the selected backend's publication
// boundary. Do not silently skip a fault just because Rust doesn't call fs.
function beforePublish(t, check, asynchronous = false) {
  const owner = engine || (asynchronous ? fs.promises : fs);
  const key = engine ? (asynchronous ? 'publishJson' : 'writeAtomic')
                     : (asynchronous ? 'rename' : 'renameSync');
  const original = owner[key];
  const target = args => args[engine ? 0 : 1];
  return t.mock.method(owner, key, asynchronous
    ? async function (...args) { await check(target(args)); return original.apply(this, args); }
    : function (...args) { check(target(args)); return original.apply(this, args); });
}

function beforeHash(t, check) {
  const owner = engine || fs;
  const key = engine ? 'fileSha256' : 'createReadStream';
  const original = owner[key];
  return t.mock.method(owner, key, function (file, ...args) {
    check(file);
    return original.call(this, file, ...args);
  });
}
// Node's fs.open() shares delete access on Windows. Hold a real handle
// without that sharing flag so Rust's own rename retries are exercised.
async function holdForRename(file, {denyWrite = false, denyRead = false} = {}) {
  const path = require('node:path');
  const {spawn} = require('node:child_process');
  const {once} = require('node:events');
  const exe = path.join(process.env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  const script = [
    "$ErrorActionPreference='Stop'",
    '$handle=[IO.File]::Open($env:NF_TEST_LOCK,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::' +
      (denyRead ? 'None' : denyWrite ? 'Read' : 'ReadWrite') + ')',
    "try { [Console]::WriteLine('ready'); [void][Console]::ReadLine() } finally { $handle.Dispose() }"
  ].join('\n');
  const child = spawn(exe, ['-NoProfile','-NonInteractive','-Command',script], {
    env:{...process.env,NF_TEST_LOCK:file}, windowsHide:true, timeout:15000, stdio:['pipe','pipe','inherit']
  });
  const closed = once(child,'close');
  const ready = await Promise.race([once(child.stdout,'data'),closed]);
  if (String(ready[0]).trim()!=='ready') {
    child.stdin.end();
    await closed;
    throw Error('Failed to acquire Windows test lock');
  }
  return async () => {
    if (child.stdin.writable) child.stdin.end('\n');
    const [code] = await closed;
    if (code!==0) throw Error('Windows lock holder exited with '+code);
  };
}

function interceptPublication(t, intercept) {
  const owner = engine?.publishFile ? engine : fs.promises;
  const key = owner === engine ? 'publishFile' : 'rename';
  const publish = owner[key].bind(owner);
  return t.mock.method(owner, key, (source, target) => intercept(source, target, publish));
}

// Rust retries inside one worker call. Block the real destination until the
// first rename attempt fails; keep the deterministic libuv fault on Electron.
function transientPublish(t, target, code) {
  let pending = process.platform === 'win32';
  interceptPublication(t, async (from, to, publish) => {
    if (!pending || to !== target) return publish(from, to);
    pending = false;
    if (!engine?.publishFile) throw Object.assign(Error('file in use'), {code});
    const release = await holdForRename(target);
    const initial = fs.readFileSync(target);
    try {
      const [result] = await Promise.all([publish(from, to), (async () => {
        await require('node:timers/promises').setTimeout(75);
        require('node:assert/strict').deepEqual(fs.readFileSync(target), initial);
        await release();
      })()]);
      return result;
    } finally { await release(); }
  });
  return () => pending;
}

function interceptProbe(t, {open,write,remove}) {
  const mocks = [];
  const hook = (owner,key,wrapper) => {
    const original = owner[key].bind(owner);
    mocks.push(t.mock.method(owner,key,(...args)=>wrapper(original,...args)));
  };
  if (engine?.openWriteProbe) {
    hook(engine,'openWriteProbe',(create,file)=>{
      open?.(file,'wx');
      const handle = create(file);
      return {
        write() { write?.(); return handle.write(); },
        remove() { remove?.(file); return handle.remove(); }
      };
    });
    if (open) hook(engine,'probeReplacement',(probe,file)=>{
      open(file,'r+');
      return probe(file);
    });
  } else {
    if (open) hook(fs,'openSync',(call,file,flags,...args)=>{
      open(file,flags);
      return call(file,flags,...args);
    });
    if (write) hook(fs,'writeSync',(call,fd,text,...args)=>{
      if (text==='x') write();
      return call(fd,text,...args);
    });
    if (remove) hook(fs,'unlinkSync',(call,file)=>{
      remove(file);
      return call(file);
    });
  }
  return () => mocks.forEach(handle=>handle.mock.restore());
}

module.exports = {beforePublish, beforeHash, holdForRename, interceptPublication, transientPublish, interceptProbe};
