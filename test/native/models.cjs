'use strict';
process.env.NEURALFRAME_USE_RUST='0';
const path=require('node:path');
const fs=require('node:fs');
const os=require('node:os');
const test=require('node:test');
const assert=require('node:assert/strict');
const engine = require('../../src-tauri/neuralframe.node');
const models=require('../../src/core/neural-models');
const {writePe,writeNr}=require('../fixtures/pe');
const payloadDir=process.env.NEURALFRAME_TEST_PAYLOAD_DIR;
const serial=value=>JSON.parse(JSON.stringify(value));
function native(op,data) {
  const result=JSON.parse(engine.neuralModel(op,JSON.stringify(data)));
  if (!result.ok) throw Object.assign(new Error(result.message),{code:result.code,details:result.details});
  return result.value;
}
function scratch(t) {
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'nf-native-models-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true,maxRetries:5}));
  return dir;
}
function inspect(filePath,fresh=false) {
  const actual=native('inspect',{filePath,fresh});
  assert.deepEqual(actual,serial(models.inspectNeuralModelBinary(filePath,{fresh})),filePath);
  return actual;
}
test('NR device compatibility, legacy IDs, pinned hashes and catalog selection match the reference',()=>{
  const pack=require('../../src/core/runtime-catalog.json').packs.find(p=>p.id==='nr-3108');
  assert.equal(models.MODEL_DATABASE[0].upstreamRepo,pack.upstreams[0].name);
  const {RANKFTW_NR_SFV2,RANKFTW_NR_310916}=require('../../src/core/component-definitions');
  for(const spec of [RANKFTW_NR_SFV2,RANKFTW_NR_310916]) {
    const model=models.MODEL_DATABASE.find(m=>m.downloadId===spec.id);
    assert.equal(spec.repo,model.upstreamRepo || model.sourceType);
    assert.equal(spec.modelSha256,model.sha256);
    assert.equal(spec.size,model.downloadSize);
  }
  const items=models.MODEL_DATABASE.map(m=>({...m,availableOnDisk:!!m.sha256}));
  for(const model of [...items,{},{architectures:['86',89],sha256:'0123456789abcdef'}]) {
    for(const gpuName of ['','AMD Radeon','RTX 2060','RTX 3070','RTX 4060 Ti','RTX 5090 Laptop']) {
      assert.deepEqual(native('compatibility',{model,gpuName}),models.evaluateModelGpuCompatibility(model,gpuName));
      for(const expectedSha256 of [null,'wrong',model.sha256]) {
        const {id}=model;
        let expected;
        try { expected=models.modelDownloadFor(id,expectedSha256,gpuName); }
        catch (error) {
          assert.throws(()=>native('download',{id,expectedSha256,gpuName}),{code:error.code,message:error.message});
          continue;
        }
        assert.deepEqual(native('download',{id,expectedSha256,gpuName}),expected);
      }
    }
    for(const id of [model.id,'310.9.16-oct2026','custom-'+model.sha256?.slice(0,8),'custom-'+model.sha256?.slice(0,12)]) {
      assert.equal(native('matches',{id,model}),models.matchesModelId(model,id));
      const index=native('select',{id,models:items});
      assert.equal(index===null?undefined:items[index],models.findLocalModel(items,id));
    }
  }
});

test('NR scan validates x64 PE, NGX marker precedence, bounded fatbins and cross-chunk records',t=>{
  const root=scratch(t);
  const pathFor=file=>path.join(root,file);
  const source=writeNr(pathFor('模型.dll'));
  inspect(root);
  inspect(pathFor('absent.dll'));
  const original=fs.readFileSync(source);
  const descriptor=original.subarray(-81);
  const checkBytes=(name,bytes)=>{
    const file=pathFor(name);
    fs.writeFileSync(file,bytes);
    assert.deepEqual(JSON.parse(engine.inspectNeuralBuffer(bytes,file,false)),models.identifyNgxBuffer(bytes,file));
    assert.deepEqual(JSON.parse(engine.inspectNeuralBuffer(bytes,file,true)),models.scanBufferArchitectures(bytes));
    return inspect(file,true);
  };
  assert.equal(checkBytes('tiny.dll',Buffer.from('MZ')).kind,'invalid');
  assert.equal(checkBytes('broken.dll',Buffer.alloc(1024)).kind,'not_pe');
  assert.equal(checkBytes('orig.dll',original).valid,true);
  for(const name of ['nvngx_dlss.pdb','nvngx_dlssd.pdb','nvngx_dlssg.pdb','nvngx_dlssnr.pdb','DLSSNRGetStatsCallback',
    'DLSSNRComputeScalingRatioCallback','NVSDK_NGX_D3D12_DLSSNR','dlssnr','unknown']) {
    for(const encoding of ['latin1','utf16le']) {
      const base=fs.readFileSync(writePe(pathFor('base.dll')));
      const bytes=Buffer.concat([base,Buffer.from(name,encoding),descriptor]);
      checkBytes('identity.dll',bytes);
    }
  }
  for(const bitness of [32,64]) {
    const base=fs.readFileSync(writePe(pathFor('pe-'+bitness+'.dll'),{bitness}));
    const text=Buffer.from('nvngx_dlss.pdb DLSSNRGetStatsCallback');
    const marker=Buffer.concat([base,Buffer.alloc(1048576-base.length-21),text,descriptor]);
    assert.equal(checkBytes('callback.dll',marker).valid,bitness===64);
    for(const gap of [-24,-8,-4,0,5]) {
      const bytes=Buffer.concat([base,text,Buffer.alloc(1048576-base.length-text.length+gap),descriptor,descriptor]);
      assert.equal(checkBytes('split.dll',bytes).containerCount,2);
    }
  }
  for(const offset of [8,24]) {
    for(const size of [0n,64n,65n,0xffffffffffffffffn]) {
      const copy=Buffer.from(original);
      copy.writeBigUInt64LE(size,copy.length-81+offset);
      checkBytes('malformed.dll',copy);
    }
  }
  const before=inspect(source);
  writeNr(source,'310.9.16.0',120);
  assert.notEqual(inspect(source).sha256,before.sha256);
});

