'use strict';
process.env.NEURALFRAME_USE_RUST='0';
const test=require('node:test'),assert=require('node:assert/strict');
const path=require('node:path'),os=require('node:os'),fs=require('node:fs');
const {writePe,writeNr}=require('../fixtures/pe');
const {ComponentLibrary}=require('../../src/core/component-library');
const {builtins,DEFINITIONS,PROVIDERS}=require('../../src/core/component-definitions');
const {RuntimePayload}=require('../../src/core/runtime-payload');
const {projectUrl}=require('../../src/core/project-links');
const engines=require('../../src/core/engine-packages');
const policy=require('../../src/shared/game-version-policy');
const engine = require('../../src-tauri/neuralframe.node');
function fixture(t) {
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'nf-v1-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true,maxRetries:4}));
  const profile=path.join(root,'我的数据');
  const call=(name,args)=>engine.libraryAction(profile,name,JSON.stringify(args)).then(JSON.parse);
  const dir=path.join(root,'测试游戏');fs.mkdirSync(dir);
  return {root,dir,profile,call,ref:new ComponentLibrary(path.join(root,'reference'))};
}
const stripTime=({at,...rest})=>rest;
test('Rust understands the existing component library, policies and runtime fingerprint',async t=>{
  const {profile,dir,call}=fixture(t);
  const lib=new ComponentLibrary(profile);
  assert.equal(await call('view',{}),new RuntimePayload(profile).payloadDir);
  assert.deepEqual(await call('profile',{dir}),lib.profile(dir));
  const id='A'.repeat(64);
  await call('savePolicies',{dir,patch:{'dlss-nr':{mode:'pinned',packageId:id},encore:{mode:'latest'}}});
  assert.deepEqual(await call('profile',{dir}),lib.profile(dir));
  lib.savePolicies(dir,{'dlss-nr':null,optiscaler:{mode:'pinned',buildVersion:'0.2.0-patch2'}});
  assert.deepEqual(await call('profile',{dir}),lib.profile(dir));
  for (const component of ['encore','optiscaler','a','dlss-nr','?','__proto__']) {
    for (const entry of [null,5,{}, {mode:'latest'},{mode:'recommended'}, {mode:'pinned',packageId:id},
      {mode:'pinned',candidateId:id.toLowerCase(),version:' 1.5 ',label:'好的'},
      {mode:'pinned',buildVersion:'0.2.0-patch1'}, {mode:'pinned',buildVersion:'..\\DLL'},
      {mode:'pinned',packId:'sm86-042-stock'}, {mode:'pinned',packageId:id,packId:'x'}]) {
      let ref;try {ref=policy.validatePolicyEntry(component,entry);}catch(e){
        await assert.rejects(call('policy',{component,entry}),err=>err.message===e.message);continue;
      }
      assert.deepEqual(await call('policy',{component,entry}),ref);
    }
  }
});
test('project link allowlist and engine fingerprints use the same published metadata',async t=>{
  const {call}=fixture(t);
  const sources=[...require('../../src/shared/component-evidence').projectEvidenceSources(),
    ...Object.values(PROVIDERS).flatMap(p=>['','/releases/tag/v1','/pull/5'].map(t=>'https://github.com/'+p.repo+t)),
    'https://bad.example/com','https://github.com/','https://name@github.com/RankFTW/rhi-repo','file:///D:/x','javascript:alert()'];
  for(const value of ['github','releases','amd-afmf','f7Source','__proto__',...sources.map(componentSource=>({componentSource}))])
    assert.deepEqual(await call('url',value),projectUrl(value));
  for(const component of ['encore','mfg-universal']) {
    for(const version of engines.reviewedVersions(component)){
      const file={rel:DEFINITIONS[component].files[0],sha256:version.sha256,bitness:64,size:version.size};
      for(const pkg of [{files:[file]},{sha256:version.archiveSha256},{files:[{...file,size:1}]},
        {files:[file,...(version.streamlineFiles||[]).map(f=>({...f,rel:f.name}))]},
        {files:[file,{rel:DEFINITIONS[component].optionalFiles[0],sha256:'0'.repeat(64)}]}])
        assert.deepEqual(await call('describe',{component,package:pkg}),engines.describe(component,pkg));
    }
  }
});
test('imports preserve v1 IDs, optional members, labels, repair and archive history', {timeout:120000},async t=>{
  const {root,profile,call,ref}=fixture(t);
  const actual=new ComponentLibrary(profile);
  for (const [component,def] of Object.entries(DEFINITIONS)){
    if(!def.files.length)continue;
    const files={};
    for (const name of def.files){
      const file=path.join(root,'source',component,name);
      fs.mkdirSync(path.dirname(file),{recursive:true});
      if(component==='dlss-nr') writeNr(file);
      else if(/\.(dll|exe|addon32|addon64)$/i.test(name)){
        writePe(file,{bitness:/32|winmm/i.test(name)?32:64,version:[2,3,4,5],text:'nvngx_dlss.pdb nvngx_dlssg.pdb nvngx_dlssd.pdb'.split(' ')[['dlss-sr','dlss-fg','dlss-rr'].indexOf(component)]||'addon'});
      } else fs.writeFileSync(file,'fixture '+name);
      files[name]=file;
    }
    const spec={component,files,version:'test v1',source:'manual'};
    const expected=await ref.importPackage(spec);
    const pkg=await call('import',spec);
    assert.deepEqual(stripTime(pkg),stripTime(expected),component);
    await actual.verify(pkg);
    const again={...spec,version:'official',trustedAdapter:true,archiveSha256:'d'.repeat(64)};
    const updated=await call('import',again);
    assert.deepEqual(stripTime(updated),stripTime(await ref.importPackage(again)),component);
    fs.unlinkSync(path.join(actual.directory(pkg),pkg.files[0].rel));
    const repaired=await call('import',again);
    assert.equal(repaired.id,pkg.id);
    await actual.verify(repaired);
  }
  assert.equal(ref.catalog().packages.length,actual.catalog().packages.length);
  for(const item of [{component:'dlss-fg',files:{}},{component:'reshade',files:{'fake.dll':'x'}},
      {component:'unknown',files:{}},{component:'optiscaler',files:{'../fake':'x'}}]){
    await assert.rejects(call('import',item));
  }
});
const payload=process.env.NEURALFRAME_TEST_PAYLOAD_DIR;
test('verified publisher binaries are imported with the same v1 file metadata and identities',
  {skip:!payload,timeout:540000},async t=>{
    const {call,ref}=fixture(t);
    const specs=builtins(payload,null,payload);
    for(const spec of specs){
      const expected=await ref.importPackage(spec);
      const actual=await call('import',spec);
      assert.deepEqual(stripTime(actual),stripTime(expected),spec.component+' '+spec.version);
    }
    t.diagnostic(specs.length+' verified packages');
});

