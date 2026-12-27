import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {createRequire} from 'node:module';
import {buildGraphicsApplyPayload,normalizeGraphicsDrafts} from '../ui/src/features/gameDrafts.ts';
import {buildLabel,groupLibrary,versionProjectEvidence} from '../ui/src/features/libraryCatalog.ts';

const require = createRequire(import.meta.url);
const {writePe} = require('./fixtures/pe');
const paired = require('../src/core/mfg-host');
const supplements = require('../src/core/mfg-plugin-files');
const {pluginSupplementPlan} = require('../src/shared/game-version-policy');
const {packs} = require('../src/core/runtime-catalog.json');
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const digest = file => sha(fs.readFileSync(file));
const folder = 'OptiScaler/plugins/MFGUnlock-Streamline';
const dirs = [folder,'OptiScaler/MFGUnlock-Streamline','MFGUnlock-Streamline'];
const gpu = {gpuName:'NVIDIA GeForce RTX 4070',nvidiaPresent:true};
const target = {api:'dxgi',apiLabel:'DirectX 12',bitness:64,hasNativeFg:false,hasNativeDlss:false,
  hasGameStreamlineFg:false,hasNativeDlssFg:false,hasOptiScalerConfig:false,hasXeMfgDx12Upscaler:true};
const route = 'xemfg-optiscaler';
const mkdir = file => fs.mkdirSync(path.dirname(file),{recursive:true});
function put(file,bytes) { mkdir(file); fs.writeFileSync(file,bytes); }

// Check the real catalog separately from the offline transaction fixture below.
test('exact bilingual menu archives and DLLs are pinned independently of the original host pairings', () => {
  for (const [version,zip,dll] of [
    ['1.7.3','f19abee1eeb0ba474b767e24ef597ae6a162d29595913c0a958784fb0a72c68c','761507e09de816f4b811aa078e85910a032665f2e8bb5154f07e64e45c0c43ea'],
    ['1.8.0','ca440bff21b1b287456984a8a0dbcf522a12a78b96b127546b28b271e54062c0','4107b7af8cccc4d8edca5cd988978934b35194b30adc46be32aa51fd9ff3d685'],
    ['1.8.1','462c5e3732765181eb038d8590c886db459bd739f38e3b76ace1402e34dd4e2c','b7146ecda33131a05994677e3ecc680f9bd090eb6c21d690e08ccd60dffd3233'],
  ]) {
    const host = paired.forEngine(version,true);
    assert.equal(host.sha256,zip);
    assert.equal(host.url,'https://github.com/pandaligx/RTX-FG-Manager/releases/download/payloads/mfg-optiscaler-menu-'+version+'-'+zip.slice(0,12)+'.zip');
    assert.equal(host.contentId,sha(JSON.stringify(host.files)));
    assert.deepEqual(host.files.map(file => file.archivePath).sort(),
      ['host/OptiScaler.dll','licenses/GPL.txt','licenses/MFG.txt','licenses/font-OFL.txt']);
    assert.equal(paired.hostDll(host).sha256,dll);
    assert.equal(paired.hostVersion(host),'mfgunlocker-v'+version);
    assert.equal(paired.forEngine(version).repository,'dashdogy/OptiScaler');
    assert.notEqual(paired.hostDll(paired.forEngine(version)).sha256,dll);
  }
  const [group] = groupLibrary({runtimePacks:paired.bilingualPacks,packages:[]},[]);
  assert.deepEqual(group.versions.map(row => row.pack.id),['xemfg-opti-menu-181','xemfg-opti-menu-180','xemfg-opti-menu-173']);
  assert.equal(buildLabel(group.versions[0]),'MFG 双语宿主');
  assert.match(JSON.stringify(versionProjectEvidence(group.versions[0])),/4\.3\.64/);
  assert.equal(paired.forEngine('1.7.3'),paired.forEngine('1.7.2'));
  assert.equal(paired.forEngine('1.7.2',true),undefined);
  assert.equal(paired.forEngine('1.8.2',true),undefined);
});

