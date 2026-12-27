'use strict';

const path = require('node:path');
const { route, legacyPack } = require('../shared/renodx-mfg');
const {packs} = require('./runtime-catalog.json');
function build(id) {
  const pack = packs.find(p => p.id === id);
  const asset = pack.files[0];
  return Object.freeze({component:pack.component, version:pack.version, relPath:asset.path, id, contentId:pack.contentId,
    fileName:path.basename(asset.path), size:asset.size, sha256:asset.sha256, provider:'mfg-standalone'});
}
const standalone = build(route);
const legacy = build(legacyPack);
const standalones = Object.freeze([standalone,legacy]);
const addon = Object.freeze({component:'mfg-renodx',version:'2.0.0',fileName:'renodx-mfgunlock.addon64',
  size:15989760, sha256:'c3648986e6865aa07ff9ab94d3a3deb8bd98bb8e7869faf131f39e36204bdc0f',
  provider:'mfg', name:'RenoDX MFG Unlock 2.0.0 · ReShade'});
const notice = Object.freeze({path:path.resolve(__dirname,'../../assets/licenses/MFGUnlock-2.1.1-NOTICES.txt'),
  sha256:'d2d86e6ba0ebaca1dc21d452f845badd26762127d6c5b67eb3dbb76a2fab886c'});
const legacyNotice = Object.freeze({path:path.resolve(__dirname,'../../assets/licenses/MFGUnlock-NOTICES.txt'),
  sha256:'8e954d5e6adbba26a8b04a149873c2abd7f3872f12be0ee6c7b6e008615d5ba0'});
const addonNotice = Object.freeze({path:path.resolve(__dirname,'../../assets/licenses/MFGAdaUnlock-RenoDx-LICENSE.txt'),
  sha256:'4ce922ecb6aa4b60d24f63f6241f0436e960a00989d71c68e2eb81ecc3d718fd'});

// The add-on and the standalone entry are two distinct upstream release
// assets, even for the same version and repository.
function matches(pkg, build) {
  if (!pkg || !build || pkg.component !== build.component) return false;
  if (pkg.provider && (pkg.provider !== build.provider || pkg.tag !== build.version ||
      pkg.url !== 'https://github.com/mavismmg/MFGAdaUnlock-RenoDx/releases/download/' + build.version + '/' + build.fileName)) return false;
  if (pkg.trustedAdapter && build.id && pkg.id === build.id && pkg.contentId === build.contentId &&
      pkg.files?.length === 1 && pkg.files[0].path === build.relPath)
    return pkg.files[0].sha256 === build.sha256 && pkg.files[0].size === build.size;
  const file = pkg.files ? pkg.files.length === 1 && pkg.files[0] : {...pkg, rel:pkg.name};
  return file && file.rel?.toLowerCase() === build.fileName && file.sha256 === build.sha256 &&
    file.size === build.size && (file.bitness === undefined || file.bitness === 64);
}

function forPackage(pkg) {
  return standalones.find(build => matches(pkg,build));
}
function forRecord(record) {
  return standalones.find(build => record?.providerSha256 === build.sha256 &&
    (!record.providerVersion || record.providerVersion === build.version));
}

function isStandalone(file, cached = true, expected) {
  const {fs, active} = require('./preview-fs');
  if (!fs.existsSync(file)) return false;
  const stat = fs.lstatSync(file);
  return stat.isFile() && (expected ? [expected] : standalones).some(build => stat.size === build.size &&
    require('./xemfg-optiscaler').matches(file, build, cached && !active()));
}

function assertNoStandalone(exePath) {
  const dir = path.dirname(exePath);
  for (const name of require('../shared/renodx-mfg').choices.entry.slice(1)) {
    const file = path.join(dir,name);
    if (isStandalone(file,false)) throw Object.assign(
      new Error('检测到 RenoDX MFG Unlock 独立版入口，请先在原工具中卸载：' + name), {code:'errLoaderConflict'});
  }
}

module.exports = {standalone, legacy, standalones, addon, notice, legacyNotice, addonNotice, matches,
  forPackage, forRecord, isStandalone, assertNoStandalone};
