'use strict';

// This is the original JS writer / reader used by the cross-runtime tests.
// Only operate inside the marked, disposable fixture created by the caller.
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const crypto = require('node:crypto');
const assert = require('node:assert/strict');
const {writePe} = require('../../fixtures/pe');
const {pathKey} = require('../../../src/core/path-key');
const {readGamePreference, writeGamePreference} = require('../../../src/core/game-api');
const {ComponentReview} = require('../../../src/core/component-review');
const {ComponentLibrary} = require('../../../src/core/component-library');
const {HistoryStore, knownFolders, fromManifests} = require('../../../src/core/history');
const {deploymentLocations, deploymentCandidates} = require('../../../src/core/reset-deployments');
const {createOverlayLibrary} = require('../../../src/overlays');
const {hasBackup} = require('../../../src/core/game-menu');
const journal = require('../../../src/core/file-journal');
const scanCache = require('../../../src/core/scan-cache');
const core = require('../../../src/core/apply');
const backends = require('../../../src/core/backend-manager');

function fixture(root) {
  assert.equal(pathKey(path.dirname(root)), pathKey(os.tmpdir()));
  assert.match(path.basename(root), /^nf-disk-format-[\w-]+$/);
  assert.equal(pathKey(root), pathKey(fs.realpathSync(root)));
  assert.equal(fs.readFileSync(path.join(root, 'test-only.txt'), 'utf8'), 'NeuralFrame parity fixture');
  const profile = path.join(root, 'Profile');
  const game = path.join(root, '测试 Game');
  const exe = path.join(game, 'Bin', 'Example.exe');
  const original = path.join(game, 'Bin', 'known.dll');
  const added = path.join(game, 'Bin', 'extra', 'managed.ini');
  const builtin = path.join(root, 'panel.addon64');
  const cache = path.join(profile, 'inspection-symbols-v1.json');
  const settings = path.join(profile, 'library.json');
  const history = new HistoryStore(path.join(profile, 'history.jsonl'));
  const components = new ComponentLibrary(profile);
  const review = new ComponentReview(profile);
  const overlays = createOverlayLibrary(path.join(profile, 'overlay-library'), builtin);
  const key = crypto.createHash('sha1').update(pathKey(game)).digest('hex').slice(0,16);
  return {root,profile,game,exe,original,added,builtin,cache,settings,history,components,review,overlays,key};
}

async function seed(f) {
  const {root,profile,game,exe,original,builtin,cache,settings,components,key} = f;
  fs.mkdirSync(profile, {recursive:true});
  writePe(exe, {text:'D3D12CreateDevice'});
  writePe(builtin, {text:'offline overlay fixture'});
  fs.writeFileSync(original, 'original-原件');
  const poster = path.join(profile, 'posters', key + '.png');
  fs.mkdirSync(path.dirname(poster), {recursive:true});
  fs.writeFileSync(poster, Buffer.from([137,80,78,71,13,10,26,10]));
  const state = {
    folders:[],hidden:[],manual:[game],excludedRoots:[],favorites:[game],
    scans:{[key]:{dir:game,ok:true,rules:12,exe:path.relative(game,exe),api:'DirectX 12',scannedAt:1700000000000}},
    posters:{[key]:poster},art:{[key]:{sourceIdentity:'name:测试 game',rules:5,hero:require('node:url').pathToFileURL(poster).href}},
    apiOverrides:{},reshadeProxy:{},optiscalerVersion:{},
    addon:builtin,addonFiles:[builtin],recents:[{dir:game,at:1700000000000}],
    futureExtension:{retainMe:['one',2]},theme:'dark',lang:'zh-CN'
  };
  writeGamePreference(state.apiOverrides, game, exe, 'd3d11', 'auto');
  writeGamePreference(state.reshadeProxy, game, exe, 'd3d11', 'dxgi');
  writeGamePreference(state.optiscalerVersion, game, null, '0.7.7', null);
  await journal.atomicJson(settings, state);
  components.savePolicies(game, {'dlss-sr':{mode:'latest'},'dlss-nr':{mode:'pinned',packageId:'f'.repeat(64)}});
  scanCache.configure(cache);
  const scanned = await require('../../../src/core/scan').scanGame(game);
  await scanCache.flush();
  return {key,api:scanned.chosen?.apiLabel,profile:components.profile(game),paths:{root,profile,game,exe,original,settings}};
}

async function reviewed(f, kind, work) {
  const request = kind === 'restore' ? {kind} : {kind,requestedRoute:'native'};
  const {preview} = await f.review.run(f.game, request, work);
  assert.deepEqual(preview.conflicts, []);
  const result = await f.review.run(f.game, request, work, preview.token);
  assert.equal(result.ok, true, JSON.stringify(result));
  return preview.rows.filter(row => row.scope === 'game' && row.action !== 'keep').map(row => [row.rel,row.action]);
}