test('first-use seeds are reusable, detect a changed copy and preserve game choices', {skip:!payload,timeout:300000}, async t=>{
  const {dir,profile,call}=fixture(t);
  const opts={resources:profile,payload,bundled:payload};
  const original=builtins(payload,null,payload);
  assert.deepEqual(await call('builtins',opts),original);
  const lib=new ComponentLibrary(profile);
  assert.deepEqual(await call('initialize',opts),[]);
  const saved=lib.catalog();
  const pkg=saved.packages.find(p=>p.component==='dlss-sr');
  assert.ok(pkg);
  await lib.select(dir,{[pkg.component]:pkg.id});
  const file=path.join(lib.directory(pkg),pkg.files[0].rel);
  const before=fs.statSync(file).mtimeMs;
  assert.deepEqual(await call('initialize',opts),[]);
  assert.equal(fs.statSync(file).mtimeMs,before);
  fs.writeFileSync(file,'corrupt');
  assert.deepEqual(await call('initialize',opts),[]);
  await lib.verify(pkg);
  assert.equal(lib.profile(dir).selected[pkg.component],pkg.id);
  assert.deepEqual(lib.catalog().packages.map(p=>p.id),saved.packages.map(p=>p.id));
});
test('Rust reconstructs verified patch records and rejects altered publisher, tag, paths and size', async t=>{
  const {call}=fixture(t);
  const {offer,expectedFiles}=require('../../src/core/component-patch-policy');
  const {describe}=require('../../src/core/component-patches');
  const cases=[
    ['encore','encore','v2.5.3','RTX-Encore-v2.5.3.zip'],
    ['universal','mfg-universal','v1.8.2','MFGUnlocker-v1.8.2.zip'],
    ['universal','mfg-universal','v1.7.4','MFGUnlocker-v1.7.4.zip'],
    ['sm86','sm86','0.4.5','dlssg-release-0.4.5-x64.zip'],
    ['sm86-complete','sm86','payloads','dlssg-0.4.5-complete-aaaaaaaaaaaa.zip'],
    ['sm86-delta','sm86-delta','payloads','rtxfg-0.4.3-dx12-vulkan-r2-hf1-complete-aaaaaaaaaaaa.zip'],
    ['optiscaler-presr','optiscaler','payloads','optiscaler-nr-0.10.2-base-aaaaaaaaaaaa.zip'],
    ['renodx','renodx-nr','renodx-dlss5-8.5.1','renodx-dlss5_8.5.1.zip'],
    ['multipass','renodx-multipass','renodx-dlss-SF-26.1003.2350','renodx-dlss_SF_26.1003.2350.zip'],
    ['rhi-fg','dlss-fg','dlssg-310.9.17','nvngx_dlssg_310.9.17.zip'],
    ['rhi-sr','dlss-sr','dlss-310.9.17','nvngx_dlss_310.9.17.zip'],
    ['rhi-rr','dlss-rr','dlssd-310.9.17','nvngx_dlssd_310.9.17.zip'],
    ['intel-xefg','xemfg-intel','v3.0.3','XeSS_SDK_3.0.3.zip'],
    ['feeder','feeder','v1.19.3','DLSS5-Feeder-1.19.3.zip']
  ];
  for(const [provider,component,tag,name] of cases){
    const candidate={provider,component,tag,name,sha256:'a'.repeat(64),size:900000,
      url:'https://github.com/'+PROVIDERS[provider].repo+'/releases/download/'+tag+'/'+name};
    const o=offer(candidate);
    assert.ok(o,name);
    for(const patch of [{},{version:'new'},{name:'bad.zip'},{url:'https://example.com'},{stale:true},{withdrawn:true},{size:0},{sha256:'x'.repeat(64)},{prerelease:true}]){
      const input={...candidate,...patch};
      assert.equal(!!await call('patchOffer',input),!!offer(input),name);
    }
    const catalog=require('../../src/core/runtime-catalog.json').packs;
    const members=o.runtime?o.paths.map(rel=>{
      const pinned=catalog.flatMap(p=>p.files).find(f=>o.stackVersion?f.path==='enhanced/feeder-1.19.0/'+rel:f.archivePath===rel);
      return {rel,sha256:o.plugin?.sha256||pinned?.sha256||'b'.repeat(64),size:pinned?.size||999};
    }):expectedFiles(o.rule).map(f=>{
      const rel=o.prefix?o.prefix+'-'+f.key.replace('/','-0123456789ab/'):f.key;
      return {rel,sha256:f.sha256||'b'.repeat(64),size:f.size||999};
    });
    const record=describe(candidate,{members});
    assert.ok(record,'bad fixture '+name);
    for(const result of [{members},{issue:'files'},{members:[]},{members:members.map(f=>({...f,rel:'bad/'+f.rel}))}]){
      const value=await call('patchRecord',{candidate,result});
      // Compare the serialized record used for persistence. JS can include undefined properties.
      assert.deepEqual(value,JSON.parse(JSON.stringify(describe(candidate,result))),name);
    }
  }
});


