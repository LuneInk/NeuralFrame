'use strict';

process.env.NEURALFRAME_USE_RUST='0';
const path=require('node:path');
const fs=require('node:fs');
const os=require('node:os');
const test=require('node:test');
const assert=require('node:assert/strict');
const engine = require('../../src-tauri/neuralframe.node');
const ini=require('../../src/core/feeder-config');
const mfg=require('../../src/core/mfg-manager');
const neural=require('../../src/core/neural-models');
const {writePe,writeNr,writeProvider}=require('../fixtures/pe');
const payloadDir=process.env.NEURALFRAME_TEST_PAYLOAD_DIR;
const inspect=(operation,data)=>JSON.parse(engine.inspectEnhanced(operation,JSON.stringify(data)));
function scratch(t) {
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'nf-enhanced-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true,maxRetries:5}));
  return root;
}

test('foreign receipts are rebased after a move and do not adopt out-of-tree RHI proxies', t=>{
  const root=scratch(t),gameDir=path.join(root,'Game'),dir=path.join(gameDir,'bin'),localAppData=path.join(root,'local');
  const exe=path.join(dir,'Game.exe'),oldRoot=path.join(root,'old','Game'),oldExe=path.join(oldRoot,'bin','Game.exe');
  const foreign=require('../../src/core/foreign-installs');
  const scan={chosen:{path:exe,rel:path.relative(gameDir,exe),hasOptiScalerConfig:true},reshade:{installed:false}};
  function write(file,data) {
    fs.mkdirSync(path.dirname(file),{recursive:true});
    fs.writeFileSync(file,JSON.stringify(data));
  }
  write(exe,{});
  const verify=()=>{
    for(const own of [true,false]) for(const profile of [null,localAppData]){
      const options={localAppData:profile,scan,hasOwnManifest:own};
      assert.deepEqual(inspect('foreign',{gameDir,...options}),foreign.inspectForeignInstalls(gameDir,options));
      assert.deepEqual(inspect('customDlls',{gameDir,folders:[dir],localAppData:profile}),
        [...foreign.rhiCustomDlls(gameDir,[dir],profile).values()]);
    }
  };
  verify();
  scan.reshade={installed:true,kind:'proxy',version:'6.6',file:'dxgi.dll'};
  verify();
  for(const exePath of [oldExe,exe,'',path.join(root,'unrelated','Game.exe')]){
    assert.equal(inspect('recordedRoot',{gameDir,exePath}),foreign.recordedRootForGame(exePath,gameDir));
  }
  write(path.join(gameDir,'_DLSS5Master_Backup','manifest.json'),{Route:'Host64',Exe:'Game.exe',Added:['a','b']});
  write(path.join(localAppData,'DLSS5Manager','Installs','receipt.json'),{ExecutablePath:oldExe,Files:[{TargetPath:oldExe},{TargetPath:path.join(root,'fake')}]});
  write(path.join(localAppData,'RHI','installed.json'),{Records:[{InstallPath:dir,InstalledFileName:'Game.exe',ModName:'test'}]});
  write(path.join(localAppData,'RHI','custom_dll_installs.json'),{files:[
    {InstallPath:dir,Source:'Original.dll',InstalledAs:'d3d11.dll',Sha256:'A'.repeat(64)},
    {InstallPath:root,Source:'Unsafe.dll',InstalledAs:'dxgi.dll'}]});
  write(path.join(dir,'rhi_install.txt'),{components:{'CustomDll:Original.dll':{files:['d3d11.dll','../invalid.dll']}}});
  verify();
});

test('only observed, present ReShade add-ons with error 1114 are proposed for early loading',t=>{
  const gameDir=scratch(t),dir=path.join(gameDir,'bin'),exe=path.join(dir,'game.exe');
  const scan={chosen:{path:exe}},foreign=require('../../src/core/foreign-installs');
  const logText=[
    'Failed to load add-on from "C:\\mods\\renodx-dlss5.addon64" with error code 1114',
    "Failed to load 'dlss5-feed.addon32' with error code 1114",
    'Failed to load "renodx-dlss.addon64" with error code 1114',
    'Failed to load "gitc-uplift.addon64" with error code 1114',
    'Failed to load "renodx-mfgunlock.addon64" with error code 11140',
    'Failed to load "ThirdParty.addon64" with error code 1114'
  ].join('\r\n');
  assert.deepEqual(inspect('earlyCandidates',{logText}),foreign.parseEarlyLoadCandidatesFromLog(logText));
  for(const folder of [dir,path.join(dir,'host64')]){
    fs.mkdirSync(folder,{recursive:true});
    fs.writeFileSync(path.join(folder,'ReShade.log'),logText);
    for(const name of ['renodx-dlss5.addon64','gitc-uplift.addon64','dlss5-feed.addon32','ThirdParty.addon64']) fs.writeFileSync(path.join(folder,name),'');
  }
  fs.writeFileSync(path.join(dir,'ReShade.ini'),'[ADDON]\r\nLoadFromDllMain=.\\gitc-uplift.addon64\r\n');
  for(const manifest of [null,{game:{exe:path.relative(gameDir,exe)}},{date:new Date(Date.now()+120000).toISOString()}]){
    assert.deepEqual(inspect('earlyLoad',{gameDir,scan,manifest}),foreign.inspectReShadeEarlyLoad(gameDir,scan,manifest));
  }
});

test('safe hooks keep all foreign DLLs and preserve Vulkan layer architecture checks',t=>{
  const exeDir=scratch(t),{selectSafeReShadeHook}=require('../../src/core/apply');
  const {addonLayer}=require('../../src/core/vulkan-layer');
  for(const name of ['','dxgi.dll','d3d11.dll','d3d12.dll','dinput8.dll','opengl32.dll']){
    if(name)fs.writeFileSync(path.join(exeDir,name),'foreign');
    for(const api of ['dxgi','d3d8','d3d9','ddraw','d3d10','opengl']) for(const apiLabel of ['11','12']){
      const requestedProxy=apiLabel==='11'?'dxgi':'d3d11';
      assert.deepEqual(inspect('safeHook',{exeDir,api,apiLabel,requestedProxy}),selectSafeReShadeHook(exeDir,api,apiLabel,requestedProxy));
    }
  }
  for(const bitness of [32,64]){
    const file=path.join(payloadDir||exeDir,'reshade-vulkan','ReShade64.json');
    assert.equal(inspect('addonLayer',{file,bitness}),addonLayer(file,bitness));
  }
});

