'use strict';

// Optional integration tests exercise actual release files in temporary game
// folders. No downloaded DLL is executed. Use the same archive dir as mfg-180.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {writePe} = require('./fixtures/pe');
const {root:payloadDir} = require('./fixtures/payload');
const {ComponentLibrary} = require('../src/core/component-library');
const {ComponentReview} = require('../src/core/component-review');
const {unpack,mapFiles} = require('../src/core/component-archive');
const {digest} = require('../src/core/runtime-components');
const {requiredPacks} = require('../src/core/runtime-payload');
const {getIni} = require('../src/core/feeder-config');
const {scanGame} = require('../src/core/scan');
const {byVersion} = require('../src/core/engine-packages');
const paired = require('../src/core/mfg-host');
const backends = require('../src/core/backend-manager');
const optional = require('../src/core/optional-graphics');
const archiveDir = process.env.NEURALFRAME_MFG_ARCHIVES_DIR;
const route = 'mfg-scene-feed';
const skip = !archiveDir || !fs.existsSync(path.join(archiveDir,'MFGUnlocker-v1.8.1.zip')) ||
  !fs.existsSync(path.join(payloadDir,paired.hostDll(paired.forEngine('1.8.1')).path));

async function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(),'nf-181-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true,maxRetries:3}));
  const userDataDir = path.join(root,'profile'), lib = new ComponentLibrary(userDataDir);
  const packages = {};
  for (const version of ['1.8.0','1.8.1']) {
    const archive = path.join(archiveDir,'MFGUnlocker-v'+version+'.zip');
    const dir = path.join(root,version);
    const archiveSha256 = digest(archive);
    assert.equal(archiveSha256,byVersion('mfg-universal',version).archiveSha256);
    await unpack(archive,dir);
    const files = await mapFiles(dir,'mfg-universal');
    packages[version] = (await lib.importPackage({component:'mfg-universal',files,version,archiveSha256})).id;
  }
  return function game(name, {vulkan = true, rtx = true, native = false, plugin = false} = {}) {
    const gameDir = path.join(root,name), local = rel => path.join(gameDir,rel);
    const exePath = writePe(local('game.exe'),{text:vulkan ? 'vulkan-1.dll\0vkCreateInstance\0' : 'D3D12CreateDevice'});
    if (native) fs.copyFileSync(path.join(payloadDir,'streamline/nvngx_dlss.dll'),local('nvngx_dlss.dll'));
    const read = name => fs.readFileSync(local(name),'utf8');
    const ini = key => getIni(read('OptiScaler.ini'),'FrameGen',key);
    const inspect = () => optional.inspect(gameDir,backends.readManifest(gameDir),userDataDir);
    const options = async (version,graphics = {}) => {
      const {chosen:target} = await scanGame(gameDir,exePath);
      assert.equal(target.api,vulkan?'vulkan':'dxgi');
      return {gameDir,exePath,userDataDir,payloadDir,route:plugin?'xemfg-optiscaler':route,
        bitness:64,api:target.api,apiLabel:target.apiLabel,target,nvidiaPresent:rtx,
        gpuName:rtx?'NVIDIA GeForce RTX 4070':'AMD Radeon RX 7800 XT',
        graphics:{mfgPackageId:packages[version] || '',...graphics}};
    };
    return {gameDir,local,read,ini,inspect,options,userDataDir};
  };
}

test('real Vulkan scene feed keeps native DLSS SR and gates the loader and companions by engine and GPU',{skip},async t=>{
  const game = await fixture(t);
  for (const [name,rtx,native] of [['rtx',true,false],['native',true,true],['amd',false,false]]) {
    const f = game(name,{rtx,native});
    const before = native && digest(f.local('nvngx_dlss.dll'));
    await assert.rejects(backends.install(await f.options('1.8.0')),/1\.8\.1/);
    assert.equal(fs.existsSync(f.local('winmm.dll')),false);
    await backends.install(await f.options('1.8.1'));
    assert.equal(digest(f.local('winmm.dll')),byVersion('mfg-universal','1.8.1').sha256);
    assert.equal(fs.existsSync(f.local('version.dll')),false);
    assert.equal(fs.existsSync(f.local('RTXMFG-Streamline/sl.interposer.dll')),rtx && !native);
    assert.equal(fs.existsSync(f.local('RTXMFG-XeSS/libxess_fg.dll')),!rtx);
    assert.equal(f.inspect().filesPresent,true);
    await backends.restore(f.gameDir);
    assert.equal(fs.existsSync(f.local('winmm.dll')),false);
    if (native) assert.equal(digest(f.local('nvngx_dlss.dll')),before);
  }
});