test('runtime, manual and upstream packages retain the same selection gates, explanations and model requirements',async t=>{
  const {call}=fixture(t);
  const {componentCompatibility,modelRequirements}=require('../../src/core/component-compatibility');
  const catalog=require('../../src/core/runtime-catalog.json');
  const sample=[];
  for(const pack of catalog.packs) {
    sample.push({...pack,trustedAdapter:true});
    const parts=pack.files.map(f=>({...f,rel:path.basename(f.path)})).filter(f=>DEFINITIONS[pack.component]?.files.includes(f.rel));
    if(parts.length)sample.push({component:pack.component,files:parts},{component:pack.component,files:parts.slice(0,1)});
  }
  for(const component of Object.keys(DEFINITIONS)){
    const file=DEFINITIONS[component].files[0]||'unknown.dll';
    for(const options of [{},{provider:DEFINITIONS[component].online},{trustedAdapter:true},
      {name:file,sha256:'f'.repeat(64)},{files:[{rel:file,sha256:'f'.repeat(64)}]},
      {files:[{rel:'component.zip',sha256:'f'.repeat(64)}]}]){
      sample.push({component,...options});
    }
  }
  for(const row of sample){
    const expected=componentCompatibility(row);
    assert.deepEqual(await call('compatibility',row),JSON.parse(JSON.stringify(expected)),JSON.stringify([row.id,row.component,row.name]));
    assert.deepEqual(await call('requirements',row),modelRequirements(row)||null);
  }
  t.diagnostic(sample.length+' compatibility decisions');
});

