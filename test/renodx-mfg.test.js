'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const {candidates} = require('../src/core/component-updates');
const {componentCompatibility} = require('../src/core/component-compatibility');
const {legacy:standalone, standalone:latest, addon} = require('../src/core/renodx-mfg-release');
const {route, legacyPack, choices, defaults, parse, effective, plan, entriesFor} = require('../src/shared/renodx-mfg');
const routes = require('../src/shared/install-routes');
const {requiredPacks} = require('../src/core/runtime-payload');
const {createPreset, parsePreset, encodePreset} = require('../src/core/preset-contract');
const {describeBuilds} = require('../src/core/preset-builds');
const target = {bitness:64,api:'dxgi',apiLabel:'DirectX 12',hasNativeDlssFg:false,hasNativeDlss:false};

function upstreamReleases() {
  return [{tag_name:'2.0.0',id:44,published_at:'2026-12-23T16:27:07Z',assets:[addon,standalone].map((build,id)=>({
    name:build.fileName,id:id+31,size:build.size,digest:'sha256:'+build.sha256,
    browser_download_url:'https://github.com/mavismmg/MFGAdaUnlock-RenoDx/releases/download/2.0.0/'+build.fileName
  }))}];
}

test('2.0.0 release assets have distinct components, fingerprints, version checks and installation contexts', () => {
  const releases=upstreamReleases();
  const plugin = candidates(releases,'mfg');
  const dll = candidates(releases,'mfg-standalone');
  assert.equal(dll.length,1);
  assert.equal(plugin.length,1);
  assert.equal(dll[0].component,route);
  assert.equal(plugin[0].component,'mfg-renodx');
  assert.equal(componentCompatibility(dll[0]).assessment,'route');
  assert.equal(componentCompatibility(plugin[0]).ready,true);
  for (const row of [plugin[0],dll[0]]) {
    for (const patch of [{tag:'2.0.1'},{sha256:'0'.repeat(64)},{url:row.url + '.zip'},{size:1}])
      assert.ok(!componentCompatibility({...row,...patch}).gameSelectable);
  }
  assert.equal(candidates(releases,'universal').length,0);
  assert.ok(!componentCompatibility({...plugin[0],component:route}).gameSelectable);
});

test('an unchanged upstream release is checked once for both assets after upgrading the old plug-in-only catalog',async t=>{
  const fs=require('node:fs'), path=require('node:path'), os=require('node:os');
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'nf-reno-recheck-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const {ComponentLibrary}=require('../src/core/component-library');
  const {ComponentUpdates}=require('../src/core/component-updates');
  const repo='mavismmg/MFGAdaUnlock-RenoDx',probe=[];
  const releases=upstreamReleases();
  const updater=new ComponentUpdates(new ComponentLibrary(root),{fetcher:async(url,{headers})=>{
    if (!url.includes('/'+repo+'/releases?')) return Response.json([]);
    probe.push(headers['If-None-Match']);
    return Response.json(releases,{headers:{etag:'"same"'}});
  }});
  await require('../src/core/file-journal').atomicJson(updater.cache,{
    sourcesVersion:9,checkedAt:new Date().toISOString(),nextCheckAt:Date.now()+3600000,
    candidates:candidates(releases,'mfg'),errors:[],etags:{[repo]:'"same"'}
  });
  const assets=rows=>rows.filter(c=>c.repo===repo).map(c=>c.component).sort();
  assert.deepEqual(assets(updater.readIndex().candidates),[addon.component]);
  const checked=await updater.check();
  assert.deepEqual(probe,[undefined]);
  assert.deepEqual(assets(checked.candidates),[addon.component,route]);
  assert.deepEqual(assets(updater.readIndex().candidates),[addon.component,route]);
  assert.equal((await updater.check()).cached,true);
  assert.equal(probe.length,1);
});

test('only a verified classic add-on can replace the default RenoDX payload, without dropping its host', () => {
  const request = {kind:'enhanced',route:'native',target,config:{mfgMode:'x3'}};
  const defaults = requiredPacks(request);
  assert.ok(defaults.includes('mfg-renodx'));
  assert.ok(defaults.includes('reshade'));
  assert.deepEqual(requiredPacks({...request,customMfgAddon:true}),defaults.filter(id=>id!=='mfg-renodx'));
  assert.deepEqual(requiredPacks({...request,config:{...request.config,customMfgAddon:true}}),defaults);
  assert.ok(requiredPacks({...request,customMfgAddon:true,mfgRoute:'optiscaler'}).includes('mfg-optiscaler-170'));
});