test('real runtime DLLs have identical versions, signatures, SHA-256, SM counts and identities',
  {skip:!payloadDir},()=>{
    for (const name of ['nvngx_dlssnr.dll','nvngx_dlss.dll','nvngx_dlssd.dll','nvngx_dlssg.dll']) {
      const file=path.join(payloadDir,'streamline',name);
      if(!fs.existsSync(file) && name!=='nvngx_dlssnr.dll') continue;
      const info=inspect(file);
      assert.equal(info.valid,name==='nvngx_dlssnr.dll');
      if(info.valid) assert.equal(info.modelId,models.MODEL_DATABASE[0].id);
    }
  });

test('NR catalog order, missing entries, imported aliases and unified library content agree',t=>{
  const root=scratch(t), profile=path.join(root,'profile'), empty=path.join(root,'empty');
  const compare=(payloadDir=empty,gpuName='RTX 4070')=>{
    const input={userDataDir:profile,payloadDir,gpuName};
    const value=native('list',input);
    assert.deepEqual(value,models.listNeuralModels(input));
    const result=native('describe',{...input,gpu:{name:gpuName},requestedProfile:'rtx50_desktop'});
    assert.deepEqual(result,{ok:true,models:value,runtimeStacks:models.RUNTIME_STACKS,
      unlockers:require('../../src/core/mfg-manager').MFG_UNLOCKERS,
      hardwareProfiles:models.HARDWARE_PROFILES,hardwareProfile:'rtx50_desktop'});
    return value;
  };
  assert.equal(compare().length,models.MODEL_DATABASE.length);
  const file=writeNr(path.join(root,'custom.dll'));
  const custom=models.importNeuralModel(file,profile,{name:'My NR',notes:'Local notes'});
  assert.equal(compare().at(-1).name,'My NR');
  const library=path.join(profile,'component-library-v1'), id='4'.repeat(64);
  const member='nvngx_dlssnr.dll';
  const pkg=writeNr(path.join(library,'packages',id,member),'310.8.2.0',120);
  const expected=inspect(pkg).sha256;
  const catalog=sha256=>fs.writeFileSync(path.join(library,'catalog.json'),JSON.stringify({
    schema:1,packages:[{id,component:'dlss-nr',files:[{rel:member,sha256}]}]
  }));
  catalog('bad');
  assert.equal(compare().length,models.MODEL_DATABASE.length+1);
  catalog(expected);
  assert.equal(compare().at(-1).sourceType,'统一组件库');
  writeNr(custom.filePath,'310.8.2.0',120);
  assert.equal(compare().length,models.MODEL_DATABASE.length+1);
  fs.writeFileSync(path.join(profile,'neural-models','index.json'),'{broken');
  assert.equal(compare().at(-1).sourceType,'统一组件库');
  if(payloadDir) assert.equal(compare(payloadDir,'RTX 5090')[0].availableOnDisk,true);
  fs.writeFileSync(path.join(library,'catalog.json'),'{broken');
  assert.throws(()=>native('list',{userDataDir:profile,payloadDir:empty}),{
    code:'errComponentLibrary',message:'组件记录损坏：catalog.json'
  });
});

test('NR imports preserve old metadata, reject mismatched or invalid files, and keep corrupt indices intact',t=>{
  const root=scratch(t), profile=path.join(root,'native'), control=path.join(root,'reference');
  const source=writeNr(path.join(root,'source.dll'));
  const input={userDataDir:profile,filePath:source};
  const normalize=({importedAt,filePath,...record})=>{
    assert.equal(new Date(importedAt).toISOString(),importedAt);
    assert.equal(fs.readFileSync(filePath).equals(fs.readFileSync(source)),true);
    return {...record,filePath:path.basename(path.dirname(filePath))};
  };
  for(const meta of [{name:'  合法来源  ',notes:'  本地导入  '},{name:'  '},{notes:' Updated '}]) {
    const nativeRow=native('import',{...input,meta});
    assert.deepEqual(normalize(nativeRow),normalize(models.importNeuralModel(source,control,meta)));
    assert.deepEqual(native('index',input),[nativeRow]);
  }
  for(const [filePath,meta] of [
    [source,{expectedModelId:'310.9.16-oct2026'}],
    [path.join(root,'missing.dll'),{}],
    [writePe(path.join(root,'sr.dll'),{text:'nvngx_dlss.pdb'}),{}],
    [writePe(path.join(root,'none.dll')),{}],
  ]) {
    let expected;
    try { models.importNeuralModel(filePath,control,meta); } catch(error) { expected=error; }
    assert.ok(expected);
    assert.throws(()=>native('import',{...input,filePath,meta}),{
      code:expected.code,message:expected.message,details:serial(expected.details || null)
    });
  }
  const index=path.join(profile,'neural-models','index.json');
  const old=fs.readFileSync(index,'utf8');
  fs.writeFileSync(index,'\ufeff'+old);
  assert.deepEqual(native('index',input),JSON.parse(old));
  for(const content of ['{invalid','{}','null']) {
    fs.writeFileSync(index,content);
    assert.throws(()=>native('import',input),{code:'errProfileCorrupt'});
    assert.equal(fs.readFileSync(index,'utf8'),content);
  }
});
