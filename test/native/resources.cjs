'use strict';
const assert = require('node:assert/strict');
const test = require('node:test');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {createHash} = require('node:crypto');
const {pipeline} = require('node:stream/promises');
const {ZipFile} = require('yazl');
const {importBootstrap} = require('../../scripts/native-resources.cjs');

test('native resources import is selective, verified, atomic and never replaces a local build',async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'nf-resources-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const to=path.join(dir,'bootstrap');
  const src=path.join(dir,'source.zip');
  const file={path:'payload/readme.txt',size:3,sha256:createHash('sha256').update('yes').digest('hex')};
  async function archive(values) {
    const zip=new ZipFile();
    const done=pipeline(zip.outputStream,fs.createWriteStream(src));
    for (const data of values) zip.addBuffer(Buffer.from(data),'dist/runtime-bootstrap/'+file.path);
    zip.addBuffer(Buffer.from('unlisted'),'dist/runtime-bootstrap/unrelated.exe');
    zip.end();
    await done;
  }
  for (const values of [[],['bad'],['yes','yes'],['more']]) {
    await archive(values);
    await assert.rejects(importBootstrap(src,to,[file]),/bootstrap/);
    assert.deepEqual(fs.readdirSync(dir),['source.zip']);
  }
  await archive(['yes']);
  await importBootstrap(src,to,[file]);
  assert.deepEqual(fs.readdirSync(to),['payload']);
  const saved=path.join(to,file.path);
  assert.equal(fs.readFileSync(saved,'utf8'),'yes');
  assert.match(await importBootstrap(src,to,[file]),/No files changed/);
  fs.writeFileSync(saved,'new');
  await assert.rejects(importBootstrap(src,to,[file]),/Unverified/);
  assert.equal(fs.readFileSync(saved,'utf8'),'new');
});