test('a 2.0.0 override is scoped to the reviewed game and is released after its install', async t => {
  const fs=require('node:fs'), path=require('node:path'), os=require('node:os');
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'nf-reno-selection-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true}));
  const game=path.join(root,'Game');
  const deploy=require('../src/core/component-deploy');
  const filename=path.join(root,addon.fileName);
  require('./fixtures/pe').writePe(filename);
  // Only the library record is simulated here. The actual installer still
  // verifies the bytes, independently of the component library.
  const pkg={component:addon.component,files:[{rel:addon.fileName,sha256:addon.sha256,size:addon.size,bitness:64}]};
  const lib={directory:()=>root,package:()=>pkg,compatibility:componentCompatibility,verify:async()=>{}};
  assert.equal(deploy.selectedRenoAddon(game),null);
  const run=()=>deploy.managed(lib,game,{'mfg-renodx':'addon'},async()=>{
    assert.equal(deploy.selectedRenoAddon(game),filename);
    assert.equal(deploy.selectedRenoAddon(path.join(root,'Other')),null);
    deploy.claimClassicMfgFiles(game,'x3');
  });
  await run();
  assert.equal(deploy.selectedRenoAddon(game),null);
  pkg.files[0].sha256='0'.repeat(64);
  await assert.rejects(run(),/无法单独替换/);
});

test('the standalone route is manual only, protected games stay blocked, and Vulkan always uses a compatible entry', () => {
  const vk={...target,api:'vulkan',apiLabel:'Vulkan'};
  for (const api of [target,{...target,apiLabel:'DirectX 11'},vk]) {
    assert.ok(routes.componentRoutesFor(api).includes(route));
    assert.equal(routes.preferredAvailableRoute([route],route),'');
    for (const patch of [{antiCheatWarning:true},{launcherProtected:true},{bitness:32},{emulator:{}},{hasOptiScalerConfig:true}])
      assert.ok(!routes.componentRoutesFor({...api,...patch}).includes(route));
  }
  assert.deepEqual(entriesFor(vk),['winmm.dll','version.dll']);
  assert.ok(!entriesFor(target).includes('d3d11.dll'));
  assert.ok(routes.routeGpuReason(route,{name:'AMD Radeon RX 7900 XT',nvidiaPresent:false}));
  assert.ok(routes.renoMfgReason({...target,apiLabel:'DirectX 10'}));
  assert.equal(routes.routeGpuReason(route,{name:'NVIDIA GeForce RTX 4070',nvidiaPresent:true}),null);
});

test('runtime requirements distinguish native FG, game Streamline, private FG and scene DLSS, and never borrow Universal', () => {
  const packs=(patch={},graphics={})=>requiredPacks({route,target:{...target,...patch},config:{graphics}});
  const add={addFrameGeneration:true};
  assert.deepEqual(packs(),[route]);
  assert.deepEqual(packs({hasNativeDlssFg:true},add),[route]);
  assert.deepEqual(packs({hasGameStreamline:true},add),[route]);
  assert.deepEqual(packs({hasNativeDlss:true},add),[route,'sm86-native-streamline','sm86-native-fg']);
  assert.deepEqual(packs({},add),[route,'sm86-native-streamline','sm86-native-fg','sm86-native-sr']);
  assert.deepEqual(packs({}, {...add,renoEngine:'cuda'}),[route,'sm86-native-streamline','sm86-native-fg','xemfg-intel']);
  assert.deepEqual(packs({}, {renoEngine:'xmx',renoPackageId:'a'.repeat(64),neural:true}),['xemfg-intel','nr-3108']);
  assert.equal(plan({},target).privateFg,false);
  assert.equal(plan({...add, sceneDlss:false},target).privateSr,false);
});

test('interlocks are enforced by the serializer even when a stale preset contains inactive choices', () => {
  const settings={...defaults,addFrameGeneration:true,dynamic:true,multiplier:6,targetFps:144,dynamicMax:5,
    fpsCap:240,runtimeSource:2,fgPreset:3,srPreset:13,rrPreset:6,xeMultiplier:3};
  assert.equal(effective(settings,target).multiplier,0);
  assert.equal(effective(settings,target).fpsCap,0);
  assert.equal(effective(settings,target).targetFps,144);
  const xmx=effective({...settings,renoEngine:'xmx'},target);
  assert.equal(xmx.dynamic,false);
  assert.equal(xmx.fgPreset,0);
  assert.equal(xmx.fpsCap,240);
  assert.equal(xmx.sceneDlss,true);
  const cuda=effective({...settings,renoEngine:'cuda'},target);
  for(const field of ['multiplier','targetFps','dynamicMax','fpsCap','runtimeSource','srPreset','rrPreset','fgPreset']) assert.equal(cuda[field],0);
  assert.equal(cuda.sceneDlss,false);
  assert.equal(cuda.xeMultiplier,3);
  assert.equal(effective(settings,{...target,hasNativeDlssFg:true}).addFrameGeneration,false);
  for(const [field,items] of Object.entries(choices)) for(const value of items) assert.equal(parse({[field]:value})[field],value);
  for (const bad of [{dynamic:1},{entry:'../version.dll'},{multiplier:7},{neuralScale:42},{targetFps:123},{renoPackageId:'abc'}, {mfgPackageId:''},{language:'zh'}])
    assert.throws(()=>parse(bad));
});