test('real 1.8.0 to 1.8.1 host, provider and config migration previews and preserves edits on uninstall',{skip},async t=>{
  const f = (await fixture(t))('plugin',{vulkan:false});
  const {local,read,ini} = f;
  const menu = 'RTX40MFG-UI.ini', control = 'RTXMFG-Universal.json';
  const ui = '\uFEFF[SceneFeed]\r\nOptiDlssMode=Quality\r\n';
  const json = '{ "followGame": false, "multiplier": 5, "myKey": 19 }\r\n';
  fs.writeFileSync(local(menu),ui);
  fs.writeFileSync(local(control),json);
  const opts = await f.options('1.8.0',{useOptiScaler:true});
  assert.deepEqual(requiredPacks({route,target:opts.target,config:opts}),['mfg-license','xemfg-opti-host-180','mfg-opti-runtime','sl-modern','fg-modern']);
  const review = new ComponentReview(f.userDataDir);
  const request = {kind:'install',config:{route,exePath:opts.exePath,graphics:opts.graphics}};
  const work = async () => ({ok:true,manifest:await backends.install(opts)});
  const preview = await review.run(f.gameDir,request,work);
  assert.ok(preview.preview.rows.some(r=>r.action==='add' && r.scope==='game'));
  assert.equal(fs.existsSync(local('dxgi.dll')),false);
  assert.equal(read(control),json);
  await review.run(f.gameDir,request,work,preview.preview.token);
  assert.equal(ini('FGInput'),'Plugin');
  assert.equal(ini('CustomFGInput'),'MFGUnlocker');
  assert.equal(ini('FGOutput'),'DLSSG');
  assert.equal(ini('FGNvngxReplacement'),'auto');
  assert.equal(f.inspect().useOptiScaler,true);
  assert.equal(f.inspect().filesPresent,true);
  assert.equal(read('MFG-Unlocker/'+menu),ui);
  assert.equal(read('MFG-Unlocker/'+control),json);
  assert.equal(fs.existsSync(local('OptiScaler/streamline/sl.interposer.dll')),true);
  assert.equal(fs.existsSync(local('version.dll')),false);
  fs.appendFileSync(local('OptiScaler.ini'),'\r\n[Player]\r\nCustom=19\r\n');
  fs.writeFileSync(local('MFG-Unlocker/'+control),json.replace('19','20'));
  fs.appendFileSync(local('MFG-Unlocker/'+menu),'Keep=1\r\n');
  await backends.install(await f.options('1.8.1'));
  assert.equal(ini('FGNvngxReplacement'),'None');
  assert.equal(f.inspect().hostVersion,'mfgunlocker-v1.8.1');
  assert.equal(f.inspect().providerVersion,'1.8.1');
  assert.equal(f.inspect().filesPresent,true);
  fs.writeFileSync(local('OptiScaler.ini'),read('OptiScaler.ini').replace('FGNvngxReplacement=None','FGNvngxReplacement=MFGUnlocker'));
  await backends.install(await f.options('1.8.1'));
  assert.equal(ini('FGNvngxReplacement'),'MFGUnlocker');
  await backends.restore(f.gameDir);
  assert.equal(read(menu),ui+'Keep=1\r\n');
  assert.equal(read(control),json.replace('19','20'));
  assert.equal(ini('FGNvngxReplacement'),'MFGUnlocker');
  assert.match(read('OptiScaler.ini'),/Custom=19/);
  for (const file of ['dxgi.dll','OptiScaler/plugins/MFGUnlocker.asi','OptiScaler/libxess_fg.dll',
    'OptiScaler/streamline/sl.interposer.dll','MFG-Unlocker/'+control]) assert.equal(fs.existsSync(local(file)),false,file);
});

