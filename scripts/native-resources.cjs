'use strict';
// Extract only files described by the checked-in catalog, never source code
// or the original Electron overlay. A failed import leaves dist untouched.
const fs = require('node:fs');
const path = require('node:path');
const {createHash} = require('node:crypto');
const {openPromise} = require('yauzl');
const catalog = require('../src/core/runtime-catalog.json');
const files = catalog.packs.flatMap(pack =>
  pack.files.filter(file => pack.bundled || file.path.startsWith('licenses/')));
const prefix = 'dist/runtime-bootstrap/';
const target = path.join(__dirname,'..','dist','runtime-bootstrap');

function verify(data, file) {
  if (data.length !== file.size || createHash('sha256').update(data).digest('hex') !== file.sha256)
    throw Error('Unverified bootstrap file: ' + file.path);
}

async function importBootstrap(source, destination=target, manifest=files) {
  if (!source) throw Error('Usage: npm run resources:native -- <NeuralFrame-Source.zip>');
  const expected = new Map(manifest.map(file => [prefix + file.path,file]));
  if (!expected.size || expected.size !== manifest.length) throw Error('Invalid bootstrap manifest');
  for (const file of manifest) {
    if (file.path.split('/').some(part => !part || part === '.' || part === '..' || /[\\:]/.test(part)))
      throw Error('Invalid bootstrap path: ' + file.path);
  }
  if (fs.existsSync(destination)) {
    if (!fs.lstatSync(destination).isDirectory()) throw Error('Refusing redirected bootstrap directory');
    for (const file of manifest) verify(fs.readFileSync(path.join(destination,file.path)),file);
    return 'Existing bootstrap verified. No files changed.';
  }
  const parent = path.dirname(destination);
  fs.mkdirSync(parent,{recursive:true});
  const staging = fs.mkdtempSync(path.join(parent,'.nf-bootstrap-'));
  let committed = false;
  try {
    const zip = await openPromise(source,{autoClose:false,strictFileNames:true});
    try {
      const seen = new Set();
      for await (const entry of zip.eachEntry()) {
        const file = expected.get(entry.fileName);
        if (!file) continue;
        if (seen.has(file.path) || entry.uncompressedSize !== file.size || entry.isEncrypted() ||
            ![0,0x8000].includes((entry.externalFileAttributes >>> 16) & 0xf000))
          throw Error('Invalid bootstrap entry: ' + file.path);
        seen.add(file.path);
        const stream = await zip.openReadStreamPromise(entry);
        const chunks = [];
        let read = 0;
        for await (const chunk of stream) {
          read += chunk.length;
          if (read > file.size) throw Error('Oversized bootstrap file: ' + file.path);
          chunks.push(chunk);
        }
        const data = Buffer.concat(chunks);
        verify(data,file);
        const output = path.join(staging,file.path);
        fs.mkdirSync(path.dirname(output),{recursive:true});
        fs.writeFileSync(output,data,{flag:'wx'});
      }
      if (seen.size !== manifest.length)
        throw Error('Missing bootstrap file: ' + manifest.find(file=>!seen.has(file.path)).path);
    } finally {zip.close();}
    fs.renameSync(staging,destination);
    committed = true;
    return 'Verified and imported ' + manifest.length + ' bootstrap files.';
  } finally {
    if (!committed) fs.rmSync(staging,{recursive:true,force:true});
  }
}

module.exports = {files,importBootstrap};
if (require.main === module) {
  importBootstrap(process.argv[2]).then(message=>{
    console.log(message);
    require('./verify-runtime-bootstrap.js');
  }).catch(error=>{console.error(error.message);process.exitCode=1;});
}