test('portable preset carries the independent component identity and all parameters without paths', () => {
  const renoPackageId='a'.repeat(64);
  const graphics={...defaults,entry:'version.dll',renoEngine:'xmx',renoPackageId,addFrameGeneration:true,
    neural:true,neuralScale:75,perfOverlay:true,dlssMode:'dlaa',language:'zh-CN',hdrMode:2,srPreset:13};
  const preset=createPreset({name:'我的设置',route,gameName:'Orchid',settings:{graphics,neuralModelId:'310.8.SF-v2'}});
  const described=describeBuilds(preset,{ok:true,packages:[{id:renoPackageId,component:route,version:'2.0.0',
    files:[{rel:standalone.fileName,sha256:standalone.sha256}]}]});
  assert.equal(described.builds[0].files[0].sha256,standalone.sha256);
  const loaded=parsePreset(encodePreset(described));
  const {milesRuntimePair,...portable} = graphics;
  assert.deepEqual(loaded.settings.graphics,portable);
  assert.equal(loaded.settings.neuralModelId,'310.8.SF-v2');
  assert.throws(()=>parsePreset(encodePreset({...described,settings:{graphics:{...graphics,entry:'C:/winmm.dll'}}})));
});

test('2.1.1 accepts only the verified x64 release, not the legacy, repacked or add-on file', () => {
  const url='https://github.com/mavismmg/MFGAdaUnlock-RenoDx/releases/download/2.1.1/';
  const releases=[{tag_name:'2.1.1',id:45,published_at:'2026-12-24T21:57:28Z',assets:[
    {id:90,name:latest.fileName,size:21904896,digest:'sha256:5e632336e8fb909e8fbc01d6ee4452f80b21800b0c7721aa79f73173e029af87',
      browser_download_url:url+latest.fileName},
    {id:91,name:'mfgunlock-32bit.zip',size:100,digest:'sha256:'+'0'.repeat(64),browser_download_url:url+'mfgunlock-32bit.zip'}
  ]},...upstreamReleases()];
  const rows=candidates(releases,'mfg-standalone');
  assert.equal(rows.length,2);
  const current=rows.find(row=>row.tag==='2.1.1');
  assert.equal(current.sha256,latest.sha256);
  assert.ok(rows.every(row=>componentCompatibility(row).gameSelectable));
  for (const patch of [{size:22113024},{sha256:standalone.sha256},{sha256:addon.sha256},
    {tag:'2.0.0'},{url:url+addon.fileName},{bitness:32}])
    assert.equal(componentCompatibility({...current,...patch}).gameSelectable,false);
  assert.equal(componentCompatibility({...current,component:addon.component}).gameSelectable,undefined);
});

test('2.1.1 scene interlocks, Steam-only pair and versioned preset references are portable', () => {
  const options={addFrameGeneration:true,sceneFrameGeneration:false,sceneForce:true,sceneJitter:false,milesRuntimePair:true};
  const {canPair}=require('../src/shared/renodx-mfg');
  const miles={...target,steamMiles:true,milesPairAvailable:true,hasNativeDlssFg:true};
  assert.ok(canPair(miles));
  assert.equal(entriesFor(miles)[0],'d3d12.dll');
  assert.equal(plan({entry:'version.dll'},miles).entry,'version.dll');
  assert.equal(entriesFor({...miles,steamMiles:false})[0],'dxgi.dll');
  const packs=(t,id='')=>requiredPacks({route,target:t,config:{graphics:{renoPackageId:id,milesRuntimePair:true}}});
  assert.deepEqual(packs(miles,legacyPack),[legacyPack,'sm86-native-fg','sm86-native-streamline']);
  for (const patch of [{steamMiles:false},{api:'vulkan'},{milesPairAvailable:false},{hasNativeDlssFg:false}])
    assert.throws(()=>packs({...miles,...patch}),/迈尔斯/);
  const settings=effective(options,target);
  assert.equal(settings.sceneFrameGeneration,false);
  assert.equal(settings.sceneForce,true);
  assert.equal(settings.sceneJitter,false);
  for (const patch of [{renoEngine:'cuda'},{renoPackageId:legacyPack},{addFrameGeneration:false}]) {
    const g=effective({...options,...patch},target);
    assert.equal(g.sceneFrameGeneration,true);
    assert.equal(g.sceneJitter,true);
  }
  const preset=renoPackageId=>createPreset({name:'Scene',route,gameName:'Game',settings:{graphics:{...options,renoPackageId}}});
  const current=parsePreset(encodePreset(preset('')));
  assert.deepEqual(current.settings.graphics,{addFrameGeneration:true,sceneFrameGeneration:false,sceneForce:true,sceneJitter:false,renoPackageId:''});
  const runtimePacks=require('../src/core/runtime-catalog.json').packs;
  const legacy=parsePreset(encodePreset(describeBuilds(preset(legacyPack),{ok:true,runtimePacks})));
  assert.deepEqual(legacy.settings.graphics,{addFrameGeneration:true,renoPackageId:legacyPack});
  assert.equal(legacy.builds[0].kind,'runtime');
  assert.equal(legacy.builds[0].version,'2.0.0');
  assert.equal(legacy.builds[0].files[0].sha256,standalone.sha256);
  assert.throws(()=>parse({renoPackageId:'mfg-renodx-standalone-211'}));
});
