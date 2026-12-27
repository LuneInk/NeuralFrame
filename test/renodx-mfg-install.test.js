'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path'), fs = require('node:fs'), os = require('node:os'), crypto = require('node:crypto');
const {writePe,writeNr,writeProvider} = require('./fixtures/pe');
const {route,legacyPack} = require('../src/shared/renodx-mfg');
function provider(file,version) {
  const name=path.basename(file);
  const exports=name==='nvngx_dlssg.dll'
    ? ['CreateFeature','EvaluateFeature','ReleaseFeature'].map(name=>'NVSDK_NGX_D3D12_'+name)
    : [name==='sl.interposer.dll'?'slInit':'slGetPluginFunction'];
  writeProvider(file,exports,64,version);
  if (name==='sl.dlss_g.dll') fs.appendFileSync(file,'slDLSSGGetState slDLSSGSetOptions');
}
const root = fs.mkdtempSync(path.join(os.tmpdir(),'nf-renodx-install-'));
test.after(()=>fs.rmSync(root,{recursive:true,force:true,maxRetries:3}));
const real = process.env.NEURALFRAME_RENODX_INTEGRATION === '1';
const payloadDir = real ? require('./fixtures/payload').root : path.join(root,'payload');
const {packs} = require('../src/core/runtime-catalog.json');
const pack = name => packs.find(p=>p.id===name);
const source = (id, name) => path.join(payloadDir,pack(id).files.find(f => path.basename(f.path)===name).path);
// The CI process uses non-executable PEs and a private in-memory catalog.
// The same suite can use the unmodified release hashes in a prepared cache.
if (!real) {
  for (const id of [route,legacyPack,'sm86-native-fg','sm86-native-sr','sm86-native-streamline','xemfg-intel']) {
    for (const file of pack(id).files) {
      const dest = path.join(payloadDir,file.path);
      if (dest.endsWith('.dll') && ['sm86-native-fg','sm86-native-streamline'].includes(id)) {
        provider(dest,pack(id).version);
        fs.appendFileSync(dest,file.path);
      } else if (id===route || id===legacyPack) {
        // The 2.1.1 and 2.0.0 entry DLLs differ in size. Keep that distinction
        // even if Windows reuses file IDs and timestamps during a fast swap.
        writePe(dest,{text:id+' '+file.path,size:(id===route?68:64)*1024});
      } else if (dest.endsWith('.dll')) writePe(dest,{text:id+' '+file.path});
      else {
        fs.mkdirSync(path.dirname(dest),{recursive:true});
        fs.writeFileSync(dest,'license');
      }
      file.size = fs.statSync(dest).size;
      file.sha256 = crypto.createHash('sha256').update(fs.readFileSync(dest)).digest('hex');
    }
    if (pack(id).direct && !pack(id).archive) pack(id).size = pack(id).files.reduce((sum,file)=>sum+file.size,0);
  }
}
const backend = require('../src/core/backend-manager');
const optional = require('../src/core/optional-graphics');
const {scanGame} = require('../src/core/scan');
const {simulate} = require('../src/core/preview-fs');
const {ComponentLibrary} = require('../src/core/component-library');
const {getIni} = require('../src/core/feeder-config');

async function setup(marker = 'D3D12CreateDevice') {
  const gameDir = fs.mkdtempSync(path.join(root,'game-'));
  const bin = path.join(gameDir,'bin');
  const file = name=>path.join(bin,name);
  const exePath = writePe(file('Game.exe'),{text:marker});
  const target = (await scanGame(gameDir,exePath)).chosen;
  const userDataDir = fs.mkdtempSync(path.join(root,'profile-'));
  const opts = {gameDir,exePath,route,target,api:target.api,apiLabel:target.apiLabel,bitness:64,
    gpuName:'NVIDIA GeForce RTX 4080',nvidiaPresent:true,userDataDir,payloadDir};
  return {gameDir,exePath,file,userDataDir,opts,
    install:(graphics={},extra={})=>backend.install({...opts,graphics,...extra}),
    inspect:()=>optional.inspect(gameDir,backend.readManifest(gameDir),userDataDir),
    restore:()=>backend.restore(gameDir),
    read:(name,encoding='utf8')=>fs.readFileSync(file(name),encoding)};
}