test('real Vulkan AMD plugin uses DLSSG presentation and the XeMFG provider, protects ownership and restores',{skip},async t=>{
  const game = await fixture(t);
  for (const plugin of [false,true]) {
    const f = game('vk-'+plugin,{rtx:false,native:plugin,plugin});
    const {local,ini} = f;
    const control = 'RTXMFG-Universal.json', menu = 'RTX40MFG-UI.ini';
    const json = '{ "multiplier": 3, "custom": "kept" }\r\n';
    const ui = '[SceneFeed]\r\nBridgeVulkan=1\r\n';
    fs.writeFileSync(local(control),json);
    fs.writeFileSync(local(menu),ui);
    const opts = await f.options('1.8.1',plugin?{}:{useOptiScaler:true});
    fs.writeFileSync(local('winmm.dll'),'foreign');
    await assert.rejects(backends.install(opts),/占用|使用/);
    assert.equal(f.read('winmm.dll'),'foreign');
    fs.unlinkSync(local('winmm.dll'));
    await backends.install(opts);
    assert.equal(ini('FGInput'),plugin?'Upscaler':'Plugin');
    assert.equal(ini('FGOutput'),'DLSSG');
    assert.equal(ini('FGNvngxReplacement'),'MFGUnlocker');
    assert.equal(f.inspect().filesPresent,true);
    assert.equal(fs.existsSync(local('OptiScaler/streamline/sl.interposer.dll')),true);
    assert.equal(fs.existsSync(local('OptiScaler/streamline/sl.dlss_g.dll')),true);
    assert.equal(fs.existsSync(local('RTXMFG-Streamline/sl.interposer.dll')),false);
    assert.equal(fs.existsSync(local('RTXMFG-XeSS/libxess_fg.dll')),false);
    const updated = json.replace('kept','edited');
    assert.equal(f.read('MFG-Unlocker/'+control),json);
    assert.equal(f.read('MFG-Unlocker/'+menu),ui);
    assert.equal(fs.existsSync(local(control)),false);
    fs.writeFileSync(local('MFG-Unlocker/'+control),updated);
    if (plugin) {
      await backends.install(await f.options('1.7.2'));
      assert.equal(f.read(control),updated);
      assert.equal(f.read(menu),ui);
      assert.equal(fs.existsSync(local('MFG-Unlocker/'+control)),false);
      assert.equal(ini('FGOutput'),'XeFG');
      assert.equal(ini('FGNvngxReplacement'),'auto');
      assert.equal(fs.existsSync(local('OptiScaler/streamline/sl.interposer.dll')),false);
      assert.equal(f.inspect().hostVersion,'mfgunlocker-v1.7.2');
      await backends.install(await f.options('1.8.1'));
      assert.equal(f.read('MFG-Unlocker/'+control),updated);
      assert.equal(f.read('MFG-Unlocker/'+menu),ui);
      assert.equal(ini('FGOutput'),'DLSSG');
      assert.equal(ini('FGNvngxReplacement'),'MFGUnlocker');
    }
    const file = local('winmm.dll'), bytes = fs.readFileSync(file);
    fs.writeFileSync(file,'player');
    await assert.rejects(backends.restore(f.gameDir),/已变化/);
    assert.equal(f.read('winmm.dll'),'player');
    fs.writeFileSync(file,bytes);
    await backends.restore(f.gameDir);
    assert.equal(fs.existsSync(local('OptiScaler.ini')),false);
    assert.equal(fs.existsSync(file),false);
    assert.equal(f.read(control),updated);
    assert.equal(f.read(menu),ui);
  }
});