const plain=value=>JSON.parse(JSON.stringify(value));
test('runtime availability, missing dependencies and byte counts use the same local files',async t=>{
  const {profile,call}=fixture(t);
  const runtime=new RuntimePayload(profile);
  const packages=[];
  const ids=[...runtime.packs.keys()];
  for(const pack of runtime.packs.values()){
    const f=pack.files[0];
    packages.push({component:pack.component,id:pack.id,files:[{rel:path.basename(f.path),sha256:f.sha256}]});
  }
  assert.deepEqual(await call('runtimeList',{packages}),plain(runtime.list(packages)));
  for(const sample of [[],ids,ids.slice(0,6),['localization','sr-baseline','sr-baseline']]){
    for(const model of [null,{downloadId:'one',name:'custom model',downloadSize:7}]){
      const expected=await runtime.require(sample,model).then(()=>({ok:true}),e=>({ok:false,code:e.code,message:e.message,dependencies:e.dependencies,downloads:e.downloads}));
      assert.deepEqual(await call('runtimeRequire',{ids:sample,model}),expected);
    }
  }
});
test('runtime preparation reuses verified offline bytes and repairs only affected copies',{skip:!payload,timeout:240000},async t=>{
  const {profile,call}=fixture(t);
  const runtime=new RuntimePayload(profile,{bundledRoot:payload});
  const ids=['localization','sr-baseline','feeder','rr-baseline'];
  for(const id of ids)assert.ok(await runtime.complete(payload,runtime.pack(id)),'missing fixture '+id);
  const progress=await call('runtimePrepare',{ids,bundled:payload});
  assert.deepEqual(progress.filter(p=>p.stage==='ready').map(p=>p.id),ids);
  await runtime.require(ids);
  assert.deepEqual(await call('runtimeList',{}),plain(runtime.list()));
  const bad=path.join(runtime.payloadDir,runtime.pack(ids[1]).files[0].path);
  fs.rmSync(bad); fs.writeFileSync(bad,'invalid');
  const missing=await call('runtimeRequire',{ids,bundled:payload});
  assert.deepEqual(missing.dependencies,['runtime:sr-baseline']);
  assert.deepEqual(missing.downloads,[]);
  await call('runtimePrepare',{ids,bundled:payload});
  await runtime.require(ids);
});
test('component release cache read, stale records, retired sources and catalog ordering match',async t=>{
  const {profile,call}=fixture(t);
  const lib=new ComponentLibrary(profile),{ComponentUpdates}=require('../../src/core/component-updates');
  const service=new ComponentUpdates(lib);
  fs.mkdirSync(lib.root,{recursive:true});
  const packs=require('../../src/core/runtime-catalog.json').packs;
  const packages=packs.map(p=>({id:p.contentId,component:p.component,version:p.version,files:p.files.map(f=>({...f,rel:path.basename(f.path)})),archiveSha256:p.sha256}));
  const candidates=Object.entries(PROVIDERS).map(([provider,spec],i)=>{
    const p=packs.find(p=>p.component===(spec.component||provider))||packs[i%packs.length];
    return {id:String(i),component:p.component,provider,repo:spec.repo,tag:'v1.1.0',version:'1.1.0',name:p.name+'.zip',sha256:p.sha256,size:p.size};
  });
  const definitions=require('../../src/core/component-definitions');
  candidates.push(definitions.RANKFTW_NR_SFV2,definitions.RANKFTW_NR_310916);
  const at='2022-01-01T00:00:00.000Z';
  for(const data of [undefined,'{',JSON.stringify({candidates:[{}]}), ...[8,9].flatMap(sourcesVersion=>['public','direct','mixed'].map(versionSource=>JSON.stringify({
    sourcesVersion,versionSource,lastCompleteAt:at,indexGeneratedAt:at,candidates,checkedAt:at,errors:[],etags:{},
    trackedReleases:[{provider:'rhi-nr',component:packages[0].component,packageId:packages[0].id,tag:'v1',withdrawn:true}]
  })))]){
    if(data!==undefined)fs.writeFileSync(service.cache,data);
    for(const engines of [false,true]){
      const expected=plain(service.status(packages,{enginesOnly:engines}));
      const actual=await call('updatesStatus',{packages,engines});
      assert.deepEqual(actual,expected);
    }
  }
});
test('version comparison matches release, beta, revision and delta ordering',async t=>{
  const {call}=fixture(t);
  const list=['','v0.0.1','1.00.0','B32','FG-V.B8','2.0.0-beta.1','2.0rc2','1.9.0patch2','DLSS 5 v8.5.0','310.8.SF-v2','v1.0.0+rtxfg.3.hf1','0.4.3-bugfix2','v1.0.0+rtxfg.20.hf1','0.2.0-patch1','2026-12-01'];
  for(const a of list)for(const b of list)assert.equal(await call('compareVersions',{a,b}),Math.sign(policy.compareVersionStrings(a,b))||0,a+' vs '+b);
});
test('saved selections bind to the route, model and selected files for all deployment modes',async t=>{
  const {dir,profile,call}=fixture(t);
  const lib=new ComponentLibrary(profile);
  const {resolveManagedSelection}=require('../../src/core/component-deploy');
  const id='f'.repeat(64);
  for(const route of ['native','encore','anr','sm86','hud','mfg-scene-feed','wuwa-proxy']){
    for(const selected of [{},{'dlss-nr':id},{'dlss-sr':id},{'dlss-sr':id,'dlss-nr':id}]){
      for(const config of [{route},{route,neuralMode:'off',replaceComponentModel:true,neuralModelId:'new',expectedComponentModel:id},
        {route,neuralMode:'latest_compatible',graphics:{neural:true}},{route,performanceMonitor:{enabled:true}}]){
        for(const kind of ['install','enhanced']){
          const request={config,kind};
          let expected;try{expected=resolveManagedSelection(lib,selected,request,dir);}catch(e){
            await assert.rejects(call('managedSelection',{dir,selected,request}),err=>err.message===e.message);continue;
          }
          assert.deepEqual(await call('managedSelection',{dir,selected,request}),plain(expected));
        }
      }
    }
  }
});
test('component inventory, receipts, external ownership and shared locks remain interchangeable',async t=>{
  const {dir,profile,call}=fixture(t);
  const {ComponentReview}=require('../../src/core/component-review');
  const review=new ComponentReview(profile);
  writePe(path.join(dir,'Game.exe'),{size:3000000});
  for(const file of ['dxgi.dll','nvngx_dlss.dll','sl.dlss_nr.dll','ReShade64.dll','MFGUnlocker.asi'])
    writePe(path.join(dir,file),{version:[1,2,3,4],text:'nvngx_dlss.pdb'});
  fs.writeFileSync(path.join(dir,'ReShade.ini'),'ini');
  const match=async()=>{
    const expected=plain(await review.inventory(dir));
    const actual=await call('reviewInventory',{dir});
    const sort=list=>list.sort((a,b)=>a.rel.localeCompare(b.rel));
    assert.deepEqual(sort(actual.rows),sort(expected.rows));
    assert.deepEqual(actual,expected);
  };
  await match();
  const locked=await call('reviewLock',{dir,enabled:true});
  assert.deepEqual(locked.lock,review.read(dir).lock);
  fs.appendFileSync(path.join(dir,'dxgi.dll'),'external');
  await match();
  await review.setLock(dir,false);
  const receipt=path.join(dir,'.rtx-fg-runtimes','yanyun-nr','ownership.json');
  fs.mkdirSync(path.dirname(receipt),{recursive:true});
  fs.writeFileSync(receipt,'{');
  await match();
});

