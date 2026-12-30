'use strict';

// Keep all writes away from the reference files. Only copy the packs requested
// by the running desktop into an otherwise empty, disposable component store.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {createHash} = require('node:crypto');
const {writePe} = require('../test/fixtures/pe');
const {RuntimePayload} = require('../src/core/runtime-payload');
const {CONSUMER} = require('../src/core/renodx-release');

const describe = result => JSON.stringify(result)?.slice(0,1200);
const ok = result => assert.equal(result?.ok,true,describe(result));
async function hash(file) {
  const sha = createHash('sha256');
  for await (const chunk of fs.createReadStream(file)) sha.update(chunk);
  return sha.digest('hex');
}

async function seed(profile, ids) {
  const cache = new RuntimePayload(profile);
  for (const dep of ids) {
    assert.match(dep,/^runtime:/);
    const pack = cache.pack(dep.slice(8));
    for (const meta of pack.files) {
      const source = path.join(process.env.NEURALFRAME_TEST_PAYLOAD_DIR,meta.path);
      assert.equal(fs.statSync(source).size,meta.size,source);
      assert.equal(await hash(source),meta.sha256,source);
      const cached = path.join(cache.directory(pack),meta.path);
      fs.mkdirSync(path.dirname(cached),{recursive:true});
      fs.copyFileSync(source,cached);
    }
  }
}