test('standalone route previews and deploys just one entry, reads both profiles, transitions engines and restores',async () => {
  const game=await setup(), {file,install,inspect,gameDir,read}=game;
  const settings={entry:'dinput8.dll',renoEngine:'xmx',multiplier:6,fpsCap:138,addFrameGeneration:true,
    sceneDlss:true,dlssMode:'ultra_performance',runtimeSource:2,srPreset:12,rrPreset:5,fgPreset:3,
    hdrMode:2,perfOverlay:true,language:'zh-CN'};
  const before=fs.readdirSync(path.dirname(game.exePath));
  const result=await simulate(()=>install(settings));
  assert.ok(result.state.touched.size>10);
  assert.deepEqual(fs.readdirSync(path.dirname(game.exePath)),before);
  assert.equal(backend.readManifest(gameDir),null);
  await install(settings);
  const notices=read('MFGUnlock-NOTICES.txt');
  assert.match(notices,/ImDreamt/);
  assert.match(notices,/Patrick Mours/);
  const primary=read('MFGAdaUnlock.ini'),core=read('MFGUnlock-Core.ini');
  assert.equal(getIni(primary,'Backend','Selected'),'DLSSG');
  assert.equal(getIni(primary,'DLSSG','XmxGenerator'),'1');
  assert.equal(getIni(core,'RenoDX.MFGUnlock','DlssFrameGenerationPreset'),'0');
  const state=inspect();
  assert.equal(state.filesPresent,true);
  for(const key of Object.keys(settings).filter(k=>k!=='fgPreset')) assert.equal(state[key],settings[key],key);
  for(const f of ['dinput8.dll','libxell.dll','libxess_fg.dll','MFGUnlock-Streamline/sl.interposer.dll',
    'MFGUnlock-Streamline/nvngx_dlss.dll','MFGUnlock-Streamline/sl.dlss.dll']) assert.ok(fs.existsSync(file(f)),f);
  const scan=await scanGame(gameDir);
  assert.equal(scan.reshade.installed,false);
  assert.equal(scan.chosen.hasNativeDlss,false);
  assert.equal(scan.chosen.hasNativeDlssFg,false);
  assert.equal(scan.chosen.hasGameStreamline,false);
  assert.equal(scan.chosen.nativeXessFg,false);
  assert.equal(scan.chosen.apiLabel,'DirectX 12');
  fs.writeFileSync(file('MFGUnlock-Core.ini'),core.replace('ForceMultiplier=6','ForceMultiplier=5.000000'));
  assert.equal(inspect().multiplier,5);
  await install({entry:'dxgi.dll',renoEngine:'cuda',xeMultiplier:3});
  assert.equal(inspect().xeMultiplier,3);
  assert.equal(inspect().sceneDlss,false);
  assert.equal(getIni(read('MFGAdaUnlock.ini'),'Backend','Selected'),'XeMFG');
  assert.ok(!fs.existsSync(file('dinput8.dll')) && !fs.existsSync(file('MFGUnlock-Streamline/sl.dlss.dll')));
  await install({renoEngine:'dlssg',dynamic:true,targetFps:165,dynamicMax:5,addFrameGeneration:false});
  const dynamic=inspect();
  assert.equal(dynamic.targetFps,165);
  assert.equal(dynamic.dynamicMax,5);
  assert.equal(dynamic.multiplier,0);
  assert.equal(dynamic.fpsCap,0);
  assert.equal(dynamic.dynamic,true);
  for(const name of ['libxell.dll','libxess_fg.dll','MFGUnlock-Streamline/sl.interposer.dll']) assert.ok(!fs.existsSync(file(name)));
  assert.equal((await scanGame(gameDir)).reshade.installed,false);
  fs.renameSync(file('dxgi.dll'),file('dxgi.dll.12345678'));
  assert.equal(inspect().filesPresent,false);
  await assert.rejects(install({}),/改名/);
  await game.restore();
  assert.ok(!fs.existsSync(file('MFGUnlock-NOTICES.txt')));
  assert.ok(!fs.existsSync(file('dxgi.dll.12345678')));
  assert.ok(!fs.existsSync(file('dxgi.dll')));
});

test('a pinned library DLL works without the default entry cache, with integrity rechecked at preview',async () => {
  const {file,gameDir,userDataDir,install,inspect,restore}=await setup();
  const lib=new ComponentLibrary(userDataDir);
  const name='mfgunlock-standalone.dll';
  const pkg=await lib.importPackage({component:route,version:'2.1.1',files:{[name]:source(legacyPack,name)},source:'fixture'});
  assert.equal(pkg.version,'2.0.0');
  await install({renoPackageId:pkg.id},{payloadDir:undefined});
  assert.equal(inspect().providerVersion,'2.0.0');
  assert.ok(fs.existsSync(file('dxgi.dll')));
  assert.equal(inspect().renoPackageId,pkg.id);
  await restore();
  assert.equal(backend.readManifest(gameDir),null);
  fs.appendFileSync(path.join(lib.directory(pkg),name),'modified');
  await assert.rejects(install({renoPackageId:pkg.id}),/变化|校验失败/);
  assert.equal(fs.existsSync(file('dxgi.dll')),false);
});

test('private companions follow native inputs and identical external SDK files stay unowned',async () => {
  const {file,install,restore,inspect,gameDir}=await setup();
  const copy=(packId,name,rel=name)=>{
    fs.mkdirSync(path.dirname(file(rel)),{recursive:true});
    fs.copyFileSync(source(packId,name),file(rel));
  };
  copy('sm86-native-streamline','sl.interposer.dll');
  await install({addFrameGeneration:true});
  assert.equal(inspect().input,'streamline');
  assert.ok(!fs.existsSync(file('MFGUnlock-Streamline')));
  await restore();
  assert.ok(fs.existsSync(file('sl.interposer.dll')));
  fs.unlinkSync(file('sl.interposer.dll'));
  const sl='MFGUnlock-Streamline/sl.common.dll';
  copy('sm86-native-streamline','sl.common.dll',sl);
  copy('xemfg-intel','libxell.dll');
  await install({renoEngine:'xmx',addFrameGeneration:true});
  const manifest=backend.readManifest(gameDir);
  for (const name of ['libxell.dll',sl]) {
    const rel=path.relative(gameDir,file(name));
    assert.ok(manifest.graphicsRoute.reusedFiles[rel]);
    assert.ok(!manifest.added.includes(rel));
  }
  await restore();
  assert.ok(fs.existsSync(file('libxell.dll')) && fs.existsSync(file(sl)));
  assert.ok(!fs.existsSync(file('libxess_fg.dll')));
  if (real) {
    copy('sm86-native-sr','nvngx_dlss.dll');
    await install({addFrameGeneration:true});
    assert.equal(inspect().input,'dlss');
    assert.ok(fs.existsSync(file('MFGUnlock-Streamline/sl.dlss_g.dll')));
    assert.ok(!fs.existsSync(file('MFGUnlock-Streamline/nvngx_dlss.dll')));
    await restore();
    copy('sm86-native-fg','nvngx_dlssg.dll');
    await install({addFrameGeneration:true});
    assert.equal(inspect().input,'native');
    assert.equal(inspect().addFrameGeneration,false);
    assert.ok(!fs.existsSync(file('MFGUnlock-Streamline/sl.dlss_g.dll')));
    await restore();
    assert.ok(fs.existsSync(file('nvngx_dlssg.dll')) && fs.existsSync(file('nvngx_dlss.dll')));
  }
});

