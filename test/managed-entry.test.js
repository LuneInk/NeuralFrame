'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs'), os = require('node:os'), path = require('node:path');
const apply = require('../src/core/apply');
const journal = require('../src/core/file-journal');
const preview = require('../src/core/preview-fs');
const backend = require('../src/core/backend-manager');
const {writePe} = require('./fixtures/pe');

async function installed(t, name = 'dxgi.dll', route = 'native') {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'managed-entry-'));
  t.after(() => fs.rmSync(root,{force:true,recursive:true}));
  const dir = path.join(root,'Games','Test'), bin = path.join(dir,'bin');
  const exe = writePe(path.join(bin,'Game.exe'), {text:'D3D12CreateDevice'});
  const payload = writePe(path.join(root, 'entry.dll'));
  const entry = path.join(bin, name), rel = path.relative(dir, entry);
  const manifest = apply.beginManifest(dir, exe, 'dxgi');
  manifest.route = route;
  await journal.transaction(dir, async () => {
    await apply.copyTracked(manifest, dir, payload, entry, {expectedBefore:null, fixedSource:true});
    await apply.writeTracked(manifest, dir, path.join(bin,'other.ini'), 'setting', {expectedBefore:null});
    if (route !== 'native') manifest.graphicsRoute = {files:{[rel]:require('../src/core/runtime-components').digest(entry)}};
    await apply.saveActiveManifest(dir,manifest);
  });
  const moved = entry + '.12345678';
  fs.renameSync(entry, moved);
  return {dir,entry,moved,bin,manifest,payload,rel};
}

test('preview and real restore verify renamed entries across routes and never reactivate a proxy', async t => {
  for (const [name,route] of [['dxgi.dll','native'],['winmm.dll','mfg-scene-feed'],['version.dll','mfg-renodx-standalone']]) {
    const {dir,entry,moved} = await installed(t,name,route);
    const result = await preview.simulate(() => apply.restore(dir));
    assert.equal(result.state.entries.get(moved.toLowerCase()), null);
    assert.match([...result.state.notices].join(' '), /12345678/);
    assert.ok(fs.existsSync(moved));
    assert.ok(!fs.existsSync(entry));
    assert.equal(await apply.restore(dir), true);
    assert.ok(!fs.existsSync(moved) && !fs.existsSync(entry));
  }
});

test('a panel rename is removable only for the standalone receipt and one unchanged file', async t => {
  for (const [route,name,remove] of [
    ['mfg-renodx-standalone','winmm.dll',true],
    ['mfg-renodx-standalone','dxgi.dll.mfgunlock-removed',true],
    ['mfg-renodx-standalone','dxgi.dll.bak',false],
    ['native','winmm.dll',false],
  ]) {
    const {dir,bin,moved}=await installed(t,'dxgi.dll',route);
    const target=path.join(bin,name);
    fs.renameSync(moved,target);
    const bytes=fs.readFileSync(target);
    const dry=await preview.simulate(()=>backend.restore(dir));
    assert.equal(dry.state.entries.get(target.toLowerCase())===null,remove,name);
    assert.deepEqual(fs.readFileSync(target),bytes);
    await backend.restore(dir);
    assert.equal(!fs.existsSync(target),remove,name);
    if (!remove) assert.deepEqual(fs.readFileSync(target),bytes);
  }
});

test('cleanup preserves backups, ambiguous suffixes, copied or retimed DLLs and older manifests', async t => {
  for (const arrange of [
    ...['20261224','4294967296','1001','12345678.bak'].map(suffix => ({moved,entry}) => {
      fs.renameSync(moved,entry+'.'+suffix);
      return entry+'.'+suffix;
    }),
    ({moved}) => fs.utimesSync(moved,1,1),
    ({moved}) => fs.appendFileSync(moved,'changed'),
    ({moved,entry}) => fs.copyFileSync(moved,entry + '.207654321'),
    ({moved,entry}) => fs.copyFileSync(moved,entry),
    ({moved,entry}) => fs.linkSync(moved,entry+'.mine'),
    ({moved,payload}) => {fs.renameSync(moved,moved+'.original'); fs.copyFileSync(payload,moved);},
    ({dir,manifest}) => {delete manifest.entryReceipts;fs.writeFileSync(path.join(dir,'_DLSS5_Backup','manifest.json'),JSON.stringify(manifest));},
  ]) {
    const game = await installed(t);
    const kept = arrange(game) || game.moved;
    const bytes = fs.readFileSync(kept);
    assert.equal(await apply.restore(game.dir), true);
    assert.deepEqual(fs.readFileSync(kept), bytes, arrange.toString());
  }
});

test('a sharing violation keeps the receipt, restores other files and allows a later retry', async t => {
  const {dir,bin,moved} = await installed(t);
  const unlink = fs.promises.unlink;
  const lock = t.mock.method(fs.promises,'unlink',async file => {
    if (file === moved) throw Object.assign(new Error('in use'),{code:'EBUSY',path:file});
    return unlink(file);
  });
  await assert.rejects(apply.restore(dir),{code:'EBUSY'});
  lock.mock.restore();
  assert.equal(fs.readFileSync(path.join(bin,'other.ini'),'utf8'),'setting');
  assert.ok(backend.readManifest(dir).entryReceipts);
  assert.ok(fs.existsSync(moved));
  assert.equal(await apply.restore(dir),true);
  assert.equal(fs.existsSync(moved),false);
});

test('a late second candidate prevents deletion during journal capture', async t => {
  const {dir,entry,moved} = await installed(t);
  const capture = journal.capture;
  t.mock.method(journal,'capture',async (...args) => {
    await capture(...args);
    if (args[1] === moved) fs.copyFileSync(moved,entry+'.123456789');
  });
  await assert.rejects(apply.restore(dir), {code:'errPreviewChanged'});
  assert.ok(fs.existsSync(moved) && fs.existsSync(entry+'.123456789'));
  assert.ok(backend.readManifest(dir).entryReceipts);
});