test('cleanup protects manual files, retired references, receipts and offline games',async t=>{
  const {root,dir,profile,call}=fixture(t);
  const lib=new ComponentLibrary(profile),runtime=new RuntimePayload(profile);
  const {manageVersions,cacheProtections}=require('../../src/core/component-version-removal');
  const {DGVOODOO}=require('../../src/core/runtime-components');
  const id=n=>String(n).repeat(64);
  const packages=[1,2,3,4].map((n,i)=>({
    id:id(n),component:'dlss-sr',source:'source'+n,version:'3.1.'+n,
    trustedAdapter:i===0,at:'2021-01-01T00:00:00.000Z',
    ...(i>=2&&{archiveSha256:id(5+i)}),
    files:[{rel:'nvngx_dlss.dll',sha256:id(n),size:8}]
  }));
  fs.mkdirSync(lib.root,{recursive:true});
  fs.writeFileSync(path.join(lib.root,'catalog.json'),JSON.stringify({schema:1,packages}));
  for(const p of packages){
    fs.mkdirSync(lib.directory(p),{recursive:true});
    fs.writeFileSync(path.join(lib.directory(p),p.files[0].rel),'contents');
  }
  const history={version:1,added:[],replaced:[],componentHistory:[{previousSelection:{'dlss-sr':id(3)}}]};
  fs.mkdirSync(path.join(dir,'_DLSS5_Backup'),{recursive:true});
  fs.writeFileSync(path.join(dir,'_DLSS5_Backup','manifest.json'),JSON.stringify(history));
  fs.mkdirSync(path.join(lib.root,'partial-downloads'),{recursive:true});
  fs.writeFileSync(path.join(lib.root,'partial-downloads','later'),'temporary');
  fs.mkdirSync(path.join(profile,'components'),{recursive:true});
  fs.writeFileSync(path.join(profile,'components','dgVoodoo2-'+DGVOODOO.version+'.zip'),'archive');
  const compare=async tracked=>{
    const context={gameDirs:tracked};
    const versions=await manageVersions(lib,runtime,context);
    assert.deepEqual(await call('cacheVersions',{tracked}),plain(versions));
    const reasons=await cacheProtections(lib,runtime,context);
    const cache=lib.cacheInfo(tracked,undefined,reasons);
    assert.deepEqual((await call('cacheOperation',{tracked})).cache,plain(cache));
  };
  await compare([dir]);
  const disconnected=path.join(root,'offline');
  await compare([dir,disconnected]);
  await assert.rejects(call('cacheVersions',{tracked:[dir,disconnected],ids:[id(4)]}),/无法读取/);
  await assert.rejects(call('cacheVersions',{tracked:[dir],ids:[id(3)]}),/历史记录/);
  const cleaned=await call('cacheOperation',{tracked:[dir],clean:true,options:{component:'dlss-sr'}});
  assert.equal(cleaned.removedPackages,1);
  assert.equal(cleaned.removedBytes,8);
  assert.deepEqual(lib.catalog().packages.map(p=>p.id),[id(1),id(2),id(3)]);
  assert.equal(fs.existsSync(path.join(lib.root,'partial-downloads','later')),true);
  await compare([dir]);
});
test('dialog strings come from the same language catalog',()=>{
  const text=require('../../src/shared/native-dialogs.json');
  const {t}=require('../../src/shared/feature-i18n');
  for(const [lang,english] of Object.entries(text))for(const [key,label] of Object.entries(english))assert.equal(label,t(lang,key));
});