test('the two INIs restore exact bytes unless the player made later edits, including UTF-16 and new sections',async () => {
  const {file,install,restore,read,inspect}=await setup();
  const main='MFGAdaUnlock.ini', core='MFGUnlock-Core.ini';
  const initial=Buffer.from('\ufeff[Panel]\r\nLanguage=ja\r\n[Own]\r\nTest=1\r\n[Backend]\r\nSelected=XeMFG ; source\r\n[DLSSG]\r\nXmxGenerator=1 # engine\r\n','utf16le');
  const previous='[RenoDX.MFGUnlock]\nEnabled=0 ; state\nForceMultiplier=3.000000 ; original\nOther=7\n';
  fs.writeFileSync(file(main),initial);
  fs.writeFileSync(file(core),previous);
  await install({language:'uk',multiplier:4,renoEngine:'dlssg'});
  assert.match(read(main,'utf16le'),/Selected=DLSSG ; source/);
  assert.match(read(main,'utf16le'),/XmxGenerator=0 # engine/);
  assert.match(read(core),/Enabled=1 ; state/);
  assert.equal(inspect().language,'uk');
  assert.match(read(core),/ForceMultiplier=4 ; original/);
  await restore();
  assert.deepEqual(fs.readFileSync(file(main)),initial);
  assert.equal(read(core),previous);
  await install({language:'zh-CN',multiplier:2,renoEngine:'dlssg'});
  fs.appendFileSync(file(main), Buffer.from('[MyPlugin]\r\nKeep=yes\r\n','utf16le'));
  fs.writeFileSync(file(core),read(core).replace('Other=7','Other=9').replace('ForceMultiplier=2','ForceMultiplier=5'));
  await restore();
  assert.match(read(main,'utf16le'),/Language=ja/);
  assert.match(read(main,'utf16le'),/Keep=yes/);
  assert.match(read(core),/Other=9/);
  assert.match(read(core),/ForceMultiplier=5/);
});

test('DX11, Vulkan, DLL reservations, mismatched inputs and anti-cheat are checked against the filesystem',async () => {
  const dx11=await setup('D3D11CreateDevice');
  await assert.rejects(dx11.install({entry:'d3d12.dll'}),/入口/);
  await dx11.install({entry:'d3d11.dll',addFrameGeneration:true});
  assert.equal(dx11.inspect().entry,'d3d11.dll');
  await dx11.restore();
  const vk=await setup('vkCreateInstance');
  await assert.rejects(vk.install({entry:'dxgi.dll'}),/入口/);
  await vk.install({addFrameGeneration:true});
  assert.equal(vk.inspect().entry,'winmm.dll');
  await vk.restore();
  for (const name of ['HoYoKProtect.sys','ReShade.ini','ReShade64.asi','renodx-mfgunlock.addon64','RTXMFG-Universal.json',
    'MFGUnlocker.dll','OptiScaler.ini','version.dll','libxess_fg.dll','MFGUnlock-Streamline/sl.common.dll']) {
    const {file,install,gameDir}=await setup();
    fs.mkdirSync(path.dirname(file(name)),{recursive:true});
    fs.writeFileSync(file(name),'user');
    if (name === 'HoYoKProtect.sys') await assert.rejects(install(),{code:'errAntiCheatConsent'});
    await assert.rejects(install({renoEngine:'xmx',addFrameGeneration:true},{antiCheatAcknowledged:true}),/反作弊|冲突|OptiScaler|保护/,name);
    assert.equal(fs.readFileSync(file(name),'utf8'),'user');
    assert.equal(backend.readManifest(gameDir),null);
    assert.ok(!fs.existsSync(file('dxgi.dll')));
  }
});

test('restore limits generated-file cleanup to known standalone markers absent before this install',async()=>{
  const before=await setup();
  fs.writeFileSync(before.file('MFGAdaUnlock.session'),'270 3 1 12345');
  await assert.rejects(before.install(),/MFGAdaUnlock\.session/);
  assert.equal(before.read('MFGAdaUnlock.session'),'270 3 1 12345');
  // NTFS can retain birthtime on a quick delete/recreate. Such ambiguous
  // entries must survive, so check the clean first run in a fresh directory.
  const {file,install,restore}=await setup();
  await install();
  fs.writeFileSync(file('MFGAdaUnlock.session'),'270 3 1 12345');
  fs.writeFileSync(file('MFGAdaUnlock.starting'),'987');
  fs.writeFileSync(file('MFGAdaUnlock.safe-mode'),'0');
  fs.writeFileSync(file('MFGAdaUnlock.session.old'),'keep');
  fs.writeFileSync(file('ReShade.ini'),'[USER]\r\nKeep=1\r\n');
  await simulate(restore);
  assert.ok(fs.existsSync(file('MFGAdaUnlock.starting')));
  await restore();
  for (const name of ['session','starting','safe-mode']) assert.ok(!fs.existsSync(file('MFGAdaUnlock.'+name)),name);
  assert.ok(fs.existsSync(file('MFGAdaUnlock.session.old')));
  assert.equal(fs.readFileSync(file('ReShade.ini'),'utf8'),'[USER]\r\nKeep=1\r\n');
  const older=await setup();
  await older.install();
  const stamp=older.file('MFGAdaUnlock.starting');
  fs.writeFileSync(stamp,'987');
  fs.utimesSync(stamp,1,1);
  await older.restore();
  assert.equal(older.read('MFGAdaUnlock.starting'),'987');
  const other=await setup();
  await other.install();
  for (const [name,data] of [['session','1 1 0 18446744073709551616'],['starting','0'],['safe-mode','invalid']])
    fs.writeFileSync(other.file('MFGAdaUnlock.'+name),data);
  await other.restore();
  for (const name of ['session','starting','safe-mode']) assert.ok(fs.existsSync(other.file('MFGAdaUnlock.'+name)));
});

test('combined status distinguishes configured NR from a missing model, an altered entry and a disabled renderer',async()=>{
  const {file,gameDir,install,opts,restore}=await setup();
  const {inspectCombinedStatus}=require('../src/core/combined-manager');
  const {inspectNeuralModelBinary}=require('../src/core/neural-models');
  const name='nvngx_dlssnr.dll';
  const source=writeNr(path.join(opts.userDataDir,name));
  const model=inspectNeuralModelBinary(source);
  const inspect=()=>inspectCombinedStatus(gameDir,{...opts,
    detectedHardware:{gpu:{name:opts.gpuName,nvidiaPresent:true,vramTotalMB:16384}}});
  await install({neural:true,neuralScale:50},{model});
  let status=await inspect();
  assert.equal(status.neural.mode,'latest_compatible');
  assert.equal(status.neural.installed,true);
  assert.equal(status.neural.overallStatus,'experimental');
  assert.equal(status.neural.currentModel.sha256,model.sha256);
  assert.deepEqual(status.neural.dependencies.consumerAddons,['dxgi.dll']);
  assert.deepEqual(status.neural.dependencies.missing,[]);
  assert.equal(status.graphicsRoute.neuralScale,50);
  fs.renameSync(file(name),file(name+'.bak'));
  status=await inspect();
  assert.equal(status.neural.mode,'latest_compatible');
  assert.equal(status.neural.installed,false);
  assert.deepEqual(status.neural.dependencies.missing,[name]);
  assert.equal(status.neural.currentModel,null);
  fs.renameSync(file(name+'.bak'),file(name));
  fs.renameSync(file('dxgi.dll'),file('dxgi.dll.12345678'));
  status=await inspect();
  assert.equal(status.neural.installed,false);
  assert.deepEqual(status.neural.dependencies.missing,['dxgi.dll']);
  assert.equal(status.graphicsRoute.filesPresent,false);
  fs.renameSync(file('dxgi.dll.12345678'),file('dxgi.dll'));
  await install({neural:false});
  status=await inspect();
  assert.equal(status.neural.mode,'off');
  assert.equal(status.neural.installed,false);
  assert.deepEqual(status.neural.dependencies.missing,[]);
  assert.equal(fs.existsSync(file(name)),false);
  await restore();
});

test('the editor remembers only public settings for this game, executable and API after restore',async()=>{
  const {gameDir,file,exePath,opts,install,restore}=await setup();
  const {existingPreferences}=require('../src/core/renodx-mfg');
  const prefs=()=>existingPreferences(gameDir,exePath,opts.target);
  assert.equal(prefs(),undefined);
  await install({entry:'d3d12.dll',multiplier:5,language:'ja',hdrMode:2});
  const ini=file('MFGAdaUnlock.ini');
  fs.appendFileSync(ini,'\r\n[User]\r\nPrivate=example\r\n');
  const core=file('MFGUnlock-Core.ini');
  fs.writeFileSync(core,fs.readFileSync(core,'utf8').replace('ForceMultiplier=5','ForceMultiplier=3.000000'));
  await restore();
  const saved=prefs();
  assert.equal(saved.entry,'d3d12.dll');
  assert.equal(saved.multiplier,3);
  assert.equal(saved.language,'ja');
  assert.equal(saved.hdrMode,2);
  assert.equal(existingPreferences(gameDir,exePath,{...opts.target,apiLabel:'DirectX 11'})?.entry,'auto');
  for (const [exe,api] of [[exePath,'vulkan'],[file('Other.exe'),'dxgi']])
    assert.equal(existingPreferences(gameDir,exe,{api})?.entry,undefined);
  const parent=path.join(gameDir,'_DLSS5_Backup','.profiles');
  const profile=path.join(parent,fs.readdirSync(parent).find(name=>name.endsWith('-'+route+'.json')));
  const raw=fs.readFileSync(profile,'utf8');
  assert.doesNotMatch(raw,/Private|example|RuntimePath/);
  assert.match(fs.readFileSync(ini,'utf8'),/Private=example/);
  fs.writeFileSync(ini,'[Panel]\r\nLanguage=fr\r\n');
  assert.equal(prefs().language,'fr');
  fs.writeFileSync(profile,JSON.stringify({version:1,preferences:{entry:'../untrusted.dll'},files:{'extra.ini':'bad'}}));
  assert.match(fs.readFileSync(core,'utf8'),/ForceMultiplier=3\.000000/);
  assert.deepEqual(prefs(),{language:'fr',multiplier:3});
  await install({multiplier:2});
  assert.equal(fs.existsSync(file('extra.ini')),false);
  await restore();
});

test('desktop IPC requests only the planned companions, binds the preview, switches engine and restores',async t=>{
  const {gameDir,exePath,file,userDataDir}=await setup();
  const {RuntimePayload}=require('../src/core/runtime-payload');
  const guards=require('../src/core/install-guards');
  t.mock.method(guards,'queryNvidiaSmi',async()=> 'NVIDIA GeForce RTX 4080, 621.14, 16384, 512, 15872, 100, 125');
  t.mock.method(guards,'assertGameClosed',async()=>{});
  await require('../src/core/combined-manager').detectHardwareEnvironment(true);
  const main=path.resolve(__dirname,'../main.js'),load=require('node:module').createRequire(main);
  const handlers=new Map(),vm=require('node:vm');
  const electron={app:{isPackaged:false,setAppUserModelId(){},whenReady:()=>({then(){}}),on(){},getPath:()=>userDataDir},
    ipcMain:{handle:(name,fn)=>handlers.set(name,fn)},dialog:{showMessageBox:async()=>({response:0})}};
  const cache=new RuntimePayload(userDataDir,{legacyRoots:[payloadDir],fetcher:()=>{throw Error('offline');}});
  const context=vm.createContext({require:name=>name==='electron'?electron:load(name),__dirname:path.dirname(main),
    process,AbortController,Buffer,console,cache});
  vm.runInContext(fs.readFileSync(main,'utf8'),context,{filename:main});
  vm.runInContext('runtimeCache=cache',context);
  const call=(id,...args)=>handlers.get(id)({sender:{send(){},isDestroyed:()=>false}},...args);
  t.after(()=>vm.runInContext('Promise.all([gameInspection?.close(),deploymentInspection?.close()])',context));
  // A worker loads its own production catalog. Synthetic assets are
  // registered only in this process, so use the same inspector in-process.
  const status=()=>real ? call('enhanced-status',gameDir)
    : require('../src/core/combined-manager').inspectCombinedStatus(gameDir,{exePath,userDataDir,payloadDir:cache.payloadDir});
  const apply=(graphics,token)=>call('enhanced-apply',gameDir,{route,exePath,apiOverride:'d3d12',graphics},token);
  const added={entry:'version.dll',renoEngine:'xmx',multiplier:5,addFrameGeneration:true};
  const initial=await apply(added);
  assert.equal(initial.code,'errRuntimeComponents',JSON.stringify(initial));
  assert.deepEqual(Array.from(initial.dependencies).sort(),[route,'sm86-native-streamline','sm86-native-fg','sm86-native-sr','xemfg-intel'].map(id=>'runtime:'+id).sort());
  const prepared=await call('component-prepare',initial.dependencies);
  assert.equal(prepared.ok,true,JSON.stringify(prepared));
  const review=await apply(added);
  assert.ok(review.preview,JSON.stringify(review));
  assert.equal(fs.existsSync(file('version.dll')),false);
  assert.equal((await apply({...added,multiplier:2},review.preview.token)).ok,false);
  assert.equal(fs.existsSync(file('version.dll')),false);
  const reviewed=await apply(added);
  const installed=await apply(added,reviewed.preview.token);
  assert.equal(installed.ok,true,JSON.stringify(installed));
  const first=await status();
  assert.equal(first.ok,true,JSON.stringify(first));
  assert.equal(first.graphicsRoute.multiplier,5);
  assert.equal(first.graphicsRoute.input,'scene');
  assert.equal(first.graphicsRoute.filesPresent,true);
  const changed={renoEngine:'dlssg',dynamic:true,targetFps:144,dynamicMax:4,addFrameGeneration:false};
  const next=await apply(changed);
  assert.ok(next.preview,JSON.stringify(next));
  const result=await apply(changed,next.preview.token);
  assert.equal(result.ok,true,JSON.stringify(result));
  const second=await status();
  assert.equal(second.mfg.currentConfig.mode,'dynamic');
  assert.equal(second.graphicsRoute.targetFps,144);
  assert.equal(fs.existsSync(file('libxess_fg.dll')),false);
  assert.equal(fs.existsSync(file('MFGUnlock-Streamline/sl.common.dll')),false);
  fs.renameSync(file('version.dll'),file('version.dll.12345678'));
  const restore=await call('restore',gameDir);
  assert.ok(restore.preview,JSON.stringify(restore));
  assert.ok(fs.existsSync(file('version.dll.12345678')));
  const restored=await call('restore',gameDir,restore.preview.token);
  assert.equal(restored.ok,true,JSON.stringify(restored));
  assert.equal(fs.existsSync(file('version.dll.12345678')),false);
  assert.equal(fs.existsSync(file('MFGAdaUnlock.ini')),false);
  assert.equal(require('../src/core/renodx-mfg').existingPreferences(gameDir,exePath,{api:'dxgi'}).targetFps,144);
});

const realAddon = real && process.env.NEURALFRAME_RENODX_ADDON;
if (realAddon) test('verified 2.0.0 ReShade add-on runs without caching 1.5.5 and restores the original INI',async()=>{
  const {gameDir,exePath,file,userDataDir,read,restore,opts}=await setup();
  const {addon,addonNotice}=require('../src/core/renodx-mfg-release');
  const deploy=require('../src/core/component-deploy'), classic=require('../src/core/mfg-manager');
  const core=require('../src/core/apply'), {digest}=require('../src/core/runtime-components');
  const library=new ComponentLibrary(userDataDir);
  const pkg=await library.importPackage({component:addon.component,version:addon.version,
    files:{[addon.fileName]:realAddon},source:'verified release'});
  const host=path.join(root,'reshade-only');
  for (const item of pack('reshade').files) {
    const dest=path.join(host,item.path);
    fs.mkdirSync(path.dirname(dest),{recursive:true});
    fs.copyFileSync(path.join(payloadDir,item.path),dest);
  }
  fs.copyFileSync(source('sm86-native-fg','nvngx_dlssg.dll'),file('nvngx_dlssg.dll'));
  const original='[OtherPlugin]\r\nMySetting=7\r\n[RenoDX.MFGUnlock]\r\nDynamicMFG=1\r\n';
  fs.writeFileSync(file('ReShade.ini'),original);
  const receipt=core.beginManifest(gameDir,exePath,'dxgi');
  receipt.route='native';
  await core.saveActiveManifest(gameDir,receipt);
  const update=mode=>deploy.managed(library,gameDir,{'mfg-renodx':pkg.id},()=>
    classic.applyMfgConfiguration(gameDir,{...opts,route:'native',payloadDir:host,mode,upgradeDlssg:false}));
  await simulate(()=>update('x3'));
  assert.ok(!fs.existsSync(file(addon.fileName)));
  assert.equal(read('ReShade.ini'),original);
  for (const mode of ['x3','x4']) {
    await update(mode);
    const state=classic.readCurrentMfgConfiguration(path.dirname(exePath));
    assert.equal(state.version,addon.version);
    assert.equal(state.mode,mode);
    assert.equal(digest(file(addon.fileName)),addon.sha256);
    assert.equal(digest(file('MFGAdaUnlock-RenoDx-LICENSE.txt')),addonNotice.sha256);
    assert.equal(getIni(read('ReShade.ini'),'RenoDX.MFGUnlock','DynamicMFG'),'0');
  }
  await update('off');
  assert.ok(!fs.existsSync(file(addon.fileName)));
  await restore();
  assert.equal(read('ReShade.ini'),original);
  assert.ok(!fs.existsSync(file('MFGAdaUnlock-RenoDx-LICENSE.txt')));
});

test('2.1.1 writes and reads SceneFeed fields, keeps the legacy build pinned and rolls back only its own edits',async()=>{
  const {file,gameDir,install,inspect,restore,read}=await setup();
  const ini='MFGAdaUnlock.ini',entry='dxgi.dll',notice='MFGUnlock-NOTICES.txt';
  const original='[SceneFeed]\r\nForce=0 ; keep\r\nUserKey=custom\r\n';
  fs.writeFileSync(file(ini),original);
  await install({renoPackageId:legacyPack,addFrameGeneration:true,sceneJitter:false});
  assert.equal(inspect().providerVersion,'2.0.0');
  assert.equal(getIni(read(ini),'SceneFeed','Jitter'),null);
  assert.equal(getIni(read(ini),'SceneFeed','FrameGeneration'),null);
  const saved=backend.readManifest(gameDir);
  saved.graphicsRoute.renoPackageId=''; // historical recommended install
  await require('../src/core/apply').saveActiveManifest(gameDir,saved);
  assert.equal(inspect().renoPackageId,legacyPack);
  await install({multiplier:4});
  assert.equal(inspect().providerVersion,'2.0.0');
  assert.match(read(notice),/2\.0\.0/);
  await install({renoPackageId:'',sceneFrameGeneration:false,sceneForce:true,sceneJitter:false});
  const state=inspect();
  assert.equal(state.providerVersion,'2.1.1');
  assert.equal(state.sceneFramesOff,true);
  assert.equal(state.sceneJitter,false);
  assert.equal(state.sceneForce,true);
  assert.equal(state.multiplier,4);
  assert.equal(getIni(read(ini),'SceneFeed','FrameGeneration'),'0');
  assert.match(read(ini),/Force=1 ; keep/);
  assert.match(read(notice),/2\.1\.1/);
  assert.ok(fs.readFileSync(file(entry)).equals(fs.readFileSync(source(route,'mfgunlock-standalone.dll'))));
  fs.writeFileSync(file(ini),read(ini).replace('Jitter=0','Jitter=1 ; player'));
  assert.equal(inspect().sceneJitter,true);
  const downgrade=await simulate(()=>install({renoPackageId:legacyPack}));
  assert.ok([...downgrade.state.notices].some(text=>text.includes('2.0.0 无法沿用')));
  assert.equal(inspect().providerVersion,'2.1.1');
  await install({renoPackageId:legacyPack});
  assert.equal(inspect().providerVersion,'2.0.0');
  assert.equal(getIni(read(ini),'SceneFeed','FrameGeneration'),null);
  assert.match(read(ini),/Force=0 ; keep/);
  assert.match(read(ini),/Jitter=1 ; player/);
  await restore();
  assert.match(read(ini),/UserKey=custom/);
  assert.match(read(ini),/Jitter=1 ; player/);
});

test('2.1.1 refuses a valid DLL from another release or ambiguous INI keys',async()=>{
  const {file,install,inspect,restore,read}=await setup();
  fs.writeFileSync(file('MFGAdaUnlock.ini'),'[SceneFeed]\r\nForce=1\r\nforce=0\r\n');
  await assert.rejects(install(),/重复/);
  fs.unlinkSync(file('MFGAdaUnlock.ini'));
  await install();
  const entry=file('dxgi.dll'), before=read('dxgi.dll',null);
  fs.copyFileSync(source(legacyPack,'mfgunlock-standalone.dll'),entry);
  assert.equal(inspect().entryPresent,false);
  await assert.rejects(install({renoPackageId:legacyPack}),/已变化|冲突/);
  fs.writeFileSync(entry,before);
  await restore();
});

async function milesFixture() {
  const base=fs.mkdtempSync(path.join(root,'miles-')),apps=path.join(base,'steamapps');
  const gameDir=path.join(apps,'common','Miles');
  const file=name=>path.join(gameDir,name);
  const exePath=writePe(file('MilesMorales.exe'),{text:'D3D12CreateDevice'});
  const acf=path.join(apps,'appmanifest_1817190.acf');
  fs.writeFileSync(acf,'"appid" "1817190"\r\n"installdir" "Miles"');
  const originals=['sl.dlss_g.dll','sl.interposer.dll','nvngx_dlssg.dll','bink2w64.dll'];
  for (const name of originals.slice(0,3)) provider(file(name),name.startsWith('sl.')?'2.1.0.0':'3.1.0.0');
  writePe(file('bink2w64.dll'),{text:'original game video library'});
  const read=name=>fs.readFileSync(file(name));
  const before=new Map(originals.map(name=>[name,read(name)]));
  const target=(await scanGame(gameDir,exePath)).chosen;
  const opts={gameDir,exePath,route,target,api:target.api,apiLabel:target.apiLabel,bitness:64,
    gpuName:'NVIDIA GeForce RTX 4080',nvidiaPresent:true,userDataDir:path.join(base,'profile'),payloadDir};
  return {gameDir,file,read,before,opts,acf,install:(graphics={})=>backend.install({...opts,graphics}),
    inspect:()=>optional.inspect(gameDir,backend.readManifest(gameDir)),restore:()=>backend.restore(gameDir)};
}

for (const id of ['',legacyPack]) test('Steam Miles pairs native FG and Streamline only on request and restores game originals '+(id||'current'),async()=>{
  const {gameDir,file,read,before,install,inspect,restore,opts}=await milesFixture();
  const settings={renoPackageId:id,milesRuntimePair:true};
  assert.equal(opts.target.milesPairAvailable,true);
  const preview=await simulate(()=>install(settings));
  assert.ok([...preview.state.notices].some(text=>text.includes('迈尔斯')));
  for (const [name,original] of before) assert.ok(read(name).equals(original));
  await install(settings);
  assert.equal(inspect().entry,'d3d12.dll');
  assert.equal(inspect().milesRuntimePair,true);
  assert.equal(getIni(read('MFGUnlock-Core.ini').toString(),'MFGUNLOCK','EarlyLoad'),'1');
  const record=backend.readManifest(gameDir).graphicsRoute;
  assert.deepEqual(record.nativeRuntimes,['fg','streamline']);
  for (const name of ['sl.dlss_g.dll','sl.interposer.dll','nvngx_dlssg.dll']) {
    assert.ok(record.nativeFiles[name].original);
    assert.ok(!read(name).equals(before.get(name)));
  }
  assert.ok(read('bink2w64.dll').equals(before.get('bink2w64.dll')));
  await install({...settings,entry:'version.dll'});
  assert.equal(inspect().entry,'version.dll');
  await install({milesRuntimePair:false});
  for (const [name,original] of before) assert.ok(read(name).equals(original));
  assert.ok(!fs.existsSync(file('sl.common.dll')));
  await install(settings);
  await restore();
  for (const [name,original] of before) assert.ok(read(name).equals(original));
  assert.ok(!fs.existsSync(file('version.dll')));
  assert.equal(backend.readManifest(gameDir),null);
});

test('Miles verifies Steam ownership independently, honors opt-outs and restores after an incomplete pair',async()=>{
  const {gameDir,file,read,before,install,inspect,restore,acf}=await milesFixture();
  const core='MFGUnlock-Core.ini', main='MFGAdaUnlock.ini';
  const manifest=fs.readFileSync(acf);
  fs.writeFileSync(acf,'"appid" "1817190"\r\n"installdir" "Elsewhere"');
  await assert.rejects(install({milesRuntimePair:true}),/迈尔斯/);
  await install();
  assert.equal(inspect().entry,'dxgi.dll');
  assert.equal(getIni(read(core).toString(),'MFGUNLOCK','EarlyLoad'),null);
  await restore();
  fs.writeFileSync(acf,manifest);
  fs.writeFileSync(file(main),'[DLSSG]\r\nAutoEarlyLoad=0\r\n');
  await install();
  assert.equal(getIni(read(core).toString(),'MFGUNLOCK','EarlyLoad'),null);
  await restore();
  fs.unlinkSync(file(main));
  fs.writeFileSync(file(core),'[MFGUNLOCK]\r\nEarlyLoad=0\r\n');
  await install({entry:'winmm.dll'});
  assert.equal(getIni(read(core).toString(),'MFGUNLOCK','EarlyLoad'),'0');
  assert.equal(inspect().entry,'winmm.dll');
  await restore();
  fs.unlinkSync(file('sl.interposer.dll'));
  await assert.rejects(install({milesRuntimePair:true}),/迈尔斯/);
  assert.equal(backend.readManifest(gameDir),null);
  assert.ok(!fs.existsSync(file('d3d12.dll')));
  assert.ok(read('bink2w64.dll').equals(before.get('bink2w64.dll')));
});

test('Miles reuses identical native files without ownership, ignores siblings and rejects mismatched providers',async()=>{
  const {gameDir,file,install,restore,inspect,read}=await milesFixture();
  const sibling='Another/sl.interposer.dll';
  writePe(file('Another/Launcher.exe'),{text:'D3D12CreateDevice'});
  provider(file(sibling),'2.1.0.0');
  provider(file('Another/sl.dlss_g.dll'),'2.1.0.0');
  const original=read(sibling), runtime='nvngx_dlssg.dll';
  fs.copyFileSync(source('sm86-native-fg',runtime),file(runtime));
  const fg=read(runtime);
  await install({milesRuntimePair:true});
  const record=backend.readManifest(gameDir).graphicsRoute;
  assert.ok(record.reusedFiles[runtime]);
  assert.equal(record.nativeFiles[runtime],undefined);
  assert.ok(read(sibling).equals(original));
  fs.appendFileSync(file(runtime),'player');
  assert.equal(inspect().filesPresent,false);
  await assert.rejects(install({milesRuntimePair:true}),/原生运行库已变化/);
  await restore();
  assert.ok(read(runtime).equals(Buffer.concat([fg,Buffer.from('player')])));
  assert.ok(read(sibling).equals(original));
  writeProvider(file('sl.dlss_g.dll'),['slGetPluginFunction'],64,'2.1.0.0');
  await assert.rejects(install({milesRuntimePair:true}),/迈尔斯/);
});

test('Miles rolls back a partially copied pair, rejects a changed managed file and preserves original video bytes',async()=>{
  const {gameDir,file,before,read,install,restore}=await milesFixture();
  const apply=require('../src/core/apply'), copyTracked=apply.copyTracked;
  let interrupted=false;
  try {
    apply.copyTracked=async(...args)=>{
      const result=await copyTracked(...args);
      if (path.basename(args[3])==='sl.interposer.dll') {
        interrupted=true;
        throw Error('simulated interposer copy failure');
      }
      return result;
    };
    await assert.rejects(install({milesRuntimePair:true}),/simulated interposer/);
  } finally {
    apply.copyTracked=copyTracked;
  }
  assert.equal(interrupted,true);
  for (const [name,original] of before) assert.ok(read(name).equals(original),name);
  assert.ok(!fs.existsSync(file('d3d12.dll')) && !fs.existsSync(file('sl.common.dll')));
  assert.equal(backend.readManifest(gameDir),null);
  await install({milesRuntimePair:true});
  const managed=read('sl.interposer.dll');
  fs.appendFileSync(file('sl.interposer.dll'),'external change');
  await assert.rejects(install({milesRuntimePair:false}),/变化/);
  assert.ok(read('bink2w64.dll').equals(before.get('bink2w64.dll')));
  fs.writeFileSync(file('sl.interposer.dll'),managed);
  await restore();
  for (const [name,original] of before) assert.ok(read(name).equals(original),name);
});

test('x64 direct packages keep independent cache paths and verified identities across reinstall and restore',async t=>{
  const {RuntimePayload}=require('../src/core/runtime-payload');
  const {file,install,inspect,restore,userDataDir}=await setup();
  const prepared=new RuntimePayload(userDataDir,{legacyRoots:[payloadDir],fetcher:()=>{throw Error('offline');}});
  await prepared.prepare([legacyPack,route]);
  const name='mfgunlock-standalone.dll';
  assert.notEqual(fs.statSync(source(route,name)).size,fs.statSync(source(legacyPack,name)).size);
  const items=prepared.list().filter(item=>item.component===route);
  assert.equal(items.length,2);
  assert.ok(items.every(item=>item.downloaded && item.compatibility.gameSelectable));
  assert.equal(new Set(items.map(item=>item.files[0].path)).size,2);
  const library=new ComponentLibrary(userDataDir), options={payloadDir:prepared.payloadDir};
  const manual=await library.importPackage({component:route,version:'6.9.0',source:'fixture',files:{[name]:source(route,name)}});
  assert.equal(manual.version,'2.1.1');
  const notice=file('MFGUnlock-NOTICES.txt'), {statSync}=fs;
  let noticeStat;
  for (const [id,version] of [['','2.1.1'],[legacyPack,'2.0.0'],[manual.id,'2.1.1']]) {
    await install({renoPackageId:id},options);
    // Both releases have same-size notices. A Windows copy can retain the entire file stamp.
    noticeStat ??= statSync(notice);
    const stamp=t.mock.method(fs,'statSync',(target,...args)=>
      target===notice && !args[0]?.bigint ? noticeStat : statSync(target,...args));
    const status=inspect();
    stamp.mock.restore();
    assert.ok(fs.readFileSync(notice,'utf8').includes(version));
    assert.equal(status.filesPresent,true,status.error);
    assert.equal(status.providerVersion,version);
    assert.ok(fs.readFileSync(file(status.entry)).equals(fs.readFileSync(source(id===legacyPack?legacyPack:route,name))));
  }
  await restore();
  assert.ok(!fs.existsSync(file('dxgi.dll')));
});