test('classic MFG support preserves unknown GPUs, absent NVIDIA adapters and per-engine restrictions',t=>{
  const gameDir=scratch(t);
  const exe=writePe(path.join(gameDir,'Game.exe'));
  for(const gpuName of ['','RTX 2080','RTX 3060','RTX 4070 Laptop','RTX 4090','RTX 5080','AMD Radeon']) {
    for(const nvidiaPresent of [false,true,null]) for(const hardwareProfile of [null,'rtx40_laptop','rtx50_desktop']) {
      const standaloneEngine={component:'mfg-universal',compatible:true,verified:true,sha256:'f'.repeat(64),version:'1.8.0'};
      const input={gpuName,driverVersion:'600.01',hardwareProfile,nvidiaPresent,standaloneEngine};
      assert.deepEqual(inspect('mfgGpu',input),mfg.evaluateMfgGpuSupport(gpuName,input.driverVersion,hardwareProfile,standaloneEngine,nvidiaPresent));
    }
  }
  for(const api of ['dxgi','vulkan']) for(const hasNativeDlssFg of [true,false]) {
    for(const manifest of [null,{route:'optiscaler'}])for(const requested of ['auto','mfg-unlocker-asi','renodx-mfgunlock']){
      const target={path:exe,api,hasNativeDlssFg};
      assert.deepEqual(inspect('mfgTarget',{target,manifest,requested}),mfg.classicMfgTarget(target,manifest,requested));
    }
  }
});

test('neural and MFG status match for game-only models, legacy profile records, classic add-ons and ASI controls',async t=>{
  const root=scratch(t),gameDir=path.join(root,'Cyberpunk 2077'),exeDir=path.join(gameDir,'Bin');
  const options={gpuName:'RTX 4070 Laptop',driverVersion:'612.00',userDataDir:path.join(root,'profile'),payloadDir:path.join(root,'empty')};
  const scan={chosen:null,exeCandidates:[],dlssFiles:[],streamlineFiles:[],hasBackup:false};
  const serial=value=>JSON.parse(JSON.stringify(value));
  const compare=async()=>{
    const data={gameDir,scan,options};
    assert.deepEqual(inspect('neuralStatus',data),serial(await neural.inspectGameNeuralStatus(gameDir,{...options,scanResult:scan})));
    assert.deepEqual(inspect('mfgStatus',data),serial(await mfg.inspectGameMfgStatus(gameDir,{...options,scanResult:scan})));
    assert.deepEqual(inspect('mfgConfig',{exeDir}),serial(mfg.readCurrentMfgConfiguration(exeDir)));
  };
  fs.mkdirSync(gameDir);
  await compare();
  scan.chosen={path:writePe(path.join(exeDir,'Game.exe')),api:'dxgi',apiLabel:'DirectX 12',bitness:64,name:'Game.exe',hasNativeDlssFg:true};
  scan.exeCandidates=[scan.chosen];
  await compare();
  const source=writeNr(path.join(exeDir,'nvngx_dlssnr.dll'));
  const model=neural.inspectNeuralModelBinary(source);
  writePe(path.join(exeDir,'nvngx_dlss.dll'),{text:'nvngx_dlss.pdb',version:'310.9.1.0'});
  writePe(path.join(exeDir,'nvngx_dlssg.dll'),{text:'nvngx_dlssg.pdb',version:'310.9.16.0'});
  scan.streamlineFiles=[{name:'sl.interposer.dll',bitness:64,version:'2.13.0'},{name:'sl.dlss_g.dll',bitness:32,version:'old'}];
  scan.install={exe:'Bin\\Game.exe',route:'optiscaler',optiscaler:{installed:true}};
  const backup=path.join(gameDir,'_DLSS5_Backup');
  fs.mkdirSync(backup);
  fs.writeFileSync(path.join(backup,'manifest.json'),JSON.stringify({version:1,game:{exe:'Bin\\Game.exe'},
    neuralRendering:{mode:'off',modelId:'310.9.16-oct2026',rememberedModelId:'custom-'+model.sha256.slice(0,8),runtimeStack:'baseline-310.9.1'}}));
  scan.hasBackup=true;
  await compare();
  writePe(path.join(exeDir,'OptiScaler','plugins','MFGUnlocker.asi'));
  fs.writeFileSync(path.join(exeDir,'RTXMFG-Universal.json'),JSON.stringify({multiplier:4,enabled:false,temporalFix:true}));
  for(const output of ['dlssg','xess']) {
    fs.writeFileSync(path.join(exeDir,'OptiScaler.ini'),'[DlssNr]\nEnabled=true\n[MfgUnlock]\nEnabled=false\n[DLSSG]\nOverrideInterpolationCount=2\n[FrameGen]\nFGOutput='+output);
    await compare();
  }
  writePe(path.join(exeDir,'renodx-mfgunlock.addon64'));
  for(const text of ['Enabled=0','ForceMultiplier=4\nAdaptiveQualityProfile=2','TemporalFix=0\nForceMultiplier=2']){
    fs.writeFileSync(path.join(exeDir,'ReShade.ini'),'[RenoDX.MFGUnlock]\n'+text);
    await compare();
  }
  if(payloadDir){
    options.payloadDir=payloadDir;
    const sourceMfg=path.join(payloadDir,mfg.MFG_UNLOCKERS.renodxAddon.relPath);
    if(fs.existsSync(sourceMfg)) fs.copyFileSync(sourceMfg,path.join(exeDir,'renodx-mfgunlock.addon64'));
    await compare();
  }
});