test('batch recommendations keep pinned, pending, incompatible and native-only packages separate',async t=>{
  const {dir,call}=fixture(t);
  const {recommendedSelectionForGame}=require('../../src/core/managed-updates');
  const packages=['dlss-sr','dlss-fg','feeder','dlss-nr','encore'].flatMap(component=>
    ['310.9.0.0','310.9.16.0','310.10.4.0','310.10.7.0','310.10.8.0','310.10.9.0',''].map((version,i)=>({
      id:component+'-'+i,version,component,present:i!==5,compatibility:{ready:i!==4,nativeOnly:i===3},
      files:[{rel:component+'.dll',bitness:64,version}]
    })));
  for(const nativeRuntimeTarget of [true,false])for(const bitness of [32,64]){
    const rows=packages.map(({component})=>({name:component+'.DLL',bitness,selectionTarget:true,nativeRuntimeTarget,present:true}));
    for(const rule of [null,{mode:'latest'},{mode:'recommended'},{mode:'pinned',packageId:'dlss-fg-1'},{mode:'pinned',candidateId:'future'}]){
      const profile={selected:{'dlss-fg':'dlss-fg-0','dlss-nr':'dlss-nr-2',feeder:'missing',encore:'encore-1'},
        policies:{...(rule&&{'dlss-fg':rule}),encore:{mode:'pinned',packageId:'encore-1'}}};
      const expected=recommendedSelectionForGame({profile:()=>profile},dir,packages,rows);
      assert.deepEqual(await call('recommendedSelection',{profile,packages,rows}),expected);
    }
  }
});