test('RTX supplement eligibility distinguishes native input, SR-only, GPU, version and Vulkan', () => {
  const packs = (version,change={},config={}) => supplements.requiredPacks(version,{...target,...change},
    {...gpu,graphics:{supplementFg:true},...config});
  const fg = ['sm86-native-streamline','sm86-native-fg'];
  for (const version of ['1.8.0','1.8.1']) {
    assert.deepEqual(packs(version,{hasNativeDlss:true}),fg);
    assert.deepEqual(packs(version),[...fg,'sm86-native-sr']);
    for (const key of ['hasNativeFg','hasGameStreamlineFg','hasNativeDlssFg','hasXeMfgDlssFgDx12']) {
      assert.equal(pluginSupplementPlan(version,{...target,[key]:true},true),'native');
      assert.deepEqual(packs(version,{[key]:true}),[]);
    }
    assert.deepEqual(packs(version,{}, {graphics:{}}),[]);
    assert.deepEqual(packs(version,{}, {gpuName:'AMD Radeon RX 7900',nvidiaPresent:false}),[]);
    assert.deepEqual(packs(version,{hasNativeFg:undefined}),[]);
  }
  assert.deepEqual(packs('1.7.3'),[]);
  assert.deepEqual(packs('1.8.0',{api:'vulkan'}),[]);
  assert.deepEqual(packs('1.8.1',{api:'vulkan',hasXeMfgDlssSrVk:true}),fg);
});

test('deployment drafts retain explicit off, reject stale preset switches and stay local to hosted routes', () => {
  const currentGraphics = {bilingualHost:true,supplementFg:true,useOptiScaler:true};
  const patch = {bilingualHost:false,supplementFg:false};
  const draft = normalizeGraphicsDrafts({graphicsKey:'x',graphicsRoute:route,currentGraphics,patch}).x;
  assert.deepEqual(draft,patch);
  assert.equal(normalizeGraphicsDrafts({graphicsKey:'x',graphicsRoute:route,currentGraphics:{},patch}).x,undefined);
  const options = {managed:true,bilingual:true,supplement:'fg'};
  const build = (graphicsRoute,graphicsDraft,pluginOptions,graphicsValues=currentGraphics) =>
    buildGraphicsApplyPayload({graphicsRoute,currentGraphics,graphicsDraft,pluginOptions,graphicsValues,exe:{path:'game.exe'}}).graphics;
  assert.deepEqual(build(route,draft,options),patch);
  assert.deepEqual(build('mfg-scene-feed',draft,options),{useOptiScaler:true,...patch});
  assert.deepEqual(build('mfg-scene-feed',draft,options,{}),undefined);
  assert.deepEqual(build(route,{supplementFg:true,bilingualHost:true},{...options,bilingual:false,supplement:'native'}),patch);
  assert.deepEqual(build(route,{supplementFg:true},{...options,supplement:null}),{});
  assert.deepEqual(build(route,{}, {...options,supplement:null,unsupportedVersion:true}),{supplementFg:false});
  const switched = normalizeGraphicsDrafts({graphicsKey:'x',graphicsRoute:'mfg-scene-feed',currentGraphics:{},
    graphicsDraft:{bilingualHost:true,supplementFg:true,useOptiScaler:true},patch:{useOptiScaler:false}});
  assert.equal(switched.x,undefined);
});

test('menu defaults preserve an explicit language and never resolve custom or unrelated Streamline paths', () => {
  const supplement = {record:{supplementFg:true,supplementPlan:'fg-sr'},install:'fg-sr'};
  const defaults = (text,extra={}) => supplements.menuDefaults({text,supplement,bilingualHost:true,locale:'zh-CN',...extra});
  assert.deepEqual(defaults(''),[['Overlay','Language','zh-CN'],['SceneFeed','StreamlinePath',folder],
    ['SceneFeed','Enabled','1'],['SceneFeed','DriverFiles','0']]);
  assert.deepEqual(defaults('[Overlay]\nLanguage=auto\n[SceneFeed]\nStreamlinePath=.\\'+folder.replaceAll('/','\\')+'\\',
    {supplement:{record:supplement.record}}),[]);
  for (const value of ['../manual','\\\\server\\share','OptiScaler/streamline','RTXMFG-Streamline','D:\\runtime']) {
    assert.throws(()=>defaults('[SceneFeed]\nStreamlinePath='+value),/Streamline/);
  }
  assert.deepEqual(defaults('',{bilingualHost:false,supplement:{record:{}},old:supplement.record}),[
    ['SceneFeed','StreamlinePath',null],['SceneFeed','Enabled',null],['SceneFeed','DriverFiles',null]]);
  assert.deepEqual(defaults('',{locale:'de-DE',supplement:{record:{}}}),[['Overlay','Language','en']]);
});