test('combined checks filter disabled MFG warnings, validate exports and bind receipts to the chosen executable',t=>{
  const gameDir=scratch(t),exeDir=path.join(gameDir,'bin');
  const manager=require('../../src/core/combined-manager');
  const hardware={gpu:{name:'RTX 4090',driver:'617.11',vramTotalMB:10240}};
  const hardwareProfile='rtx40_desktop',resourceTier='full';
  const scan={chosen:null,exeCandidates:[]};
  const nr={installed:true,mode:'latest_compatible',dependencies:{consumerAddons:['renodx-dlss5.addon64']}};
  const fg={currentConfig:{installed:true,mode:'x3',backend:'renodx-mfgunlock',recognizedBuild:true},gpuSupport:{hardwareFlipMetering:true},
    knownGame:{hdrFix:true},dlssg:{valid:false},conflicts:[{severity:'error',code:'UNSUPPORTED_API_FOR_MFG'},{severity:'warning',code:'OTHER'}]};
  const verify=()=>{
    for(const launcherProtected of [true,false]){
      const data={gameDir,scan,neural:nr,mfg:fg,hardware,hardwareProfile,launcherProtected,resourceTier};
      const expected=manager.evaluateCoExecutionChecks(gameDir,scan,nr,fg,hardware,hardwareProfile,launcherProtected,resourceTier);
      assert.deepEqual(inspect('coExecution',data),JSON.parse(JSON.stringify(expected)));
    }
  };
  verify();
  scan.chosen={path:writePe(path.join(exeDir,'Game.exe')),api:'dxgi',apiLabel:'DirectX 12',bitness:64,name:'Game.exe',hasNativeDlssFg:true};
  scan.exeCandidates=[scan.chosen];
  const create=(name,symbols,version)=>({name,path:writePe(path.join(exeDir,name),{exports:symbols,version}),version,bitness:64,rel:path.join('bin',name)});
  scan.dlssFiles=[create('nvngx_dlss.dll',['NVSDK_NGX_D3D12_EvaluateFeature'],'2.5.0.0')];
  scan.streamlineFiles=[create('sl.reflex.dll',['slGetPluginFunction'],'2.3.0.0')];
  verify();
  const backup=path.join(gameDir,'_DLSS5_Backup');
  fs.mkdirSync(backup);
  const manifest={version:1,route:'native',game:{exe:'bin\\Game.exe'},added:[],replaced:[{rel:scan.dlssFiles[0].rel,oldVersion:'2.1.0',newVersion:'3.8.0'}]};
  const save=()=>fs.writeFileSync(path.join(backup,'manifest.json'),JSON.stringify(manifest));
  save(); verify();
  manifest.game.exe='bin\\Other.exe';save();verify();
  manifest.route='feeder';manifest.added.push(scan.dlssFiles[0].rel);save();verify();
  if(payloadDir && fs.existsSync(path.join(payloadDir,'reshade-vulkan','ReShade64.dll'))){
    fs.copyFileSync(path.join(payloadDir,'reshade-vulkan','ReShade64.dll'),path.join(exeDir,'dxgi.dll'));
    for(const backend of ['renodx-mfgunlock','mfg-unlocker-asi'])for(const mode of ['off','x2','x5']){
      fg.currentConfig={installed:true,mode,backend,recognizedBuild:true};
      fs.writeFileSync(path.join(exeDir,'ReShade.ini'),'[RenoDX.MFGUnlock]\nRuntimeSelectionMode=1\nQualityGuardMode=2\nBoundaryArtifactMitigationMode=1\n');
      verify();
      fs.writeFileSync(path.join(exeDir,'ReShade.ini'),'[ADDON]\nDisabledAddons=renodx-dlss5.addon64\n');
      verify();
    }
  }
});

async function compareCombined(gameDir,scan,options) {
  const manager=require('../../src/core/combined-manager');
  const expected=JSON.parse(JSON.stringify(await manager.inspectCombinedStatus(gameDir,{...options,scanResult:scan})));
  const actual=inspect('combinedStatus',{gameDir,scan,options});
  for(const key of Object.keys(expected))assert.deepEqual(actual[key],expected[key]);
  assert.deepEqual(Object.keys(actual).sort(),Object.keys(expected).sort());
  return actual;
}

test('combined status matches resource selection, active and disabled modules, API changes, and optional route receipts',async t=>{
  const gameDir=scratch(t),bin=path.join(gameDir,'Bin'),userDataDir=path.join(gameDir,'profile');
  const optional=require('../../src/core/optional-graphics');
  const options={detectedHardware:{gpu:{name:'NVIDIA GeForce RTX 4070 Laptop GPU',driver:'612.01',vramTotalMB:8192,nvidiaPresent:true},
    display:null,cpu:{name:'Test CPU'}},payloadDir:path.join(gameDir,'payload'),userDataDir};
  const scan={chosen:null,exeCandidates:[],dlssFiles:[],streamlineFiles:[],upscalerFiles:[],hasBackup:false};
  const serial=value=>JSON.parse(JSON.stringify(value));
  const verify=()=>compareCombined(gameDir,scan,options);
  await verify();
  const exe=writePe(path.join(bin,'Game.exe'));
  scan.chosen={path:exe,rel:path.relative(gameDir,exe),name:'Game.exe',bitness:64,api:'dxgi',apiLabel:'DirectX 12',hasNativeDlss:false,hasNativeDlssFg:false};
  scan.exeCandidates=[scan.chosen];
  await verify();
  const backup=path.join(gameDir,'_DLSS5_Backup');
  fs.mkdirSync(backup);
  const manifest={version:1,game:{exe:scan.chosen.rel,api:'dxgi'},route:'feeder',replaced:[],added:[],hardwareProfile:'rtx50_desktop',
    neuralRendering:{mode:'off',hardwareProfile:'rtx40_laptop',runtimeStack:'baseline-310.9.1',updatedAt:'2026-08-01T00:00:00.000Z'},
    mfg:{mode:'x2',resourcePreset:'auto',runtimeStack:'oct2026-310.9.16',updatedAt:'2026-01-01T00:00:00.000Z'}};
  const save=()=>fs.writeFileSync(path.join(backup,'manifest.json'),JSON.stringify(manifest));
  save();
  scan.hasBackup=true;
  await verify();
  for(const apiOverride of ['d3d11','vulkan','auto']){
    options.apiOverride=apiOverride;
    for(const settings of [{hardwareProfile:'rtx40_desktop'},{resourcePreset:'saving'},{resourcePreset:'full'}]){
      Object.assign(options,{hardwareProfile:undefined,resourcePreset:undefined},settings);
      await verify();
    }
  }
  for(const route of ['hud','anr','anr-addon','sm86','sm86-delta','xemfg','xemfg-optiscaler','optifg','mfg-scene-feed']){
    manifest.route=route;
    const name=route.startsWith('anr')?'nr_fg.ini':'dlssg_sm86.ini';
    const file=path.join(bin,name);
    if(route.startsWith('anr'))fs.writeFileSync(file,'max_generated=2\nscene_cut=1\n');
    else fs.writeFileSync(file,'[FrameGeneration]\nMaxGeneratedFrames=3\nEngine=XeSS\n[General]\nEnabled=0\n');
    manifest.graphicsRoute={settings:[path.relative(gameDir,file)],files:{},neural:false};
    save();
    assert.deepEqual(inspect('optionalStatus',{gameDir,manifest,userDataDir}),serial(optional.inspect(gameDir,manifest,userDataDir)));
    await verify();
  }
});

