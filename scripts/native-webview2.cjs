'use strict';
// Both downloads are fixed Microsoft CDN objects. Never fall back to a mutable
// "latest" URL. Refresh the signature-checked inputs and tree hash together.
const fs = require('node:fs');
const path = require('node:path');
const {createHash,randomUUID} = require('node:crypto');
const {execFileSync} = require('node:child_process');
const {pipeline} = require('node:stream/promises');
const pins = require('../build/webview2.json');
const cache = path.join(__dirname,'..','dist','webview2-inputs');
const bootstrapper = 'MicrosoftEdgeWebview2Setup.exe';

async function digest(file) {
  const hash = createHash('sha256');
  for await (const bytes of fs.createReadStream(file)) hash.update(bytes);
  return hash.digest('hex');
}

async function checkFile(file, pin) {
  const stat = fs.lstatSync(file);
  if (!stat.isFile() || stat.size !== pin.size || await digest(file) !== pin.sha256)
    throw Error('WebView2 size or SHA-256 mismatch: '+file);
}

async function acquire(pin) {
  const url = new URL(pin.url);
  const name = path.posix.basename(url.pathname);
  if (url.origin !== 'https://msedge.sf.dl.delivery.mp.microsoft.com' ||
      !/^[\w.-]+\.(cab|exe)$/.test(name)) throw Error('Unexpected WebView2 source');
  fs.mkdirSync(cache,{recursive:true});
  if (!fs.lstatSync(cache).isDirectory()) throw Error('Redirected WebView2 cache');
  const target = path.join(cache,name);
  if (!fs.existsSync(target)) {
    const partial = target+'.'+randomUUID()+'.part';
    try {
      console.log('Downloading signed Microsoft input',name);
      const res = await fetch(url,{redirect:'error',signal:AbortSignal.timeout(1200000)});
      if (res.status !== 200 || Number(res.headers.get('content-length')) !== pin.size)
        throw Error('Unexpected WebView2 response '+res.status+' for '+name);
      await pipeline(res.body,fs.createWriteStream(partial,{flags:'wx'}));
      await checkFile(partial,pin);
      fs.renameSync(partial,target);
    } finally {
      fs.rmSync(partial,{force:true});
    }
  }
  await checkFile(target,pin);
  return target;
}

// Verify all extracted bytes, including the complete Microsoft notices and
// subdirectories, in both the build and the relocated ZIP test.
async function verifyFixed(root) {
  if (!fs.lstatSync(root).isDirectory()) throw Error('Invalid WebView2 directory');
  const files = [];
  for (const entry of fs.readdirSync(root,{recursive:true,withFileTypes:true})) {
    if (entry.isDirectory()) continue;
    if (!entry.isFile()) throw Error('Unexpected link in WebView2 runtime');
    files.push(path.relative(root,path.join(entry.parentPath,entry.name)).split(path.sep).join('/'));
  }
  const tree = createHash('sha256');
  for (const rel of files.sort()) {
    const hash = await digest(path.join(root,rel));
    if (rel === 'msedgewebview2.exe' && hash !== pins.fixed.exeSha256)
      throw Error('Wrong WebView2 browser executable');
    tree.update(hash+'  '+rel+'\n');
  }
  if (tree.digest('hex') !== pins.fixed.treeSha256)
    throw Error('Incomplete or changed WebView2 Fixed Version runtime');
  return files;
}

async function expandFixed(staging) {
  const cab = await acquire(pins.fixed);
  execFileSync(path.join(process.env.SystemRoot,'System32','expand.exe'),[cab,'-F:*',staging],
    {windowsHide:true,stdio:['ignore','ignore','pipe']});
  const folder = path.join(staging,path.basename(cab,'.cab'));
  return {folder,files:await verifyFixed(folder)};
}

module.exports = {acquire,expandFixed,verifyFixed,checkFile,pins,bootstrapper};