const archiveRoot=process.env.NEURALFRAME_ORIGIN_FIXTURES&&path.join(process.env.NEURALFRAME_ORIGIN_FIXTURES,'components');
test('native optional dependency cache checks archive pins, private files, repair and cancellation offline',
  {skip:!archiveRoot || !fs.existsSync(archiveRoot)},async t=>{
    const {root,profile,call}=fixture(t), bundled=path.join(root,'bundled');
    const {dgvoodoo,lumenite}=require('../../src/core/runtime-dependencies.json');
    const builds=require('../../src/core/optiscaler').RELEASES;
    const prepare=id=>call('prepareAddon',{id,bundled});
    await assert.rejects(call('prepareAddon',{id:'lumenite',cancel:true}),/已取消/);
    await assert.rejects(prepare('optiscaler:nonexistent'),/未知的缓存组件/);
    assert.equal(fs.existsSync(profile),false);
    const pins=[
      ['dgvoodoo',dgvoodoo,'dgVoodoo2-'+dgvoodoo.version],
      ['lumenite',lumenite,'LumeniteFX-'+lumenite.commit.slice(0,8)],
      ...['0.10.17','0.10.16+rtxfg'].map(v=>['optiscaler:'+v,builds.find(b=>b.version===v),'OptiScaler-'+v])
    ];
    for (const [id,pin,name] of pins) {
      const src=path.join(archiveRoot,pin.sha256);
      const folder=id.startsWith('optiscaler:') ? path.join(profile,'components') : path.join(bundled,'enhanced','components');
      fs.mkdirSync(folder,{recursive:true});
      fs.copyFileSync(src,path.join(folder,name+'.zip'));
      const base=await prepare(id);
      assert.equal(base,path.join(profile,'components',name));
      const proof=()=>JSON.parse(fs.readFileSync(path.join(base,'.preview-proof.json'),'utf8'));
      assert.equal(proof().archiveHash,pin.sha256);
      const {digest}=require('../../src/core/runtime-components');
      for(const [rel,sha] of proof().files) assert.equal(digest(path.join(base,rel)),sha);
      for(const entry of pin.layout?.files||[]) assert.equal(digest(path.join(base,entry.path)),entry.sha256);
      if(id==='optiscaler:0.10.17') continue; // Also serves as the verified private DLL donor.
      const [rel,sha]=proof().files.find(([f])=>id.startsWith('opti') ? /streamline\\sl\.common\.dll$/i.test(f) : /\.dll$|\.fx$|\.fxh$/i.test(f));
      fs.writeFileSync(path.join(base,rel),'corrupt');
      assert.equal(await prepare(id),base);
      assert.equal(digest(path.join(base,rel)),sha);
    }
  });