test('Encore DX11 reports measured file ownership, player JSONC and missing or changed resources',async t=>{
  const reference=payloadDir&&path.join(payloadDir,'enhanced/encore/rtx-encore.dll');
  if(!reference||!fs.existsSync(reference))return t.skip('Encore release unavailable');
  const root=scratch(t),gameDir=path.join(root,'Game');
  const exe=writePe(path.join(gameDir,'Game.exe'),{text:'D3D11CreateDevice',size:131072});
  const options={payloadDir:path.join(root,'empty'),userDataDir:path.join(root,'profile'),
    detectedHardware:{gpu:{name:'NVIDIA GeForce RTX 4070 Laptop GPU',driver:'621.14',vramTotalMB:8192,nvidiaPresent:true}}};
  const check=async()=>compareCombined(gameDir,await require('../../src/core/scan').scanGame(gameDir,exe),options);
  const proxy=path.join(gameDir,'version.dll'),cfg=path.join(gameDir,'rtx-encore.jsonc');
  fs.copyFileSync(reference,proxy);
  const actualHash=file=>require('node:crypto').createHash('sha256').update(fs.readFileSync(file)).digest('hex');
  const files={'version.dll':actualHash(proxy)};
  for(const name of ['sl.interposer.dll','sl.common.dll','sl.dlss_g.dll','sl.reflex.dll','sl.pcl.dll','nvngx_dlssg.dll']){
    const file=writePe(path.join(gameDir,name),{version:name==='nvngx_dlssg.dll'?[310,9,16,0]:[2,14,16,0]});
    files[name]=actualHash(file);
  }
  const manifest={version:1,route:'encore',game:{exe:'Game.exe',api:'dxgi',bitness:64},
    added:[...Object.keys(files),'rtx-encore.jsonc'],replaced:[],
    encore:{version:require('../../src/core/engine-packages').recommended('encore').version,proxy:'version.dll',files}};
  const backup=path.join(gameDir,'_DLSS5_Backup');
  fs.mkdirSync(backup);
  fs.writeFileSync(path.join(backup,'manifest.json'),JSON.stringify(manifest));
  const settings={configVersion:4,frameGeneration:{frameGenerationWithoutGameFg:true,mode:'fixed',multiplier:3},
    renderingEngines:{frameGenerationEngine:'dlss-fg'}};
  const save=()=>fs.writeFileSync(cfg,'// Player settings\r\n'+JSON.stringify(settings,null,2));
  save();
  const first=await check();
  assert.equal(first.encore.filesPresent,true);
  assert.equal(first.mfg.currentConfig.mode,'x3');
  assert.equal(first.diagnostics.coExecution.vramBudget.level,'unknown');
  assert.equal(first.diagnostics.dllConflicts.some(c=>c.code==='UNSUPPORTED_API_FOR_MFG'),false);
  settings.neuralRendering={core:{nrEnabled:true,nrResolution:'custom',nrResolutionScale:65}};
  save();
  await check();
  writeNr(path.join(gameDir,'nvngx_dlssnr.dll'));
  await check();
  fs.writeFileSync(cfg,'{ invalid }');
  assert.ok((await check()).encore.error);
  save();
  fs.unlinkSync(path.join(gameDir,'sl.pcl.dll'));
  assert.equal((await check()).encore.filesPresent,false);
  fs.appendFileSync(proxy,'drift');
  assert.equal((await check()).encore.engine.verified,false);
});

function assertChanges(gameDir,changes){
  for(const [name,expected] of Object.entries(changes)){
    const file=path.join(gameDir,name);
    const sha=fs.existsSync(file)?require('node:crypto').createHash('sha256').update(fs.readFileSync(file)).digest('hex'):null;
    assert.equal(sha,expected,name);
  }
}

async function comparePreview(operation,gameDir,options,work) {
  const scan=await require('../../src/core/scan').scanGame(gameDir,options.exePath);
  const selected=require('../../src/core/game-api').withGameApi(scan,options.apiOverride);
  const actual=inspect(operation,{gameDir,scan:selected,options});
  assert.equal(actual.error,undefined,JSON.stringify(actual.error));
  const events=[];
  const result=await work(gameDir,options,event=>events.push(event));
  const canonical=value=>JSON.parse(JSON.stringify(value,(key,v)=>['date','updatedAt','backupPrefix'].includes(key)?undefined:v));
  if(operation==='previewOptional') assert.deepEqual(canonical(actual.result),canonical(result));
  else assert.deepEqual(actual.result,JSON.parse(JSON.stringify(result)));
  assert.deepEqual(actual.events,JSON.parse(JSON.stringify(events)));
  assertChanges(gameDir,actual.hashes);
  const saved=require('../../src/core/backend-manager').readManifest(gameDir);
  assert.deepEqual(canonical(actual.manifest),canonical(saved));
}

test('native neural preview matches on-disk installs, preserved tuning, deep upgrades and disable',async t=>{
  const root=scratch(t),gameDir=path.join(root,'Game'),userDataDir=path.join(root,'profile'),payloadDir=path.join(root,'payload');
  const exePath=writePe(path.join(gameDir,'Game.exe'),{text:'D3D12CreateDevice'});
  writePe(path.join(payloadDir,'streamline','nvngx_dlss.dll'),{version:'3.9.1.0',text:'nvngx_dlss.pdb'});
  writePe(path.join(gameDir,'Data','Plugins','nvngx_dlss.dll'),{version:'2.2.0.0',text:'nvngx_dlss.pdb'});
  const model=neural.importNeuralModel(writeNr(path.join(root,'model','nvngx_dlssnr.dll')),userDataDir);
  const options={exePath,userDataDir,payloadDir,gpuName:'RTX 4070',apiOverride:'d3d12',modelId:model.id,
    expectedSha256:model.sha256,hardwareProfile:'rtx40_desktop',mode:'latest_compatible'};
  const compare=()=>comparePreview('previewNeural',gameDir,options,neural.applyNeuralModelSelection);
  assert.equal(inspect('previewNeural',{gameDir,scan:{},options}).error.code,'errNoExe');
  fs.writeFileSync(path.join(gameDir,'ReShade.ini'),'[RenoDX.DLSS5]\r\nNRIntensity=0.34\r\nNRMaxWorksets=7\r\n');
  await compare();
  options.resourcePreset='saving';options.resourceTier='saving';
  await compare();
  options.mode='off';
  await compare();
  await compare();
});

