'use strict';

const path = require('node:path');
const {fs} = require('./preview-fs');
const journal = require('./file-journal');
const {getIni} = require('./feeder-config');
const {pluginSupplementPlan,supportsPluginSupplement} = require('../shared/game-version-policy');
const {sceneFeedGpuPlan} = require('../shared/install-routes');

const folder = 'OptiScaler/plugins/MFGUnlock-Streamline';
const locations = [folder, 'OptiScaler/MFGUnlock-Streamline', 'MFGUnlock-Streamline'];
const fail = message => Object.assign(new Error(message), {code:'errGraphicsRoute'});
const conflict = () => fail('检测到其他 MFG 补件或目录不完整，已保留现有文件。请先核对三个补件位置。');
const receiptIssue = () => fail('MFG 补件与安装记录不符，已保留现有文件。');
const validPlan = plan => plan === 'fg' || plan === 'fg-sr';
const join = (dir, name) => dir + '/' + name;

function resolvePlan(version, target, gpuName, nvidiaPresent) {
  const gpu = sceneFeedGpuPlan({name:gpuName,nvidiaPresent}, {vulkan:target?.api === 'vulkan',hosted:true});
  return pluginSupplementPlan(version, target, gpu.vendor === 'nvidia');
}

// The SDK pins are shared with RenoDX. Neither OptiScaler/streamline (host
// output) nor RTXMFG-Streamline (scene input) can satisfy the plugin's ABI.
function assets(plan) {
  if (!validPlan(plan)) throw receiptIssue();
  const privateSr = plan === 'fg-sr';
  return require('./renodx-mfg').companionFiles({privateFg:true,privateSr})
    .filter(entry => privateSr || path.basename(entry.name) !== 'NVIDIA-LICENSE.txt')
    .map(({name,pack,item,source,sha256}) => ({
      name:path.basename(name), pack, source, item:item || {size:48878,sha256},
    }));
}

function requiredPacks(version, target, config) {
  if (!config.graphics?.supplementFg) return [];
  const plan = resolvePlan(version,target,config.gpuName,config.nvidiaPresent);
  if (!validPlan(plan)) return [];
  // Validate in deploy, under the transaction lock. An occupied folder
  // (including an empty one) is never an invitation to repair or take over.
  if (target?.path && locations.some(dir => fs.existsSync(journal.safePath(path.dirname(target.path),dir)))) return [];
  return [...new Set(assets(plan).map(entry => entry.pack?.id).filter(Boolean))];
}

function verifiedFiles(local, dir, plan, manual, matches, cached = false) {
  if (!locations.includes(dir) || !validPlan(plan)) return false;
  return assets(plan).every(({name,item}) => (manual && !name.endsWith('.dll')) ||
    matches(local(join(dir,name)),item,cached));
}

// A manual folder is never part of the removal list. Refuse a partial or
// relocated receipt, even if found on an otherwise healthy installation.
function checkReceipt(gameDir, manifest) {
  const old = manifest.graphicsRoute;
  const dir = path.dirname(journal.safePath(gameDir,manifest.game.exe));
  const rel = name => path.relative(gameDir, path.join(dir,name));
  const expected = new Map();
  if (old.supplementFg) {
    if (!validPlan(old.supplementPlan) || !supportsPluginSupplement(old.providerVersion,manifest.game.api)) throw receiptIssue();
    if (old.supplementManual) {
      if (!locations.includes(old.supplementManual)) throw receiptIssue();
    } else for (const {name,item} of assets(old.supplementPlan)) {
      const file = rel(join(folder,name));
      if (old.files[file] !== item.sha256 || !manifest.added?.includes(file)) throw receiptIssue();
      expected.set(file,item.sha256);
    }
  } else if (old.supplementManual || old.supplementPlan) throw receiptIssue();
  const prefixes = locations.map(name => rel(name).toLowerCase() + path.sep);
  const reserved = key => prefixes.some(prefix => path.normalize(key).toLowerCase().startsWith(prefix));
  for (const key of [...Object.keys(old.files), ...(manifest.added || [])]) {
    if (reserved(key) && !expected.has(key)) throw receiptIssue();
  }
  if (manifest.replaced?.some(item => reserved(item.rel))) throw receiptIssue();
}