module.exports = async function checkInstallation(run,tmp) {
  if (!process.env.NEURALFRAME_TEST_PAYLOAD_DIR) {
    if (process.argv.includes('--install-only')) throw Error('Set NEURALFRAME_TEST_PAYLOAD_DIR to a complete verified view.');
    return;
  }
  const profile = path.join(tmp,'安装与还原 配置');
  const game = path.join(tmp,'安装与还原 游戏');
  const file = name => path.join(game,name);
  fs.mkdirSync(profile);
  fs.writeFileSync(path.join(profile,'library.json'),JSON.stringify({lang:'zh',closeToTray:false}));
  const exe = writePe(file('Game.exe'),{bitness:64,text:'D3D12CreateDevice',size:131072});
  writePe(file('nvngx_dlss.dll'),{bitness:64,version:[2,3,0,0]});
  fs.writeFileSync(file('ReShade.ini'),'[ADDON]\r\nDisabledAddons=first,first-tools,second.addon64,disabled.addon64\r\n');
  const originals = new Map(fs.readdirSync(game).map(name=>[name,fs.readFileSync(file(name))]));
  const unchanged = () => {
    for (const [name,bytes] of originals) assert.deepEqual(fs.readFileSync(file(name)),bytes,name);
  };
  const makeAddon = name => writePe(path.join(tmp,'测试插件',name),{text:'QA plugin '+name});
  const active = ['first.addon64','second.addon64',CONSUMER.file].map(makeAddon);
  const disabled = makeAddon('disabled.addon64');
  await run(async page=>{
    const call = (name,...args)=>page.evaluate(({name,args})=>window.lab[name](...args),{name,args});
    const install = token => call('install',game,exe,'native','d3d12',token);
    assert.equal(await call('addGameByPath',game),game);
    for (const source of [disabled,...active]) {
      assert.equal(await call('addonSave',{path:source,name:path.basename(source)}),true);
      if (source!==disabled) ok(await call('addonToggle',source,true));
    }
    const addons = (await call('addons')).filter(addon=>addon.custom);
    assert.equal(addons.filter(addon=>addon.active).length,3);
    assert.equal(addons.find(addon=>addon.file===CONSUMER.file)?.replaces,true);
    const missing = await install();
    assert.equal(missing.code,'errRuntimeComponents',describe(missing));
    assert.ok(missing.dependencies.includes('runtime:nr-3108'));
    assert.ok(!fs.existsSync(file('_DLSS5_Backup')));
    unchanged();
    await seed(profile,missing.dependencies);
    ok(await call('componentPrepare',missing.dependencies));
    unchanged();
    console.log('Verified offline runtime preparation for',missing.dependencies.length,'packs.');
    const planned = await install();
    assert.ok(planned.preview?.token,describe(planned));
    assert.ok(!fs.existsSync(file('_DLSS5_Backup')));
    const files = planned.preview.rows.map(row=>row.rel);
    for (const source of active) assert.ok(files.includes(path.basename(source)),path.basename(source));
    assert.ok(!files.includes(path.basename(disabled)));
    unchanged();
    writePe(exe,{bitness:32,text:'D3D12CreateDevice',size:131072});
    const changed = await install(planned.preview.token);
    assert.equal(changed.code,'errSelectedRouteUnavailable',describe(changed));
    assert.ok(!fs.existsSync(file('_DLSS5_Backup')));
    fs.writeFileSync(exe,originals.get('Game.exe'));
    unchanged();
    const fresh = await install();
    assert.ok(fresh.preview?.token,describe(fresh));
    ok(await install(fresh.preview.token));
    assert.ok(fs.existsSync(file('nvngx_dlssnr.dll')));
    for (const source of active) assert.equal(await hash(file(path.basename(source))),await hash(source));
    assert.match(fs.readFileSync(file('ReShade.ini'),'utf8'),/^DisabledAddons=first-tools,disabled\.addon64$/m);
    assert.ok(!fs.existsSync(file(path.basename(disabled))));
    console.log('Native install rechecked the executable and applied custom add-ons and model.');
  },profile);
  await run(async page=>{
    const restore = token => page.evaluate(({game,token})=>window.lab.restoreGame(game,token),{game,token});
    const planned = await restore();
    assert.ok(planned.preview?.token,describe(planned));
    ok(await restore(planned.preview.token));
    unchanged();
    for (const source of active) {
      assert.ok(!fs.existsSync(file(path.basename(source))));
      assert.ok(fs.existsSync(source));
    }
    assert.ok(!fs.existsSync(file('nvngx_dlssnr.dll')));
    console.log('After restart, restore recovered the original DLL and INI and removed managed additions.');
    // The 32-bit Feeder owns a private 64-bit host. Exercise the desktop
    // route chooser and verify that restore removes that host but preserves
    // the game's configuration, preset and executable byte-for-byte.
    const call=(name,...args)=>page.evaluate(({name,args})=>window.lab[name](...args),{name,args});
    for(const source of active)ok(await call('addonToggle',source,false));
    const root32=path.join(tmp,'旧游戏 32 位');
    const bin=path.join(root32,'Bin');
    const exe32=writePe(path.join(bin,'Example.exe'),{bitness:32,text:'D3D11CreateDevice',size:131072});
    const preset=path.join(bin,'Original.ini');
    fs.writeFileSync(preset,'[User]\r\nOriginal=1\r\n');
    fs.writeFileSync(path.join(bin,'ReShade.ini'),'[GENERAL]\r\nPresetPath=.\\Original.ini\r\n');
    const before=new Map(fs.readdirSync(bin).map(name=>[name,fs.readFileSync(path.join(bin,name))]));
    const pristine=()=>{
      assert.deepEqual(fs.readdirSync(bin).sort(),[...before.keys()].sort());
      for(const [name,data] of before)assert.deepEqual(fs.readFileSync(path.join(bin,name)),data,name);
    };
    assert.equal(await call('addGameByPath',root32),root32);
    const details=await call('details',root32);
    const choice=details.exes?.find(row=>row.path===exe32);
    assert.ok(choice?.routes?.includes('feeder'),describe(details.exes));
    assert.equal(choice.bitness,32);
    const install32=token=>call('install',root32,exe32,'feeder',choice.api,token);
    let plan=await install32();
    if(plan.code==='errRuntimeComponents'){
      await seed(profile,plan.dependencies);
      ok(await call('componentPrepare',plan.dependencies));
      plan=await install32();
    }
    assert.ok(plan.preview?.token,describe(plan));
    pristine();
    ok(await install32(plan.preview.token));
    const host=path.join(bin,'host64');
    assert.ok(fs.existsSync(path.join(host,'dlss5-feed-host64.exe')));
    assert.ok(fs.existsSync(path.join(host,'nvngx_dlssnr.dll')));
    assert.ok(!fs.existsSync(path.join(bin,'nvngx_dlssnr.dll')));
    assert.equal(await hash(path.join(bin,'dlss5-feed.addon32')),
      await hash(path.join(process.env.NEURALFRAME_TEST_PAYLOAD_DIR,'enhanced/feeder-1.19.0/dlss5-feed.addon32')));
    const undo=await call('restoreGame',root32);
    assert.ok(undo.preview?.token,describe(undo));
    ok(await call('restoreGame',root32,undo.preview.token));
    pristine();
    unchanged();
    console.log('32-bit Feeder installation and restore removed the private host and preserved the game.');
  },profile);
};