test('classic MFG preview preserves adapter-specific settings and release ownership',async t=>{
  if(!payloadDir||!fs.existsSync(path.join(payloadDir,mfg.MFG_UNLOCKERS.renodxAddon.relPath))) return t.skip('MFG payload not installed');
  const root=scratch(t),gameDir=path.join(root,'Game'),userDataDir=path.join(root,'profile');
  const exePath=writePe(path.join(gameDir,'Game.exe'),{text:'D3D12CreateDevice'});
  const provider=path.join(payloadDir,'streamline','nvngx_dlssg.dll');
  fs.copyFileSync(provider,path.join(gameDir,'nvngx_dlssg.dll'));
  const options={exePath,userDataDir,payloadDir,gpuName:'RTX 4070',apiOverride:'d3d12',
    hardwareProfile:'rtx40_desktop',mode:'x3',backend:'renodx-mfgunlock'};
  const compare=()=>comparePreview('previewMfg',gameDir,options,mfg.applyMfgConfiguration);
  assert.equal(inspect('previewMfg',{gameDir,scan:{},options:{...options,nvidiaPresent:false}}).error.code,'errMfgNvidiaRequired');
  await compare();
  options.gpuName='RTX 5080';options.hardwareProfile='rtx40_laptop';options.hdrCompatibility=true;
  await compare();
  options.mode='off';
  await compare();
});

function optionalGame(t,route) {
  const root=scratch(t),gameDir=path.join(root,'Game'),userDataDir=path.join(root,'profile');
  const exePath=writePe(path.join(gameDir,route==='sm86-delta'?'Binaries/Win64/DeltaForceClient-Win64-Shipping.exe':'Bin/Game.exe'),{text:'D3D12CreateDevice'});
  const bin=path.dirname(exePath);
  const options={gameDir,exePath,userDataDir,payloadDir,route,bitness:64,api:'dxgi',apiLabel:'DirectX 12',
    apiOverride:'d3d12',gpuName:'NVIDIA GeForce RTX 4070',antiCheatAcknowledged:true,
    target:{path:exePath,api:'dxgi',apiLabel:'DirectX 12',bitness:64,hasNativeDlssFg:true},graphics:{}};
  const copy=(source,dest)=>{
    fs.mkdirSync(path.dirname(path.join(bin,dest)),{recursive:true});
    fs.copyFileSync(path.join(payloadDir,source),path.join(bin,dest));
  };
  const compare=()=>comparePreview('previewOptional',gameDir,options,()=>
    require('../../src/core/file-journal').transaction(gameDir,()=>require('../../src/core/optional-graphics').install(options)));
  return {root,gameDir,bin,userDataDir,exePath,options,copy,compare};
}
for(const route of ['sm86','sm86-delta','anr','anr-addon','hud','xemfg','xemfg-optiscaler']){
  test('optional preview preserves owned files and menu choices for '+route,async t=>{
    if(!payloadDir||!fs.existsSync(path.join(payloadDir,'enhanced','mfg','MFGUnlocker.dll')))return t.skip('optional payload not installed');
    const {root,gameDir,exePath,bin,options,copy,compare}=optionalGame(t,route);
    const control=path.join(bin,'RTXMFG-Universal.json');
    if(route==='xemfg'){
      options.target.hasXeMfgDx12Upscaler=true;
      options.target.hasGameStreamlineFg=true;
      options.graphics={xeMode:'compatibility',multiplier:4};
      fs.writeFileSync(control,JSON.stringify({multiplier:1,mode:'follow',followGame:true,xemfgStreamline:1,custom:7}));
    }else if(route==='xemfg-optiscaler'){
      fs.writeFileSync(path.join(bin,'OptiScaler.ini'),'[Libraries]\r\nOptiDllPath=auto\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n[FrameGen]\r\nFGInput=auto\r\nFGOutput=auto\r\n[User]\r\nKeep=me\r\n');
      copy('streamline/nvngx_dlss.dll','nvngx_dlss.dll');
      copy('enhanced/components/XeMFG-OptiScaler-v1.7.1.dll','winmm.dll');
      for(const name of ['libxell.dll','libxess_fg.dll'])copy('enhanced/xemfg-intel/'+name,'OptiScaler/'+name);
      options.target=(await require('../../src/core/scan').scanGame(gameDir,exePath)).chosen;
    }else if(route==='anr-addon'){
      fs.writeFileSync(path.join(bin,'OptiScaler.ini'),'[Private]\r\nOptiDllPath=Unrelated\r\n[Libraries]\r\nOptiDllPath=GameProviders\r\n[PrivateSettings]\r\nKeep=original');
      copy('enhanced/anr/dxgi.dll','dxgi.dll');
      options.graphics={multiplier:6,sceneCut:true};
    }else if(route==='sm86-delta'){
      const original=process.env.LOCALAPPDATA;
      process.env.LOCALAPPDATA=path.join(root,'local');
      fs.mkdirSync(process.env.LOCALAPPDATA);
      t.after(()=>{if(original)process.env.LOCALAPPDATA=original;else delete process.env.LOCALAPPDATA;});
      options.graphics={multiplier:6};
    }else if(route==='hud'){
      fs.writeFileSync(path.join(bin,'ReShade.ini'),'\ufeff[ADDON]\r\nDisabledAddons=user.addon64,dlss5-zh-cn.addon64\r\n[Player]\r\nName=中文\r\n','utf16le');
      options.monitorMode=2;options.monitorCorner=0;
    }else if(route==='sm86')options.graphics={multiplier:4,engine:'XeSS'};
    else options.graphics={multiplier:3};
    await compare();
    if(route==='xemfg'){
      const data=JSON.parse(fs.readFileSync(control,'utf8'));
      fs.writeFileSync(control,JSON.stringify({...data,custom:9,xemfgFrames:5}));
      options.graphics={xeMode:'auto'};
    }else if(route==='xemfg-optiscaler'){
      const file=path.join(bin,'OptiScaler.ini');
      fs.writeFileSync(file,ini.setIni(fs.readFileSync(file,'utf8'),'FrameGen','Enabled','false'));
    }else if(route==='hud'){
      options.monitorSettingsOnly=true;
      options.monitorMode=0;options.monitorCorner=3;
    }else options.graphics={multiplier:2};
    await compare();
    const receipt=require('../../src/core/backend-manager').readManifest(gameDir);
    const first=Object.keys(receipt.graphicsRoute.files)[0];
    if(first){
      fs.writeFileSync(path.join(gameDir,first),'player-owned bytes');
      const failed=inspect('previewOptional',{gameDir,options});
      assert.equal(failed.error?.code,'errGraphicsRoute');
      assert.equal(fs.readFileSync(path.join(gameDir,first),'utf8'),'player-owned bytes');
    }
  });
}