function planSupplement({version,target,gpuName,nvidiaPresent,managed,graphics,old,local,matches}) {
  const requested = graphics.supplementFg ?? old?.supplementFg ?? false;
  const previous = old?.supplementFg && !old.supplementManual && old.supplementPlan;
  const plan = requested && resolvePlan(version,target,gpuName,nvidiaPresent);
  if (!requested || plan === 'native') return {record:{},retire:previous};
  if (!managed) throw fail('仅使用配套宿主时可安装 MFG 补件。');
  if (!validPlan(plan)) throw fail('MFG 补件需要 RTX 显卡和 1.8.0 或 1.8.1 插件。Vulkan 仅支持 1.8.1。');
  const occupied = locations.filter(name => fs.existsSync(local(name)));
  const [dir] = occupied;
  const manual = !previous && !!dir;
  if (previous && (previous !== plan || dir !== folder)) throw receiptIssue();
  if (old?.supplementManual && old.supplementManual !== dir) throw conflict();
  if (dir && (occupied.length !== 1 || !fs.statSync(local(dir)).isDirectory() ||
      !verifiedFiles(local,dir,plan,manual,matches))) throw conflict();
  return {
    record:{supplementFg:true,supplementPlan:plan,...(manual && {supplementManual:dir})},
    install:!dir && plan,
  };
}

function enqueue(supplement, {local,checkedSource,add,matches}) {
  if (!supplement.install) return;
  if (locations.some(name => fs.existsSync(local(name)))) throw conflict();
  for (const {name,item,source,pack} of assets(supplement.install)) {
    const dest = local(join(folder,name));
    if (fs.existsSync(dest)) throw conflict();
    if (source && !matches(source,item,false)) throw fail('MFG 补件的许可文件校验失败。');
    add(dest,item,source || checkedSource(pack,item));
  }
}

async function retire(supplement, {gameDir,local,manifest,retireAdded}) {
  if (!supplement.retire) return;
  for (const {name,item} of assets(supplement.retire))
    await retireAdded(local(join(folder,name)),item.sha256);
  const dest = local(folder), rel = path.relative(gameDir,dest);
  if (manifest.addedDirs?.includes(rel)) {
    await journal.removeEmptyDirectory(gameDir,dest);
    manifest.addedDirs = manifest.addedDirs.filter(key => key !== rel);
  }
}

function present(record,local,matches,cached = true) {
  if (!record?.supplementFg) return true;
  const dir = record.supplementManual || folder;
  return locations.every(name => fs.existsSync(local(name)) === (name === dir)) &&
    verifiedFiles(local,dir,record.supplementPlan,!!record.supplementManual,matches,cached);
}

function menuDefaults({text,bilingualHost,supplement,old,locale}) {
  const fields = [];
  if (bilingualHost && getIni(text,'Overlay','Language') === null) {
    const language = locale || Intl.DateTimeFormat().resolvedOptions().locale;
    fields.push(['Overlay','Language',/^zh\b/i.test(language) ? 'zh-CN' : 'en']);
  }
  const {record} = supplement;
  if (record.supplementFg) {
    const dir = record.supplementManual || folder;
    // A preference is compared as text only. Never resolve a path supplied by
    // a preset, receipt or INI into an arbitrary local or network location.
    const current = getIni(text,'SceneFeed','StreamlinePath');
    if (current && current.replace(/\\/g,'/').replace(/^(?:\.\/)+/,'').replace(/\/+$/,'').toLowerCase() !== dir.toLowerCase())
      throw fail('游戏菜单已指定其他 Streamline 路径，请先核对原设置。');
    if (!current) fields.push(['SceneFeed','StreamlinePath',dir]);
    if (supplement.install) {
      fields.push(['SceneFeed','Enabled','1']);
      if (supplement.install === 'fg-sr') fields.push(['SceneFeed','DriverFiles','0']);
    }
  } else if (old?.supplementFg) {
    // Retire only untouched defaults. The menu writer checks the receipt.
    for (const key of ['StreamlinePath','Enabled','DriverFiles']) fields.push(['SceneFeed',key,null]);
  }
  return fields;
}

module.exports = {requiredPacks,checkReceipt,planSupplement,enqueue,retire,present,menuDefaults};
