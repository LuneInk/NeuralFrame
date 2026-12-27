'use strict';

// Only a proxy written by this installation beside this EXE is eligible.
// The file ID and both timestamps survive a rename. A separate backup can
// have the same name pattern, contents and mtime, but not the same identity.
const path = require('node:path');
const { fs, active } = require('./preview-fs');
const journal = require('./file-journal');

const proxy = /^(?:dxgi|d3d(?:9|10|11|12)|dinput8|version|winmm|winhttp|wininet|dsound|dbghelp|opengl32|xinput(?:1_[1-4]|9_1_0|uap))\.dll$/i;
const renoEntry = /^(?:dxgi|version|winmm|dinput8|d3d11|d3d12)\.dll(?:\.mfgunlock-(?:old|removed|tmp))?$/i;
const key = rel => process.platform === 'win32' ? path.normalize(rel).toLowerCase() : path.normalize(rel);

function stamp(file) {
  const stat = fs.lstatSync(file, { bigint:true });
  if (!stat.isFile() || stat.isSymbolicLink() || stat.nlink !== 1n || !stat.ino ||
      !stat.birthtimeNs || !stat.mtimeNs || stat.size <= 0n || stat.size > 128n * 1024n * 1024n) return null;
  return [stat.dev, stat.ino, stat.size, stat.birthtimeNs, stat.mtimeNs].join('/');
}
function isEntry(manifest, rel) {
  return proxy.test(path.basename(rel)) && typeof manifest.game?.exe === 'string' &&
    key(path.dirname(rel)) === key(path.dirname(manifest.game.exe)) &&
    manifest.added.some(name => key(name) === key(rel)) &&
    !manifest.replaced.some(item => key(item.rel) === key(rel));
}

function record(gameDir, manifest, rel, sha256) {
  if (active() || !isEntry(manifest, rel)) return;
  const identity = stamp(journal.safePath(gameDir, rel));
  if (identity) (manifest.entryReceipts ||= {})[key(rel)] = { identity, sha256 };
}

function numbered(name, original) {
  if (!name.toLowerCase().startsWith(original.toLowerCase() + '.')) return false;
  const suffix = name.slice(original.length + 1);
  if (!/^\d{7,10}$/.test(suffix) || Number(suffix) > 0xffffffff) return false;
  if (/^(19|20)\d{6}$/.test(suffix)) {
    const date = new Date(Date.UTC(+suffix.slice(0, 4), +suffix.slice(4, 6) - 1, +suffix.slice(6)));
    if (date.toISOString().slice(0, 10).replaceAll('-', '') === suffix) return false;
  }
  return true;
}

function discover(gameDir, manifest, rel) {
  const receipt = manifest.entryReceipts?.[key(rel)];
  if (!receipt?.identity || !isEntry(manifest, rel) ||
      require('./journal-recovery').knownInstalledHash(manifest, rel) !== receipt.sha256) return null;
  const original = journal.safePath(gameDir, rel);
  if (fs.existsSync(original) || !fs.existsSync(path.dirname(original))) return null;
  const dir = path.dirname(original);
  const names = fs.readdirSync(dir);
  let matches = names.filter(name => numbered(name, path.basename(rel)));
  // Only the standalone panel can change its own proxy name. Never adopt
  // another loader, even one with the exact same DLL bytes.
  if (!matches.length && manifest.route === 'mfg-renodx-standalone') {
    matches = names.filter(name => renoEntry.test(name) && !manifest.added.some(item =>
      key(item) === key(path.join(path.dirname(rel), name))));
  }
  if (!matches.length) return null;
  const candidate = path.join(path.dirname(rel), matches[0]);
  try {
    if (matches.length === 1 && stamp(journal.safePath(gameDir, candidate)) === receipt.identity &&
        !manifest.replaced.some(item => key(item.rel) === key(candidate))) {
      return { original:rel, rel:candidate, sha256:receipt.sha256 };
    }
  } catch (error) {
    if (error.code !== 'errUnsafeTarget' && error.code !== 'ENOENT') throw error;
  }
  active()?.notices.add('无法确认改名入口的归属，将保留相关文件：' + rel);
  return null;
}

async function plan(gameDir, manifest) {
  const items = [];
  if (!manifest.entryReceipts) return items;
  for (const rel of new Set(manifest.added)) {
    const found = discover(gameDir, manifest, rel);
    if (!found) continue;
    const file = journal.safePath(gameDir, found.rel);
    if (await require('./component-deploy').digest(file) !== found.sha256) {
      active()?.notices.add('改名后的入口内容已变化，将保留文件：' + found.rel);
      continue;
    }
    active()?.notices.add('将清理已确认的改名入口：' + found.rel);
    items.push(found);
  }
  return items;
}

async function remove(gameDir, manifest, item) {
  const target = journal.safePath(gameDir, item.rel);
  await journal.capture(gameDir, target, undefined, {deferWrite:true});
  const hash = await require('./component-deploy').digest(target);
  if (hash !== item.sha256 || discover(gameDir, manifest, item.original)?.rel !== item.rel)
    throw Object.assign(new Error('改名入口在还原期间发生变化，请重新预览：' + item.rel), {code:'errPreviewChanged'});
  await journal.guardedUnlink(gameDir, target);
}

module.exports = {record, plan, remove};