test('OptiFG preview authenticates an existing host and preserves the player toggle',async t=>{
  const release=path.resolve(__dirname,'../../vendor/runtime-tests/components/OptiScaler-0.8.92-presr');
  if(!fs.existsSync(path.join(release,'OptiScaler.dll')))return t.skip('OptiFG host unavailable');
  const {gameDir,exePath,bin,options,compare}=optionalGame(t,'optifg');
  const cfg=path.join(bin,'OptiScaler.ini');
  fs.mkdirSync(path.join(bin,'OptiScaler'));
  fs.copyFileSync(path.join(release,'OptiScaler.dll'),path.join(bin,'dxgi.dll'));
  fs.copyFileSync(path.join(release,'OptiScaler.ini'),cfg);
  for(const dll of ['amd_fidelityfx_loader_dx12.dll','amd_fidelityfx_framegeneration_dx12.dll','amd_fidelityfx_upscaler_dx12.dll']){
    fs.copyFileSync(path.join(release,'OptiScaler',dll),path.join(bin,'OptiScaler',dll));
  }
  writeProvider(path.join(bin,'ffx_fsr2_api_x64.dll'),['ffxFsr2ContextCreate','ffxFsr2ContextDestroy','ffxFsr2ContextDispatch']);
  writeProvider(path.join(bin,'ffx_fsr2_api_dx12_x64.dll'),['ffxFsr2GetInterfaceDX12']);
  options.target=(await require('../../src/core/scan').scanGame(gameDir,exePath)).chosen;
  options.gpuName='AMD Radeon RX 6800';
  await compare();
  fs.writeFileSync(cfg,ini.setIni(fs.readFileSync(cfg,'utf8'),'FrameGen','Enabled','false'));
  await compare();
});

const mfgArchives=process.env.NEURALFRAME_MFG_ARCHIVES_DIR||process.env.NEURALFRAME_COMPONENT_UPDATE_FIXTURES;
function wuwaGame(t) {
  const root=scratch(t),gameDir=path.join(root,'Game'),kuro=path.join(gameDir,'Wuthering Waves Game');
  const exe=writePe(path.join(kuro,'Client/Binaries/Win64/Client-Win64-Shipping.exe'),{text:'D3D12CreateDevice',size:131072});
  const bin=path.dirname(exe),proxy=path.join(bin,'version.dll');
  fs.writeFileSync(path.join(kuro,'Wuthering Waves.exe'),'launcher');
  const chosen={path:exe,rel:path.relative(gameDir,exe),name:path.basename(exe),api:'dxgi',apiLabel:'DirectX 12',bitness:64};
  const scan={chosen,exeCandidates:[chosen],dlssFiles:[],streamlineFiles:[],upscalerFiles:[],hasBackup:false};
  const options={userDataDir:path.join(root,'profile'),payloadDir:path.join(root,'empty'),driverVersion:'617.42'};
  const settings={version:13,mode:'fixed',multiplier:3,followGame:false,xemfgStandalone:1,xemfgFrames:5,xemfgDynamic:1,
    dlss5:true,dlss5ResolutionScale:65,dlss5CharacterMask:true,customHotkey:115};
  const control=(folder=bin)=>{
    fs.mkdirSync(folder,{recursive:true});
    fs.writeFileSync(path.join(folder,'RTXMFG-Universal.json'),JSON.stringify(settings));
  };
  return {root,gameDir,bin,proxy,scan,options,control};
}

test('an alternate legacy ASI catalog is confined to read-only binding diagnostics',async t=>{
  const {gameDir,proxy,scan,options,control}=wuwaGame(t);
  writePe(proxy);
  control();
  const legacyAsi={version:'1.7.0.1145',sha256:require('node:crypto').createHash('sha256').update(fs.readFileSync(proxy)).digest('hex')};
  Object.assign(options,{gpuName:'AMD Radeon RX 7800 XT',nvidiaPresent:false,legacyAsi});
  const data={gameDir,scan,options};
  assert.doesNotMatch(inspect('mfgStatus',data).statusBadge,/外部 XeMFG/);
  assert.match(inspect('mfgStatus',{...data,legacyAsi}).statusBadge,/外部 XeMFG/);
  assert.equal(inspect('neuralStatus',{...data,legacyAsi}).dependencies.hasConsumer,true);
  const combined=inspect('combinedStatus',{...data,legacyAsi,options:{...options,detectedHardware:{gpu:{name:options.gpuName,nvidiaPresent:false}}}});
  assert.doesNotMatch(combined.mfg.statusBadge,/外部 XeMFG/);
  fs.appendFileSync(proxy,'changed');
  assert.doesNotMatch(inspect('mfgStatus',{...data,legacyAsi}).statusBadge,/外部 XeMFG/);
});

for(const version of ['1.7.0','1.7.2','1.8.0','1.8.1']){
  test('WuWa '+version+' recognises an external XeMFG provider and preserves adjacent NR settings without a Kuro index',async t=>{
    const {root,gameDir,bin,proxy,scan,options,control}=wuwaGame(t);
    if(version==='1.7.0'){
      const file=payloadDir&&path.join(payloadDir,mfg.MFG_UNLOCKERS.asiPlugin.relPath);
      if(!file||!fs.existsSync(file))return t.skip('ASI payload unavailable');
      fs.copyFileSync(file,proxy);
    }else{
      if(!mfgArchives||!fs.existsSync(mfgArchive(version)))return t.skip('MFG archive unavailable');
      const {unpack,mapFiles}=require('../../src/core/component-archive');
      const expanded=path.join(root,'expanded');
      await unpack(mfgArchive(version),expanded);
      const files=await mapFiles(expanded,'mfg-universal');
      fs.copyFileSync(files['MFGUnlocker.dll'],proxy);
    }
    control(version.startsWith('1.8.')?path.join(bin,'MFG-Unlocker'):bin);
    const serial=value=>JSON.parse(JSON.stringify(value));
    for(const name of ['AMD Radeon RX 7800 XT','NVIDIA GeForce RTX 4070 Laptop GPU','NVIDIA GeForce RTX 3070']){
      const gpu={name,nvidiaPresent:name.startsWith('NVIDIA'),driver:options.driverVersion};
      Object.assign(options,{detectedHardware:{gpu},gpuName:name,nvidiaPresent:gpu.nvidiaPresent});
      const data={gameDir,scan,options};
      const read={...options,scanResult:scan};
      const actualMfg=inspect('mfgStatus',data);
      if(!gpu.nvidiaPresent)assert.match(actualMfg.statusBadge,/外部 XeMFG 已配置/);
      assert.deepEqual(actualMfg,serial(await mfg.inspectGameMfgStatus(gameDir,read)));
      assert.deepEqual(inspect('neuralStatus',data),serial(await neural.inspectGameNeuralStatus(gameDir,read)));
      const combined=await compareCombined(gameDir,scan,options);
      assert.equal(combined.nativeRuntimeStack.indexMissing,true);
      assert.equal(combined.standaloneProfile.target.dlss5ResolutionScale,65);
      assert.equal(combined.standaloneProfile.target.dlss5CharacterMask,true);
      assert.equal(Object.hasOwn(combined.standaloneProfile.target,'customHotkey'),false);
    }
  });
}