test('external 1.8.0 Vulkan loader upgrades only by consent, migrates XeFG and recovers the original host',{skip},async t=>{
  const f = (await fixture(t))('external');
  const {local,read,ini} = f;
  const original = paired.hostDll(paired.forEngine('1.8.0'));
  const pathHost = local('winmm.dll');
  fs.copyFileSync(path.join(payloadDir,original.path),pathHost);
  fs.mkdirSync(local('OptiScaler'));
  const intel = paired.runtime.files.filter(item=>/\/(libxell|libxess_fg)\.dll$/.test(item.path));
  assert.equal(intel.length,2);
  for (const item of intel) fs.copyFileSync(path.join(payloadDir,item.path),local(item.archivePath));
  const config = '[FrameGen]\r\nFGOutput=XeFG\r\nFGNvngxReplacement=auto\r\n[Player]\r\nCustom=1\r\n';
  fs.writeFileSync(local('OptiScaler.ini'),config);
  const opts = await f.options('1.8.1',{useOptiScaler:true});
  assert.equal(opts.target.sceneFeedHost,true);
  assert.equal(opts.target.xeMfgVulkanUpgrade,true);
  fs.renameSync(pathHost,local('dxgi.dll'));
  const wrongEntry = await f.options('1.8.1',{useOptiScaler:true,upgradeHost:true});
  assert.equal(wrongEntry.target.xeMfgVulkanUpgrade,false);
  await assert.rejects(backends.install(wrongEntry),/加载入口/);
  assert.equal(digest(local('dxgi.dll')),original.sha256);
  fs.renameSync(local('dxgi.dll'),pathHost);
  await assert.rejects(backends.install(opts),/不支持所选 Vulkan|不匹配/);
  assert.equal(digest(pathHost),original.sha256);
  assert.equal(read('OptiScaler.ini'),config);
  opts.graphics.upgradeHost = true;
  fs.mkdirSync(local('.rtx-fg-v3'));
  const owner = local('.rtx-fg-v3/mfg-optiscaler-host.json');
  fs.writeFileSync(owner,'{}');
  await assert.rejects(backends.install(opts),/RTXManager/);
  assert.equal(digest(pathHost),original.sha256);
  fs.unlinkSync(owner);
  await backends.install(opts);
  assert.equal(ini('FGOutput'),'DLSSG');
  assert.equal(ini('FGNvngxReplacement'),'MFGUnlocker');
  assert.equal(f.inspect().filesPresent,true);
  assert.equal(digest(pathHost),paired.hostDll(paired.forEngine('1.8.1')).sha256);
  assert.equal(backends.readManifest(f.gameDir).graphicsRoute.hostUpgrade.original,original.sha256);
  fs.writeFileSync(local('OptiScaler.ini'),read('OptiScaler.ini').replace('Custom=1','Custom=2'));
  await backends.restore(f.gameDir);
  assert.equal(ini('FGOutput'),'XeFG');
  assert.equal(ini('FGNvngxReplacement'),'auto');
  assert.match(read('OptiScaler.ini'),/Custom=2/);
  assert.equal(digest(pathHost),original.sha256);
  for (const item of intel) assert.equal(digest(local(item.archivePath)),item.sha256);
});

test('combined Vulkan plugin prepares dependencies, previews without writes and retains the mode on reapply',{skip},async t=>{
  const f = (await fixture(t))('combined');
  const combined = require('../src/core/combined-manager');
  const guards = require('../src/core/install-guards');
  const {userDataDir,exePath,gpuName,graphics} = await f.options('1.8.1',{useOptiScaler:true});
  t.mock.method(guards,'queryNvidiaSmi',async ()=>gpuName+', 590.00, 12288, 1024, 11264, 200, 225');
  t.mock.method(guards,'displayAdapters',async ()=>({name:gpuName,nvidiaPresent:true}));
  t.mock.method(guards,'assertGameClosed',async ()=>{});
  const detectedHardware = await combined.detectHardwareEnvironment(true);
  const cfg = {route,userDataDir,payloadDir,exePath,graphics};
  const review = new ComponentReview(userDataDir);
  const request = {kind:'enhanced',config:cfg};
  let calls = 0;
  const requirePayload = async req=>{
    calls++;
    assert.deepEqual(requiredPacks(req),['mfg-license','xemfg-opti-host-181','mfg-opti-runtime','sl-modern','fg-modern']);
  };
  const work = () => combined.applyCombinedConfiguration(f.gameDir,{...cfg,requirePayload});
  const {preview} = await review.run(f.gameDir,request,work);
  assert.deepEqual(preview.conflicts,[]);
  assert.equal(fs.existsSync(f.local('winmm.dll')),false);
  assert.equal((await review.run(f.gameDir,request,work,preview.token)).ok,true);
  assert.equal((await combined.applyCombinedConfiguration(f.gameDir,{...cfg,graphics:{},requirePayload})).ok,true);
  assert.ok(calls>=2);
  const status = await combined.inspectCombinedStatus(f.gameDir,{userDataDir,payloadDir,exePath,detectedHardware});
  assert.equal(status.graphicsRoute.useOptiScaler,true);
  assert.equal(status.graphicsRoute.filesPresent,true);
  assert.equal(status.graphicsRoute.providerVersion,'1.8.1');
  assert.equal(status.mfg.status,'experimental',JSON.stringify(status.mfg.conflicts));
  assert.equal(status.diagnostics.combinedStatus,'experimental',JSON.stringify(status.diagnostics.dllConflicts));
  assert.equal(status.mfg.conflicts.some(c=>c.code==='UNSUPPORTED_API_FOR_MFG'),false);
  await backends.restore(f.gameDir);
  assert.equal(fs.existsSync(f.local('winmm.dll')),false);
});

