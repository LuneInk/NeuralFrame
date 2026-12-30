'use strict';
// A release label never grants installation support. These fingerprints refer
// to upstream originals whose configuration contracts have been reviewed.
const fs = require('node:fs');
const path = require('node:path');
const pe = require('./pe');
const ENGINES = Object.freeze(require('./engine-builds.json'));
const NOTICE = ENGINES.encore.notice;
for (const engine of Object.values(ENGINES)) {
  Object.freeze(engine.notice);
  Object.freeze(engine.versions);
  Object.freeze(engine);
}
for (const engine of Object.values(ENGINES)) for (const version of engine.versions) {
  Object.freeze(version.capabilities); Object.freeze(version);
}
const fail = message => Object.assign(new Error(message), {code:'errComponentLibrary'});
function info(component, version) {
  return version ? {...version, component, verified:true, compatible:true,
    label:version.recommended ? '推荐版本 · 游戏页可选' : '已验证 · 游戏页可选',
    reason:version.autoVerified ? '已核验此补丁的文件、配置和配套依赖，可在对应游戏路线中选择。' : '文件指纹与已适配原版一致；由游戏安装路线应用。', capabilities:{...version.capabilities}}
    : {component, verified:false, compatible:false, recommended:false, capabilities:{},
      label:'未验证', reason:'此文件指纹尚未验证配置协议和加载链；可下载保留，暂不能应用。'};
}
function identify(component, sha256, root, snapshot) {
  return info(component, ENGINES[component]?.versions.find(v=>v.sha256===sha256) ||
    (sha256 && (snapshot || require('./component-patches').index(root)).engines.get(component+'/'+sha256)));
}
function recommended(component) {
  return info(component, ENGINES[component]?.versions.find(v=>v.recommended));
}
// The offline reviewer must compare against the same exact builds as the app.
// Local auto-verification records do not change the shipped baseline.
function reviewedVersions(component) {
  return ENGINES[component]?.versions.slice() || [];
}
function byVersion(component, version, sha256, root) {
  if (sha256) {
    const exact=identify(component,sha256,root);
    return exact.version===version ? exact : undefined;
  }
  return ENGINES[component]?.versions.find(v=>v.version===version);
}
function describe(component, pkg = {}, root,snapshot) {
  const engine = ENGINES[component];
  if (!engine || pkg.component && pkg.component !== component) return info(component);
  // Once actual file fingerprints exist, an archive association cannot hide a
  // different or damaged DLL. Archive identity is only a pre-download hint.
  if (Array.isArray(pkg.files)) {
    const files = pkg.files.filter(f=>path.basename(f.rel || f.path || '').toLowerCase()===engine.name.toLowerCase());
    if (files.length !== 1 || files[0].bitness && files[0].bitness !== 64) return info(component);
    const known = identify(component,files[0].sha256,root,snapshot);
    const version = known.compatible && (files[0].size == null || known.size===files[0].size) ? known : null;
    const notice = version?.notice || engine.notice;
    if (version && notice && pkg.files.some(f=>path.basename(f.rel || f.path || '').toLowerCase()===notice.name.toLowerCase() &&
        (f.sha256 !== notice.sha256 || (f.size != null && f.size !== notice.size)))) {
      return {...info(component),version:version.version,noticeMismatch:true,label:'配套声明与引擎版本不符',
        reason:'请重新导入与引擎版本匹配的原版第三方声明。'};
    }
    if (component === 'mfg-universal' && version) {
      const companions = pkg.files.filter(f => /^RTXMFG-Streamline\//i.test(String(f.rel || f.path || '').replace(/\\/g, '/')));
      const expected = version.streamlineFiles || [];
      if (companions.length) {
        const mismatched = companions.some(f => {
          const norm = String(f.rel || f.path || '').replace(/\\/g, '/').toLowerCase();
          const match = expected.find(item => item.name.toLowerCase() === norm);
          return !match || f.sha256 !== match.sha256 || (f.size != null && f.size !== match.size);
        });
        if (mismatched) {
          return {...info(component),version:version.version,streamlineMismatch:true,label:'配套 Streamline 文件与引擎版本不符',
            reason:'请重新导入原版 MFGUnlocker 发布包中的 RTXMFG-Streamline 文件；旧版引擎不支持携带该目录。'};
        }
      }
      // Only mark RTX Streamline scene feed ready when every verified companion file
      // is actually stored in this local package. DLL-only packages remain valid for
      // WuWa, XeMFG, OptiScaler, and AMD/Intel scene feed.
      version.capabilities.sceneFeedStreamline = expected.length > 0 && expected.every(spec => {
        const found = pkg.files.find(f => String(f.rel || f.path || '').replace(/\\/g, '/').toLowerCase() === spec.name.toLowerCase());
        return Boolean(found && found.sha256 === spec.sha256 && (found.size == null || found.size === spec.size));
      });
    }
    return version || info(component);
  }
  const hash = pkg.archiveSha256 || pkg.sha256;
  const checks=require('./component-patches');
  const checked=hash && (snapshot || checks.index(root));
  const record=checked && (pkg.provider ? checks.releaseRecord(checked,pkg) : checked.archive.get(component+'/'+hash));
  const pinned=hash && engine.versions.find(v=>v.sha256===pkg.sha256 || v.archiveSha256===hash);
  if (pinned && pkg.provider && (pkg.tag?.replace(/^v/i,'')!==pinned.version ||
      (pkg.name?.match(/\d+\.\d+\.\d+/)?.[0] || pinned.version)!==pinned.version)) {
    return {...info(component,record?.engine),releaseMismatch:!record?.engine};
  }
  return info(component,pinned || record?.engine);
}
async function checkedFile(file, expected) {
  const {digest} = require('./component-library');
  const stat = await fs.promises.lstat(file);
  if (!stat.isFile() || stat.isSymbolicLink() || stat.size !== expected.size || await digest(file) !== expected.sha256)
    throw fail('引擎组件文件已变化，请重新下载：' + path.basename(file));
  return file;
}
function legacyEncoreNotice() {
  return checkedFile(path.resolve(__dirname,'../../assets/licenses/RTX-Encore-2.3-2.4-NOTICES.md'),NOTICE);
}
async function resolve({component, packageId, userDataDir, payloadDir} = {}) {
  const engine = ENGINES[component];
  if (!engine) throw fail('未知的引擎组件');
  const {ComponentLibrary, safe} = require('./component-library');
  let filePath, metadata, noticePath;
  if (packageId) {
    if (!userDataDir) throw fail('无法读取引擎组件库');
    const library = new ComponentLibrary(userDataDir), pkg = library.package(packageId);
    metadata = describe(component, pkg,userDataDir);
    if (pkg.component !== component) throw fail('所选包与目标组件不匹配，请重新选择。');
    if (!metadata.compatible) {
      if (metadata.noticeMismatch || metadata.streamlineMismatch) throw fail(metadata.reason);
      throw fail('所选引擎版本未验证，请选择推荐版本或其他已验证版本。');
    }
    await library.verify(pkg);
    const entry = pkg.files.find(f=>f.rel.toLowerCase()===engine.name.toLowerCase());
    if (!entry) throw fail('引擎组件路径不正确');
    filePath = safe(library.directory(pkg), entry.rel);
    const expected = metadata.notice || engine.notice;
    const notice = expected && pkg.files.find(f=>f.rel===expected.name);
    if (notice) noticePath = await checkedFile(safe(library.directory(pkg),notice.rel),expected);
  } else {
    metadata = recommended(component);
    const pack = require('./runtime-catalog.json').packs.find(p=>p.id===component);
    const file = pack?.files.find(f=>path.basename(f.path)===engine.name);
    if (!file || file.sha256 !== metadata.sha256) throw fail('推荐引擎组件清单不一致');
    if (!payloadDir) throw fail('缺少配套组件缓存目录');
    filePath = safe(payloadDir, file.path);
  }
  try {
    await checkedFile(filePath, metadata);
  } catch (error) {
    if (packageId) throw error;
    throw Object.assign(fail('请先准备推荐引擎组件。'), {code:'errRuntimeComponents', dependencies:['runtime:'+component]});
  }
  if (pe.getBitness(filePath) !== 64 || !pe.findMarkers(filePath,[engine.marker]).has(engine.marker))
    throw fail('引擎组件角色或架构不匹配：' + engine.name);
  const expectedNotice = metadata.notice || engine.notice;
  if (!noticePath && component === 'encore' && expectedNotice === NOTICE)
    noticePath = await legacyEncoreNotice();
  if (!noticePath && expectedNotice && payloadDir) {
    const pack = require('./runtime-catalog.json').packs.find(p=>p.id===(engine.noticePack || component));
    const file = pack?.files.find(f=>path.basename(f.path)===expectedNotice.name && f.sha256===expectedNotice.sha256);
    if (file) try { noticePath = await checkedFile(safe(payloadDir,file.path),expectedNotice); } catch { /* Caller prepares notices if needed. */ }
  }
  return {...metadata, filePath, packageId:packageId || null, noticePath};
}
async function xeMfgSelection(packageId,options) {
  if (!packageId) return null;
  const selected = await resolve({component:'mfg-universal',packageId,userDataDir:options.userDataDir,payloadDir:options.payloadDir});
  if (!selected.capabilities.xeMfgStreamline) throw fail('所选引擎版本不支持当前 XeMFG 路线。');
  return selected;
}
module.exports = {describe, identify, recommended, reviewedVersions, byVersion, resolve, legacyEncoreNotice, xeMfgSelection};