function mfgArchive(version) {
  return mfgArchives&&path.join(mfgArchives,'MFGUnlocker-v'+version+'.zip');
}
async function importMfg(root,userDataDir,version) {
  const {unpack,mapFiles}=require('../../src/core/component-archive');
  const {ComponentLibrary}=require('../../src/core/component-library');
  const archive=mfgArchive(version),expanded=path.join(root,'expanded-'+version);
  await unpack(archive,expanded);
  return new ComponentLibrary(userDataDir).importPackage({component:'mfg-universal',version,
    files:await mapFiles(expanded,'mfg-universal'),archiveSha256:require('node:crypto').createHash('sha256').update(fs.readFileSync(archive)).digest('hex')});
}

for(const [from,to] of [['1.7.2','1.8.0'],['1.7.3','1.8.1']]){
  test('XeMFG preserves UTF-16 player edits and menu Off across '+from+' → '+to+' → '+from,async t=>{
    if(!payloadDir||!mfgArchives||![from,to].every(v=>fs.existsSync(mfgArchive(v))))return t.skip('MFG packages unavailable');
    const {root,bin,userDataDir,options,compare}=optionalGame(t,'xemfg');
    const older=await importMfg(root,userDataDir,from),modern=await importMfg(root,userDataDir,to);
    const control='RTXMFG-Universal.json',ui='RTX40MFG-UI.ini';
    const local=name=>path.join(bin,name),nested=name=>path.join(bin,'MFG-Unlocker',name);
    const first='\ufeff[Menu]\r\nTitle=中文\r\n',edited=first+'Scale=150%\r\n';
    fs.writeFileSync(local(control),JSON.stringify({followGame:true,mode:'follow',multiplier:1,custom:4}));
    fs.writeFileSync(local(ui),first,'utf16le');
    options.target.hasXeMfgDx12Upscaler=true;
    options.graphics={mfgPackageId:older.id};
    await compare();
    options.graphics={mfgPackageId:modern.id};
    await compare();
    assert.equal(fs.existsSync(local(control)),false);
    assert.equal(fs.readFileSync(nested(ui),'utf16le'),first);
    fs.writeFileSync(nested(ui),edited,'utf16le');
    fs.writeFileSync(nested(control),JSON.stringify({...JSON.parse(fs.readFileSync(nested(control),'utf8')),xemfgFrames:1,custom:9}));
    options.graphics={mfgPackageId:older.id};
    await compare();
    const data=JSON.parse(fs.readFileSync(local(control),'utf8'));
    assert.equal(data.xemfgStandalone,0);
    assert.notEqual(data.xemfgFrames,1);
    assert.equal(data.custom,9);
    assert.equal(fs.readFileSync(local(ui),'utf16le'),edited);
    assert.equal(fs.existsSync(nested(ui)),false);
    assert.equal(fs.existsSync(nested(control)),false);
  });
}

test('scene-feed preview verifies the complete engine package, vendor companion set and migrated controls',async t=>{
  const root=scratch(t),userDataDir=path.join(root,'profile');
  if(!payloadDir||!mfgArchives||!fs.existsSync(mfgArchive('1.8.0')))return t.skip('MFG 1.8 package unavailable');
  const pkg=await importMfg(root,userDataDir,'1.8.0');
  for(const nvidia of [true,false]){
    const {bin,options,compare}=optionalGame(t,'mfg-scene-feed');
    Object.assign(options,{userDataDir,nvidiaPresent:nvidia,gpuName:nvidia?'RTX 4070':'AMD Radeon RX 7900 XT',
      target:{hasNativeDlss:false,hasNativeDlssFg:false,hasGameStreamlineFg:false},graphics:{mfgPackageId:pkg.id}});
    fs.writeFileSync(path.join(bin,'RTXMFG-Universal.json'),'{ "followGame": true, "mode":"follow", "multiplier":1, "custom":42 }\n');
    fs.writeFileSync(path.join(bin,'RTX40MFG-UI.ini'),'\ufeff[Menu]\r\nTitle=中文\r\n','utf16le');
    await compare();
    options.graphics.multiplier=4;
    await compare();
    assert.equal(fs.existsSync(path.join(bin,'RTXMFG-XeSS')), !nvidia);
    assert.equal(fs.existsSync(path.join(bin,'RTXMFG-Streamline')), nvidia);
  }
});