async function install(f, interrupted = false) {
  const {game,exe,original,added,history} = f;
  const work = () => journal.transaction(game, async () => {
    const manifest = core.beginManifest(game, exe, 'dxgi');
    manifest.route = 'native';
    manifest.hardwareProfile = 'rtx40_desktop';
    await core.writeTracked(manifest, game, original, 'deployed-新版本', {kind:'runtime',oldVersion:'1.0.0.0',newVersion:'2.0.0.0'});
    await core.writeTracked(manifest, game, added, 'managed', {kind:'config'});
    if (interrupted) process.exit(73); // durable journal, no JS finally/rollback
    return {ok:true, inventoryManifest:manifest};
  });
  if (interrupted) return work();
  const changes = await reviewed(f, 'install', work);
  const manifest = backends.readManifest(game);
  history.record(game,manifest,'install','测试 Game');
  return {changes,manifest};
}

function inspect(f) {
  const {profile,game,exe,history,components,review,overlays,settings} = f;
  const state = JSON.parse(fs.readFileSync(settings,'utf8'));
  const folders = knownFolders(state);
  const reports = history.read(error => {throw error;}).rows;
  const known = deploymentLocations(profile, folders, reports);
  return {
    settings:state,
    api:readGamePreference(state.apiOverrides,game,exe),
    proxy:readGamePreference(state.reshadeProxy,game,exe),
    version:readGamePreference(state.optiscalerVersion,game,null),
    history:reports,imports:fromManifests(folders),folders,
    profile:components.profile(game),review:review.read(game),manifest:backends.readManifest(game),
    backup:hasBackup(game,{reportReadErrors:true}),
    tracked:[...known.values()].filter(row=>row.deployed).map(row=>row.dir),
    overlays:overlays.installedRecords(),candidates:deploymentCandidates(known,overlays.installedRecords())
  };
}

async function restore(f) {
  const {game,profile,components,history} = f;
  let receipt;
  const changes = await reviewed(f,'restore',async () => {
    const ok = await backends.restore(game,()=>{},manifest=>{receipt=manifest}, {userDataDir:profile});
    return {ok,inventoryManifest:receipt};
  });
  await components.clearSelection(game);
  history.record(game,receipt,receipt?'restore':'recovery','测试 Game');
  return {changes,...inspect(f)};
}

async function run(mode, root) {
  const f = fixture(root);
  switch (mode) {
    case 'seed': return seed(f);
    case 'deploy': return install(f);
    case 'interrupted': return install(f, true);
    case 'inspect': return inspect(f);
    case 'restore': return restore(f);
    case 'overlay-install': return f.overlays.install('builtin',f.exe);
    case 'overlay-remove': {
      const [entry] = f.overlays.installedRecords();
      f.overlays.uninstall(entry.id);
      return f.overlays.installedRecords();
    }
    case 'clear': f.history.clear(); return f.history.list(knownFolders({manual:[f.game]}));
    case 'cache-seed': {
      const packages = [];
      for (const n of [1,2,3]) {
        const file = path.join(root, 'source',String(n),'nvngx_dlss.dll');
        writePe(file, {text:'nvngx_dlss.pdb',version:[3,1,n,0]});
        packages.push(await f.components.importPackage({component:'dlss-sr',files:{'nvngx_dlss.dll':file},
          version:'3.1.' + n, source:'fixture', archiveSha256: String(n).repeat(64)}));
      }
      const m=backends.readManifest(f.game);
      m.componentSelection={'dlss-sr':packages[0].id};
      m.componentHistory=[{previousInstalledSelection:{'dlss-sr':packages[1].id},files:[]}];
      await core.saveActiveManifest(f.game,m);
      return packages;
    }
    case 'cache-probe': {
      const {RuntimePayload}=require('../../../src/core/runtime-payload');
      const {cacheProtections}=require('../../../src/core/component-version-removal');
      const locations = deploymentLocations(f.profile, [], f.history.read().rows);
      const gameDirs = [...locations.values()].filter(row=>row.deployed).map(row=>row.dir);
      const reasons = await cacheProtections(f.components, new RuntimePayload(f.profile), {gameDirs});
      for (const pkg of f.components.catalog().packages) await f.components.verify(pkg);
      return f.components.cacheInfo(gameDirs,undefined,reasons);
    }
    case 'rescan': {
      scanCache.configure(f.cache);
      const scan = await require('../../../src/core/scan').scanGame(f.game);
      await scanCache.flush();
      return {api:scan.chosen?.apiLabel,records:JSON.parse(fs.readFileSync(f.cache,'utf8')).entries.length};
    }
    default: throw Error('Unknown fixture mode.');
  }
}

if (require.main === module) {
  assert.notEqual(process.env.NEURALFRAME_USE_RUST, '1', 'Reference fixture must use the JS implementation');
  run(process.argv[2], process.argv[3]).then(value=>process.stdout.write(JSON.stringify(value))).catch(error=>{
    console.error(error.stack || error);
    process.exitCode = 1;
  });
}
module.exports = {fixture,run};