test('every active and retired release source follows reference tag, asset, digest and candidate-ID rules',async t=>{
  const {call}=fixture(t);
  const {candidates}=require('../../src/core/component-updates');
  const samples=[
    ['v3.1.0','renodx-mfgunlock.addon64','MFGUnlocker-v3.1.0.zip','RTX-Encore-v3.1.0.zip','OptiScaler-NR-v3.1.0.zip','XeSS_SDK_3.0.2.zip','DLSS5-Feeder-2.0.zip'],
    ['dlssd-310.9.0','nvngx_dlssd_310.9.0.zip','renodx-dlss5_2025.zip','renodx-dlss_SF_2.zip','nvngx_dlss_310.9.zip','nvngx_dlssg_310.9.zip','nvngx_dlssnr_310.9.zip'],
    ['streamline-2.14.16.0-v2','streamline_2.14.16.0-v2.zip'],
    ['FG-V.B12','anr-fg-V.B12-full.zip','anr-fg-V.B12-addon.zip'],
    ['release/2.0-rc2','OptiScaler Test.zip','MFGUnlocker-2.0.zip','nvngx_dlssg_310.9.zip'],
    ['0.4.3-bugfix2','dlssg-release-0.4.3-bugfix2-x64.zip'],['1.0.0'],
    ['payloads','rtxfg-0.4.2-dx12-vulkan-r3-hf2-complete-456def.zip','optiscaler-nr-0.10.1-base-aba.zip','dlssg-0.4.2-complete-a1.zip']
  ];
  for(const [provider,def] of Object.entries(PROVIDERS)){
    const releases=samples.flatMap(([tag,...names],i)=>[{}, {draft:true}, {prerelease:true}, {missing:true}].map(flags=>({
      name:tag,id:i,tag_name:tag,...flags,published_at:'2026-01-03T00:00:00Z',
      assets:names.map((name,n)=>({id:n,name,size:n%2?4096:100,created_at:'2026-01-0'+(n+1)+'T00:00:00Z',
        digest:flags.missing ? null : 'sha256:'+'ABCDEF01'.repeat(8),
        browser_download_url:'https://github.com/'+def.repo+'/releases/download/'+encodeURIComponent(tag)+'/'+encodeURIComponent(name)}))
    })));
    const expected=JSON.parse(JSON.stringify(candidates(releases,provider)));
    const result=await call('releaseCandidates',{provider,releases});
    assert.deepEqual(result,expected,provider);
  }
});