test('a failed plugin migration rolls back the new host, runtime and settings without claiming external files',{skip},async t=>{
  const f = (await fixture(t))('rollback',{rtx:false});
  const {local,read} = f;
  const opts = await f.options('1.8.1',{useOptiScaler:true});
  const apply = require('../src/core/apply');
  const menu = 'RTX40MFG-UI.ini', control = 'RTXMFG-Universal.json';
  const layout = 'RTX40MFG-UI-layout.ini';
  const mod = 'MFG-Unlocker/';
  const originals = {[menu]:'[SceneFeed]\r\nBridgeVulkan=1\r\n',[control]:'{"multiplier":4,"custom":true}\n',
    [layout]:'[Window][MFG]\r\nPos=10,20\r\n'};
  for (const [rel,text] of Object.entries(originals)) fs.writeFileSync(local(rel),text);
  fs.mkdirSync(local(mod));
  fs.writeFileSync(local(mod+layout),'existing');
  await assert.rejects(backends.install(opts),/RTX40MFG-UI-layout.ini/);
  assert.equal(read(mod+layout),'existing');
  assert.equal(fs.existsSync(local('winmm.dll')),false);
  fs.unlinkSync(local(mod+layout));
  const item = paired.runtime.files.find(item=>item.path.endsWith('/libxell.dll'));
  fs.mkdirSync(local('OptiScaler'));
  fs.copyFileSync(path.join(payloadDir,item.path),local(item.archivePath));
  let attempted = false;
  const write = apply.writeTracked;
  t.mock.method(apply,'writeTracked',async (manifest,dir,dest,...args)=>{
    if (dest === local(mod+layout)) {
      attempted = true;
      assert.equal(fs.existsSync(local('winmm.dll')),true);
      assert.equal(fs.existsSync(local('OptiScaler.ini')),true);
      assert.equal(read(mod+control),originals[control]);
      assert.equal(read(mod+menu),originals[menu]);
      throw Object.assign(new Error('injected layout write failure'),{code:'EACCES'});
    }
    return write(manifest,dir,dest,...args);
  });
  await assert.rejects(backends.install(opts),/injected layout write failure/);
  assert.equal(attempted,true);
  for (const [rel,text] of Object.entries(originals)) {
    assert.equal(read(rel),text);
    assert.equal(fs.existsSync(local(mod+rel)),false);
  }
  for (const name of ['winmm.dll','OptiScaler.ini','OptiScaler/libxess_fg.dll',
    'OptiScaler/plugins/MFGUnlocker.asi','OptiScaler/streamline/sl.interposer.dll'])
    assert.equal(fs.existsSync(local(name)),false,name);
  assert.equal(digest(local(item.archivePath)),item.sha256);
  assert.ok(!backends.readManifest(f.gameDir));
  apply.writeTracked.mock.restore();
  await backends.install(opts);
  assert.equal(f.inspect().filesPresent,true);
  await backends.restore(f.gameDir);
  for (const [rel,text] of Object.entries(originals)) assert.equal(read(rel),text);
  assert.equal(digest(local(item.archivePath)),item.sha256);
});
