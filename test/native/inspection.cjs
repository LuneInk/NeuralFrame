'use strict';
// Intentionally load the reference implementation in this test process. The
// binding is called directly so the two paths cannot both use the same code.
process.env.NEURALFRAME_USE_RUST='0';
const test=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const os=require('node:os');
const legacy=require('../../src/core/pe');
const native = require('../../src-tauri/neuralframe.node');
const {writePe,writeProvider}=require('../fixtures/pe');

function compare(file) {
  assert.equal(native.bitness(file,false,true)??null,legacy.getBitness(file,{exeOnly:true}),file);
  assert.equal(native.bitness(file,true,false)??null,legacy.getBitness(file,{dllOnly:true}),file);
  assert.deepEqual(native.imports(file),legacy.getImports(file),file);
  assert.equal(native.interfaceDigest(file)??null,legacy.interfaceDigest(file),file);
}

test('native and reference readers agree on non-executable PE fixtures and named exports',async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'nf-inspection-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  for(const bitness of [32,64]) {
    for(const suffix of ['dll','exe']) {
      const file=writePe(path.join(dir,bitness+'.'+suffix),{bitness,text:'D3D12CreateDevice'});
      compare(file);
      assert.deepEqual(native.findMarkers(file,['D3D12CreateDevice','missing']),['D3D12CreateDevice']);
    }
  }
  const provider=path.join(dir,'libxess.dll');
  const symbols=['xessD3D12Execute','xessGetVersion'];
  writeProvider(provider,symbols);
  assert.equal(native.hasExports(provider,symbols),true);
  for (const names of [symbols,[...symbols,'xessMissing'],['xessD3D12Execute']])
    assert.equal(native.hasExports(provider,names),legacy.hasExports(provider,names));
  fs.writeFileSync(path.join(dir,'image.dds'),'');
  fs.writeFileSync(path.join(dir,'sound.OGG'),'');
  fs.mkdirSync(path.join(dir,'Content'));
  const list=await native.gameEntries(dir);
  assert.deepEqual(list.folders,['Content']);
  assert.deepEqual(list.files,['32.dll','32.exe','64.dll','64.exe','libxess.dll']);
});

test('write guards refuse redirected folders and preserve the external file',async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'nf-junction-'));
  const game=path.join(dir,'game'),external=path.join(dir,'external');
  fs.mkdirSync(game);fs.mkdirSync(external);
  const junction=path.join(game,'plugins');
  fs.symlinkSync(external,junction,'junction');
  t.after(()=>{fs.unlinkSync(junction);fs.rmSync(dir,{recursive:true,force:true});});
  const outside=path.join(external,'file.json');
  fs.writeFileSync(outside,'original');
  assert.throws(()=>native.checkedChild(game,'plugins/file.json'),/EINVAL/);
  assert.throws(()=>native.writeAtomic(path.join(junction,'file.json'),'modified',true),/EINVAL/);
  await assert.rejects(native.publishJson(path.join(junction,'nested','new.json'),'{}'),/EINVAL/);
  assert.equal(fs.existsSync(path.join(external,'nested')),false);
  fs.mkdirSync(path.join(external,'existing'));
  assert.throws(()=>native.writeAtomic(path.join(junction,'existing','new.json'),'{}',true),/EINVAL/);
  assert.deepEqual(fs.readdirSync(path.join(external,'existing')),[]);
  assert.deepEqual((await native.gameEntries(game)).folders,[]);
  assert.equal(fs.readFileSync(outside,'utf8'),'original');
});

test('Windows locks preserve original bytes and leave no partial publication in either API',
  {skip:process.platform!=='win32'},async t=>{
    const dir=fs.mkdtempSync(path.join(os.tmpdir(),'nf-lock-test-'));
    t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
    const file=path.join(dir,'日志.json');
    fs.writeFileSync(file,'original');
    const release=await require('../fixtures/storage-hooks').holdForRename(file);
    try {
      assert.throws(()=>native.writeAtomic(file,'replacement',true),/EPERM:/);
      await assert.rejects(native.publishJson(file,'replacement'),/EPERM:/);
      assert.equal(fs.readFileSync(file,'utf8'),'original');
      assert.deepEqual(fs.readdirSync(dir),[path.basename(file)]);
    } finally {await release();}
    await native.publishJson(file,'{}');
    assert.equal(fs.readFileSync(file,'utf8'),'{}');
  });

if (process.env.NEURALFRAME_TEST_PAYLOAD_DIR) {
  test('catalogued local binaries match the existing import, export and file identity rules',async t=>{
    const payload=path.resolve(process.env.NEURALFRAME_TEST_PAYLOAD_DIR);
    const catalog=require('../../src/core/runtime-catalog.json');
    const seen=new Set();
    for(const pack of catalog.packs) for(const entry of pack.files){
      if(!/\.(?:dll|exe|addon(?:32|64))$/i.test(entry.path)) continue;
      const file=path.join(payload,entry.path);
      if (!fs.existsSync(file) || seen.has(entry.sha256)) continue;
      seen.add(entry.sha256);
      assert.equal(await native.fileSha256(file),entry.sha256,entry.path);
      compare(file);
    }
    assert.ok(seen.size>0,'Expected at least one verified runtime component');
    t.diagnostic('Compared '+seen.size+' distinct local binaries without loading them');
  });
}