test('runtime evidence honors the 256 KiB log tail, bridge files, modern status precedence and stale telemetry',t=>{
  const gameDir=scratch(t),exeDir=path.join(gameDir,'Win32');
  fs.mkdirSync(path.join(exeDir,'host64'),{recursive:true});
  fs.mkdirSync(path.join(exeDir,'MFG-Unlocker'));
  const data={gameDir,exeDir};
  const compare=()=>{
    assert.deepEqual(inspect('neuralLogs',data),neural.parseNeuralRuntimeLogs(gameDir,exeDir));
    assert.deepEqual(inspect('mfgLogs',data),mfg.verifyMfgRuntimeStatus(gameDir,exeDir));
    assert.equal(inspect('mfgLogs',data).verifiedActive,false);
  };
  compare();
  fs.writeFileSync(path.join(exeDir,'ReShade.log'),'patch failed 0xbad00001\n'+'x'.repeat(262144)+
    '\nDLSSNR initialized\nNR-VERDICT state=ENGAGED evals=11\nC:\\游戏\\nvngx_dlssnr.dll\n'+
    'MFGUnlock verified mapped DLSS-G provider temporal fix applied Blackwell framework-kernel active\n'+
    'requested multiplier=3x effective multiplier: 2\nobserved multiplier=4x presented frames: 55\n');
  compare();
  fs.writeFileSync(path.join(gameDir,'ReShade.log'),'unknown provider failing closed\nFailed to load nvngx_dlssnr.dll\n');
  fs.writeFileSync(path.join(exeDir,'host64','dlss5-feed-host.log'),'Feature 18 create failed with 0xbad00001 D:\\Other\\nvngx_dlssnr.dll');
  const name='RTXMFG-Universal.status.json';
  fs.writeFileSync(path.join(exeDir,name),JSON.stringify({requestedMultiplier:6,effectiveMultiplier:'3',presentedFrames:23,error:'stale'}));
  const modern=path.join(exeDir,'MFG-Unlocker',name);
  fs.writeFileSync(modern,'{broken');
  compare();
  fs.writeFileSync(modern,JSON.stringify({requestedMultiplier:5,effectiveMultiplier:4,presentedFrames:124,dlssgStatus:'Ready'}));
  compare();
  fs.writeFileSync(modern,'{"patched":1,"requestedMultiplier":"0x04","effectiveMultiplier":"0b10","presentedFrames":"0x7f","dlssgStatus":2.0}');
  compare();
});

test('Feeder and ReShade configuration preserve existing entries, root keys, encoding, spacing and line endings',t=>{
  const root=scratch(t);
  const compare=(op,...args)=>{
    const actual=JSON.parse(engine.feederConfig(op,JSON.stringify(args)));
    const expected=ini[op](...args);
    assert.deepEqual(actual,op==='editIniField'?{text:expected,created:args[4]}:expected,op+' '+JSON.stringify(args));
  };
  for (const input of [
    '', '\n', '\ufeff[GENERAL]\nPRESETPATH = .\\My Settings.ini\n# comment\n',
    'enabled = 1\n  MODE = 3 \n;hdr = -1\n\n[DirectX]\nVRAM = 1536\n[DirectXExt]\nExtraEnumeratedResolutions=640x480, 1024x768, 2880x1600\n',
    '[RenoDX.DLSS5]\r\nNRStyle=2\r\nNRIntensity=0.5\r\n[ADDON]\r\nDisabledAddons=renodx-dlss5, .\\dlss5-feed.addon32,user.addon64\r\n',
    '[ADDON]\nLoadFromDllMain=.\\user.addon64,./dlss5-feed.addon32\n  DisabledAddons = dlss5-feed\n[general]\nDisabledAddons=dlss5-feed',
    'Techniques=Lumenite_Kernel@a.fx,Extra@extra.fx\nTechniqueSorting=Launchpad,Other\nPreprocessorDefinitions=Custom=3,DLSS5_MV_PROVIDER=0\n[DLSS5_Feed.fx]\nPreprocessorDefinitions=DLSS5_MV_PROVIDER=1',
    '[GENERAL]\nEffectSearchPaths=.\\reshade-shaders\\Shaders\\**\\**, .\\Custom\\**\\**\nTextureSearchPaths=My/Textures/**\n',
  ]) {
    for (const [section,key] of [['GENERAL','PresetPath'],['','Techniques'],['ADDON','DisabledAddons'],['Test','X']]) {
      compare('getIni',input,section,key);
      compare('setIni',input,section,key,'VALUE');
      compare('editIniField',input,section,key,'VALUE',[]);
      compare('editIniField',input,section,key,null,[section]);
    }
    for (const enabled of [true,false]) compare('setEarlyAddon',input,'dlss5-feed.addon32',enabled);
    compare('enableAddons',input,['dlss5-feed.addon32','renodx-dlss5.addon64']);
    for (const provider of [2,3]) {
      compare('configureGameReShade',input,provider);
      for (const xenia of [true,false]) {
        compare('configurePreset',input,provider,{xenia});
        compare('configureConsumer',input,{xenia,host:provider===2});
      }
    }
    compare('configureHostReShade',input);
    compare('configureFeed',input);
    compare('presetPath',root,input);
    for(const bitness of [32,64]) for(const preserveExisting of [true,false]){
      compare('configureDgVoodoo',input,{bitness,preserveExisting});
    }
  }
  const file=path.join(root,'配置.ini');
  compare('readText',file);
  for(const encoding of ['utf16le','utf8']) {
    fs.writeFileSync(file,'\ufeff[User]\nName=中文\n',encoding);
    compare('readText',file);
  }
});

test('DLSS-G binary checks, proxy conflicts, competing wrappers and target restrictions match the reference',t=>{
  const gameDir=scratch(t),exeDir=path.join(gameDir,'Bin');
  const compare=filePath=>{
    const actual=inspect('dlssg',{filePath});
    assert.deepEqual(actual,mfg.inspectDlssgBinary(filePath));
    return actual;
  };
  compare(path.join(exeDir,'missing.dll'));
  for (const bitness of [32,64]) for(const text of ['dlssg_to_fsr3','amd_fidelityfx','nvngx_dlssg.pdb',
    'DLSSGInstanceManager','unknown']) {
    compare(writePe(path.join(exeDir,'a.dll'),{bitness,text,version:'310.9.16.0'}));
  }
  if(payloadDir) compare(path.join(payloadDir,'streamline','nvngx_dlssg.dll'));
  const primary=compare(writePe(path.join(exeDir,'nvngx_dlssg.dll'),{text:'dlssg_to_fsr3'}));
  const other=writePe(path.join(gameDir,'plugins','nvngx_dlssg.dll'),{text:'amd_fidelityfx'});
  for(const name of ['version.dll','winmm.dll','renodx-mfgunlock.addon64','dlssg_to_fsr3.ini']){
    writePe(path.join(exeDir,name),{text:'RTXMFG-Universal'});
  }
  for(const apiLabel of ['DirectX 12','DirectX 11','Vulkan','']) for(const bitness of [32,64]){
    const scan={chosen:{apiLabel,bitness,name:'Game.exe'},dlssFiles:[{name:'nvngx_dlssg.dll',bitness:64,path:other}]};
    assert.deepEqual(inspect('conflicts',{gameDir,exeDir,scan,primary}),mfg.detectMfgInjectorConflicts(gameDir,exeDir,scan,primary));
  }
});