// This file runs in its own Node test process. The application validates real
// hashes against synthetic catalog items created before loading the installer.
// No production binary, game, remote source or system profile is used.
function fixture(t,version='1.8.1') {
  const root = fs.mkdtempSync(path.join(os.tmpdir(),'nf-plugin-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true,maxRetries:3}));
  const gameDir = path.join(root,'game'), bin = path.join(gameDir,'bin');
  const local = name => path.join(bin,name);
  const exePath = writePe(local('game.exe'),{text:'D3D12CreateDevice'});
  const payloadDir = path.join(root,'payload'), userDataDir = path.join(root,'profile');
  const source = item => path.join(payloadDir,item.path);
  const hosts = [...paired.hostPacks,...paired.bilingualPacks];
  const ids = ['xemfg-intel','mfg-opti-runtime','mfg-license',...hosts.map(pack=>pack.id),
    'sm86-native-streamline','sm86-native-fg','sm86-native-sr','sl-modern','fg-modern'];
  for (const pack of packs.filter(pack=>ids.includes(pack.id))) for (const item of pack.files) {
    const name = path.basename(item.path);
    let bytes = 'Synthetic '+name;
    if (name === 'OptiScaler.ini') bytes = '[Plugins]\nLoadAsiPlugins=false\n[FrameGen]\nFGInput=auto\nFGOutput=auto\n';
    if (name === 'OptiScaler.dll') bytes += ' host '+'.'.repeat(hosts.indexOf(pack)+1);
    put(source(item),bytes);
    Object.assign(item,{size:Buffer.byteLength(bytes),sha256:sha(bytes)});
  }
  const filePath = writePe(path.join(root,'MFGUnlocker.dll'),{text:'MFGUnlocker synthetic '+version});
  const engine = {version,filePath,size:fs.statSync(filePath).size,sha256:digest(filePath),compatible:true,verified:true,
    capabilities:{modFolder:version.startsWith('1.8.'),xeMfgStreamline:true,sceneFeed:version.startsWith('1.8.'),
      sceneFeedVulkan:version === '1.8.1',optiScalerPluginApi:version.startsWith('1.8.')}};
  const engines = require('../src/core/engine-packages');
  t.mock.method(engines,'xeMfgSelection',async () => engine);
  const byVersion = engines.byVersion;
  t.mock.method(engines,'byVersion',(component,ver,hash,...args) =>
    component === 'mfg-universal' && ver === version && hash === engine.sha256 ? engine : byVersion(component,ver,hash,...args));
  const scanned = {...target,path:exePath};
  t.mock.method(require('../src/core/scan'),'scanGame',async () => ({chosen:scanned}));
  const backends = require('../src/core/backend-manager');
  const options = {gameDir,exePath,route,payloadDir,userDataDir,...gpu,...target,target:scanned};
  const install = (graphics={},override={}) => backends.install({...options,graphics:{mfgPackageId:'synthetic',...graphics},...override});
  const restore = () => backends.restore(gameDir);
  const inspect = () => require('../src/core/optional-graphics').inspect(gameDir,backends.readManifest(gameDir),userDataDir);
  function manual(dir) {
    for (const entry of require('../src/core/renodx-mfg').companionFiles({privateFg:true,privateSr:true})) {
      if (!entry.name.endsWith('.dll')) continue;
      put(local(path.join(dir,path.basename(entry.name))),fs.readFileSync(source(entry.item)));
    }
  }
  return {gameDir,userDataDir,engine,local,scanned,source,install,restore,inspect,manual};
}

test('plugin preview, variant switch, reapply, private runtime retirement and uninstall preserve unrelated files', async t => {
  const f = fixture(t);
  const {simulate} = require('../src/core/preview-fs');
  const choice = {bilingualHost:true,supplementFg:true};
  const {result} = await simulate(()=>f.install(choice));
  assert.equal(result.graphicsRoute.supplementPlan,'fg-sr');
  assert.equal(fs.existsSync(f.local(folder)),false);
  const m = await f.install(choice);
  assert.equal(m.graphicsRoute.bilingualHost,true);
  const menu = f.local('MFG-Unlocker/RTX40MFG-UI.ini');
  assert.match(fs.readFileSync(menu,'utf8'),/DriverFiles=0/);
  assert.equal(fs.readdirSync(f.local(folder)).length,10);
  assert.equal(digest(f.local('dxgi.dll')),paired.hostDll(paired.forEngine('1.8.1',true)).sha256);
  assert.equal(f.inspect().filesPresent,true);
  await f.install();
  assert.equal(f.inspect().supplementFg,true);
  put(f.local('OptiScaler/streamline/player.txt'),'host files');
  put(f.local('RTXMFG-Streamline/player.txt'),'scene files');
  await f.install({bilingualHost:false,supplementFg:false});
  assert.doesNotMatch(fs.readFileSync(menu,'utf8'),/StreamlinePath=|DriverFiles=|Enabled=/);
  assert.equal(digest(f.local('dxgi.dll')),paired.hostDll(paired.forEngine('1.8.1')).sha256);
  assert.equal(fs.existsSync(f.local(folder)),false);
  assert.equal(fs.existsSync(f.local('OptiScaler/plugins/MFG-Unlocker-Host-font-OFL.txt')),false);
  assert.equal(f.inspect().filesPresent,true);
  await f.restore();
  assert.equal(fs.existsSync(f.local('dxgi.dll')),false);
  assert.equal(fs.readFileSync(f.local('OptiScaler/streamline/player.txt'),'utf8'),'host files');
  assert.equal(fs.readFileSync(f.local('RTXMFG-Streamline/player.txt'),'utf8'),'scene files');
});

for (const dir of dirs) test('verified manual supplement is never claimed or removed in '+dir,async t => {
  const f = fixture(t);
  f.manual(dir);
  const file = f.local(dir+'/sl.interposer.dll');
  const before = digest(file);
  const m = await f.install({supplementFg:true});
  assert.equal(m.graphicsRoute.supplementManual,dir);
  assert.equal(f.inspect().filesPresent,true);
  assert.ok(!m.added.some(file => file.includes('MFGUnlock-Streamline')));
  assert.ok(!Object.keys(m.graphicsRoute.files).some(file => file.includes('MFGUnlock-Streamline')));
  assert.deepEqual(supplements.requiredPacks('1.8.1',f.scanned,{...gpu,graphics:{supplementFg:true}}),[]);
  await f.install({supplementFg:false});
  assert.equal(digest(file),before);
  await f.restore();
  assert.equal(digest(file),before);
});

test('partial, duplicate and tampered manual folders block opt-in before writing the host',async t => {
  const f = fixture(t);
  fs.mkdirSync(f.local(folder),{recursive:true});
  await assert.rejects(f.install({supplementFg:true}),/MFG 补件/);
  assert.equal(fs.existsSync(f.local('dxgi.dll')),false);
  f.manual(folder);
  const file = f.local(folder+'/sl.pcl.dll');
  const data = fs.readFileSync(file);
  data[1] ^= 1;
  put(file,data);
  await assert.rejects(f.install({supplementFg:true}),/MFG 补件/);
  assert.equal(digest(file),sha(data));
  f.manual(folder);
  f.manual(dirs[1]);
  await assert.rejects(f.install({supplementFg:true}),/MFG 补件/);
  assert.equal(fs.existsSync(f.local('dxgi.dll')),false);
  assert.ok(!(await f.install()).graphicsRoute.supplementFg);
  await f.restore();
  assert.equal(fs.existsSync(file),true);
});

test('preserve a changed managed supplement, reject incomplete ownership, and never follow links',async t => {
  const f = fixture(t);
  const m = await f.install({supplementFg:true});
  const file = f.local(folder+'/sl.common.dll');
  const rel = path.relative(f.gameDir,file);
  const tampered = structuredClone(m);
  tampered.added = tampered.added.filter(name=>name !== rel);
  assert.throws(()=>supplements.checkReceipt(f.gameDir,tampered),/安装记录/);
  const bytes = fs.readFileSync(file);
  fs.appendFileSync(file,'player bytes');
  assert.equal(f.inspect().filesPresent,false);
  await assert.rejects(f.install({supplementFg:false}),/已变化/);
  await assert.rejects(f.restore(),/已变化/);
  assert.ok(fs.readFileSync(file,'utf8').endsWith('player bytes'));
  put(file,bytes);
  await f.restore();
  const outside = path.join(f.gameDir,'manual');
  fs.mkdirSync(outside);
  put(path.join(outside,'keep'),'manual');
  fs.symlinkSync(outside,f.local(dirs[2]),process.platform === 'win32' ? 'junction' : 'dir');
  await assert.rejects(f.install({supplementFg:true}),err=>err.code === 'errUnsafeTarget');
  assert.equal(fs.readFileSync(path.join(outside,'keep'),'utf8'),'manual');
});

test('a fresh scan vetoes stale FG requests and retains the original SR integration',async t => {
  const f = fixture(t);
  f.scanned.hasNativeFg = true;
  const m = await f.install({supplementFg:true},{target:{...f.scanned,hasNativeFg:false}});
  assert.equal(m.graphicsRoute.supplementFg,undefined);
  assert.equal(fs.existsSync(f.local(folder)),false);
  await f.restore();
  f.scanned.hasNativeFg = false;
  f.scanned.hasNativeDlss = true;
  const updated = await f.install({supplementFg:true});
  assert.equal(updated.graphicsRoute.supplementPlan,'fg');
  assert.equal(fs.readdirSync(f.local(folder)).length,7);
  assert.equal(fs.existsSync(f.local(folder+'/sl.dlss.dll')),false);
  assert.equal(fs.existsSync(f.local(folder+'/nvngx_dlss.dll')),false);
  await f.restore();
});

test('matching versions do not allow an implicit takeover of an existing author host',async t => {
  const f = fixture(t);
  const existing = paired.hostDll(paired.forEngine('1.8.1'));
  put(f.local('dxgi.dll'),fs.readFileSync(f.source(existing)));
  put(f.local('OptiScaler.ini'),'[Plugins]\nLoadAsiPlugins=false\n[FrameGen]\nFGInput=auto\n');
  for (const item of packs.find(p=>p.id==='xemfg-intel').files.filter(item=>item.path.endsWith('.dll')))
    put(f.local('OptiScaler/'+path.basename(item.path)),fs.readFileSync(f.source(item)));
  Object.assign(f.scanned,{hasOptiScalerConfig:true,xeMfgOptiHost:'dx12',sceneFeedHost:true});
  await assert.rejects(f.install({bilingualHost:true}),/不匹配/);
  await assert.rejects(f.install({supplementFg:true}),/配套宿主/);
  assert.equal(digest(f.local('dxgi.dll')),existing.sha256);
  const record = await f.install({upgradeHost:true,bilingualHost:true});
  assert.equal(record.graphicsRoute.hostUpgrade.original,existing.sha256);
  assert.equal(f.inspect().bilingualHost,true);
  await f.restore();
  assert.equal(digest(f.local('dxgi.dll')),existing.sha256);
});

test('invalid renderer values and tampered supplement sources fail before the first write',async t => {
  const f = fixture(t);
  for (const graphics of [{supplementFg:1},{bilingualHost:'true'}])
    await assert.rejects(f.install(graphics),/插件模式/);
  await assert.rejects(f.install({supplementFg:true},{gpuName:'AMD Radeon RX 7800 XT',nvidiaPresent:false}),/RTX/);
  const item = packs.find(p=>p.id==='sm86-native-fg').files.find(item=>item.path.endsWith('nvngx_dlssg.dll'));
  fs.appendFileSync(f.source(item),'damage');
  await assert.rejects(f.install({supplementFg:true}),/重新准备组件/);
  assert.equal(fs.existsSync(f.local(folder)),false);
  assert.equal(fs.existsSync(f.local('dxgi.dll')),false);
});

test('hosted Vulkan scene mode prepares the matching bilingual pair and keeps the host and plugin SDKs distinct',async t => {
  const f = fixture(t);
  const {ComponentLibrary} = require('../src/core/component-library');
  const lib = new ComponentLibrary(f.userDataDir);
  const pkg = await lib.importPackage({component:'mfg-universal',version:f.engine.version,files:{'MFGUnlocker.dll':f.engine.filePath}});
  const engines = require('../src/core/engine-packages');
  const describe = engines.describe;
  t.mock.method(engines,'describe',(component,entry,...args) =>
    entry?.id === pkg.id ? f.engine : describe(component,entry,...args));
  const graphics = {mfgPackageId:pkg.id,useOptiScaler:true,bilingualHost:true,supplementFg:true};
  const mode = {route:'mfg-scene-feed',api:'vulkan',apiLabel:'Vulkan'};
  Object.assign(f.scanned,mode,{hasNativeDlss:true,hasXeMfgDlssSrVk:true});
  const required = require('../src/core/runtime-payload').requiredPacks({
    route:mode.route,target:f.scanned,config:{...gpu,graphics,userDataDir:f.userDataDir}});
  assert.deepEqual(required,['mfg-license','xemfg-opti-menu-181','mfg-opti-runtime',
    'sl-modern','fg-modern','sm86-native-streamline','sm86-native-fg']);
  await assert.rejects(f.install({...graphics,useOptiScaler:false},mode),/插件模式/);
  await f.install(graphics,mode);
  assert.equal(f.inspect().filesPresent,true);
  assert.equal(f.inspect().supplementPlan,'fg');
  assert.equal(digest(f.local('winmm.dll')),paired.hostDll(paired.forEngine('1.8.1',true)).sha256);
  assert.ok(fs.existsSync(f.local('OptiScaler/streamline/sl.interposer.dll')));
  assert.ok(fs.existsSync(f.local(folder+'/sl.interposer.dll')));
  await f.restore();
  assert.equal(fs.existsSync(f.local('winmm.dll')),false);
  assert.equal(fs.existsSync(f.local(folder)),false);
});

test('the 1.7.3 bilingual host leaves original 1.7.2 pairing and legacy menu layout intact',async t => {
  const f = fixture(t,'1.7.3');
  put(f.local('RTX40MFG-UI.ini'),'[Overlay]\nLanguage=en\n[Input]\nHotkey=0x2D\n');
  await assert.rejects(f.install({supplementFg:true}),/1\.8\.0/);
  await f.install({bilingualHost:true});
  assert.equal(f.inspect().hostVersion,'mfgunlocker-v1.7.3');
  assert.equal(f.inspect().filesPresent,true);
  assert.equal(fs.existsSync(f.local('MFG-Unlocker/RTX40MFG-UI.ini')),false);
  assert.match(fs.readFileSync(f.local('RTX40MFG-UI.ini'),'utf8'),/Language=en/);
  await f.install({bilingualHost:false});
  assert.equal(f.inspect().hostVersion,'mfgunlocker-v1.7.2');
  await f.restore();
  assert.equal(fs.readFileSync(f.local('RTX40MFG-UI.ini'),'utf8'),'[Overlay]\nLanguage=en\n[Input]\nHotkey=0x2D\n');
});

test('1.8.0 rejects Vulkan and supports the exact DX12 menu and supplemental package',async t => {
  const f = fixture(t,'1.8.0');
  const choice = {supplementFg:true,bilingualHost:true};
  await assert.rejects(f.install(choice,{api:'vulkan',apiLabel:'Vulkan',
    target:{...f.scanned,api:'vulkan',apiLabel:'Vulkan',hasXeMfgVkUpscaler:true}}),/Vulkan/);
  assert.equal(fs.existsSync(f.local('winmm.dll')),false);
  await f.install(choice);
  assert.equal(f.inspect().hostVersion,'mfgunlocker-v1.8.0');
  assert.equal(f.inspect().supplementPlan,'fg-sr');
  await f.restore();
});

test('a stale ownership record cannot switch an otherwise known host',async t => {
  const f = fixture(t);
  const receipt = await f.install({bilingualHost:true});
  const file = path.join(require('../src/core/apply').backupRoot(f.gameDir),'manifest.json');
  const original = fs.readFileSync(file);
  const host = f.local('dxgi.dll'), saved = digest(host);
  delete receipt.graphicsRoute.files[receipt.graphicsRoute.hostUpgrade.rel];
  put(file,JSON.stringify(receipt));
  assert.equal(f.inspect().filesPresent,false);
  await assert.rejects(f.install({bilingualHost:false}),/安装记录/);
  assert.equal(digest(host),saved);
  put(file,original);
  await f.restore();
});

test('turning off supplemental files keeps edited scene and driver choices', async t => {
  const f=fixture(t);
  const menu=f.local('MFG-Unlocker/RTX40MFG-UI.ini');
  await f.install({supplementFg:true});
  const previous=fs.readFileSync(menu,'utf8');
  assert.match(previous,/Enabled=1/);
  assert.match(previous,/DriverFiles=0/);
  fs.writeFileSync(menu,previous.replace('Enabled=1','Enabled=0').replace('DriverFiles=0','DriverFiles=1'));
  await f.install({supplementFg:false});
  const after=fs.readFileSync(menu,'utf8');
  assert.match(after,/Enabled=0/);
  assert.match(after,/DriverFiles=1/);
  assert.doesNotMatch(after,/StreamlinePath=/);
  await f.restore();
  assert.match(fs.readFileSync(menu,'utf8'),/DriverFiles=1/);
});

test('plugin preset preview, game-side changes, reapply and uninstall use shared host fields without touching standalone values',async t=>{
  const f=fixture(t);
  const {simulate}=require('../src/core/preview-fs');
  const host=f.local('OptiScaler.ini');
  const standalone='{"followGame":false,"multiplier":6,"myKey":31}\n';
  put(f.local('RTXMFG-Universal.json'),standalone);
  const choice={hostEntry:'dxgi.dll',pluginSettings:{enabled:'true',output:'XeFG',xeDynamic:'true',xeCount:'3',
    xeTarget:'143.856',limit:'119.88'}};
  await assert.rejects(f.install({hostEntry:'../dxgi.dll'}),/入口/);
  await assert.rejects(f.install({pluginSettings:{StreamlinePath:'manual'}}),/预设参数/);
  assert.equal(fs.existsSync(host),false);
  await simulate(()=>f.install(choice));
  assert.equal(fs.existsSync(host),false);
  await f.install(choice);
  const current=f.inspect();
  assert.equal(current.error,undefined);
  assert.equal(current.hostEntry,'dxgi.dll');
  assert.equal(current.dynamic,true);
  assert.equal(current.pluginSettings.xeTarget,'143.856');
  assert.equal(current.pluginSettings.limit,'119.88');
  assert.equal(fs.readFileSync(f.local('MFG-Unlocker/RTXMFG-Universal.json'),'utf8'),standalone);
  const edited=fs.readFileSync(host,'utf8').replace('143.856','144.125000')+'\n[User]\nHotkey=88\n';
  fs.writeFileSync(host,edited);
  assert.equal(f.inspect().pluginSettings.xeTarget,'144.125');
  await f.install({pluginSettings:{xeDynamic:'false'}});
  assert.equal(f.inspect().multiplier,4);
  assert.match(fs.readFileSync(host,'utf8'),/144\.125000/);
  await f.restore();
  const restored=fs.readFileSync(host,'utf8');
  assert.match(restored,/Hotkey=88/);
  assert.match(restored,/144\.125000/);
  assert.doesNotMatch(restored,/InterpolationCount=3|FramerateLimit=119\.88/);
  assert.equal(fs.readFileSync(f.local('RTXMFG-Universal.json'),'utf8'),standalone);
});
