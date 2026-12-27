'use strict';

const path = require('node:path');
const {fs, active, filePurpose} = require('./preview-fs');
const journal = require('./file-journal');
const {digest} = require('./runtime-components');
const {packs} = require('./runtime-catalog.json');
const routes = require('../shared/install-routes');
const controls = require('../shared/renodx-mfg');
const config = require('./renodx-mfg-config');
const release = require('./renodx-mfg-release');
const {standalone} = release;
const privateFolder = 'MFGUnlock-Streamline';
const baseNotice = 'MFGUnlock-NOTICES.txt';
const modelName = 'nvngx_dlssnr.dll';
const fail = message => Object.assign(new Error(message), {code:'errGraphicsRoute'});
const conflict = name => fail('RenoDX 独立版与现有文件冲突，已保留原文件：' + name);
const reserved = require('./reserved-proxies');
const conflictingFiles = [
  'ReShade64.dll','ReShade64.asi','ReShade.asi','renodx-mfgunlock.addon64',
  'renodx-dlss.addon64','renodx-dlss5.addon64','dlss5-feed.addon64','dlss5-feed.cfg',
  'MFGUnlocker.asi','MFGUnlocker.dll','RTXMFG.dll','RTXMFG-Universal.json',
  'MFG-Unlocker/RTXMFG-Universal.json','OptiScaler/plugins/MFGUnlocker.asi',
  'OptiScaler.ini','OptiScaler/OptiScaler.ini','OptiScaler.asi','OptiScaler.dll',
  'rtx-encore.asi','rtx-encore.dll','rtx-encore.jsonc','dlssg_sm86.ini','nr_fg.ini',
  standalone.fileName
];
const {freshOnly} = require('./renodx-mfg-cleanup');
const noticePath = path.resolve(__dirname, '../../assets/licenses/Streamline-FG-NOTICES.txt');
const streamNotice = '9ef4f16dcd28efe574732c16c259ef934c14d8e02c7eb0609fb461ed9013f5c5';
const getPack = id => packs.find(p => p.id === id);
const localFile = (gameDir, exePath) => name => journal.safePath(gameDir,
  path.relative(gameDir, path.join(path.dirname(exePath), name)));

function resolveSettings(gameDir, exePath, old, patch) {
  const local = localFile(gameDir, exePath);
  return config.settings(config.readSettings(local),old,patch);
}

function profileSettings(gameDir,exePath,manifest) {
  try {
    const current = config.readSettings(localFile(gameDir,exePath));
    if (!current.primary.sha256 || !current.secondary.sha256) return;
    const preferences = controls.parse(config.settings(current,manifest.graphicsRoute));
    delete preferences.milesRuntimePair;
    return preferences;
  } catch { return; } // A damaged INI should not prevent recovery.
}

// Current game settings take precedence over an older editor profile.
// The installer re-reads the files and rechecks all choices at preview.
function existingPreferences(gameDir,exePath,target) {
  let saved;
  try { saved = require('./backend-manager').renoProfile(gameDir,exePath,target?.api); }
  catch { /* Ignore an unreadable profile without hiding the game's settings. */ }
  if (saved) delete saved.milesRuntimePair;
  if (saved?.entry && !controls.entriesFor(target).includes(saved.entry)) saved.entry = 'auto';
  const dir = path.dirname(exePath);
  if (![config.main,config.core].some(name => fs.existsSync(path.join(dir,name)))) return saved;
  try { return {...saved,...config.readSettings(localFile(gameDir,exePath)).values}; }
  catch { return; } // The detailed validation error is shown at preview.
}

function companionFiles(plan) {
  const files = [];
  function add(id, names, folder = '') {
    const pack = getPack(id);
    for (const [source, destination] of names) {
      const item = pack.files.find(f => path.basename(f.path) === source);
      if (!item) throw fail('配套组件清单不完整：' + source);
      files.push({pack, item, name:path.join(folder, destination || source),sha256:item.sha256});
    }
  }
  if (plan.privateFg) {
    // The SDK pins differ from the game-specific sl-modern distribution.
    add('sm86-native-streamline', ['sl.interposer.dll','sl.common.dll','sl.dlss_g.dll','sl.reflex.dll','sl.pcl.dll',
      ...(plan.privateSr ? ['sl.dlss.dll'] : [])].map(name => [name]), privateFolder);
    add('sm86-native-fg', [['nvngx_dlssg.dll'],['NVIDIA-LICENSE.txt']], privateFolder);
    files.push({name:path.join(privateFolder,'RTXFG-Streamline-LICENSE.txt'),source:noticePath,sha256:streamNotice});
    if (plan.privateSr) add('sm86-native-sr',[['nvngx_dlss.dll']],privateFolder);
  }
  if (plan.intel) add('xemfg-intel', [
    ['libxess_fg.dll'],['libxell.dll'],['LICENSE.txt','MFGUnlock-XeSS-LICENSE.txt'],
    ['third-party-programs.txt','MFGUnlock-XeSS-third-party-programs.txt']
  ]);
  return files;
}

function requiredPacks(graphics, target, needsModel) {
  const plan = controls.plan(graphics,target);
  const ids = new Set();
  if (!graphics?.renoPackageId) ids.add(controls.route);
  if (graphics?.renoPackageId === controls.legacyPack) ids.add(controls.legacyPack);
  if (graphics?.milesRuntimePair) {
    if (!controls.canPair(target)) throw fail('无法核实 Steam 版迈尔斯的原生 DLSS-G 与 Streamline 配套文件。');
    ids.add('sm86-native-fg');
    ids.add('sm86-native-streamline');
  }
  for (const {pack} of companionFiles(plan)) if (pack) ids.add(pack.id);
  if (graphics?.neural && needsModel) ids.add('nr-3108');
  return [...ids];
}

async function librarySource(id, userDataDir) {
  if (!userDataDir) throw fail('无法访问组件库。');
  const {ComponentLibrary,safe} = require('./component-library');
  const library = new ComponentLibrary(userDataDir);
  const pkg = library.package(id);
  const build = release.forPackage(pkg);
  if (!build) throw fail('所选文件不是已适配的 RenoDX MFG Unlock 独立版。');
  await library.verify(pkg);
  return {source:safe(library.directory(pkg),pkg.files[0].rel),build};
}

async function scanTarget(options) {
  const {gameDir,exePath} = options;
  journal.safePath(gameDir, path.relative(gameDir,exePath));
  const scan = await require('./scan').scanGame(gameDir, exePath);
  if (!scan.chosen || path.relative(scan.chosen.path,exePath) !== '') throw fail('当前扫描未找到所选程序，请重新选择。');
  if (active()) active().observedTargetExe = exePath;
  const renderer = require('./mfg-scene-feed').resolveEffectiveRenderer(scan.chosen, options);
  const target = {...scan.chosen, ...renderer,
    steamMiles:require('./steam-identity').isSteamMiles(exePath),
    launcherProtected:!!options.target?.launcherProtected || !!require('./wuthering-waves').gameRoot(gameDir,exePath),
    antiCheatWarning:!!options.target?.antiCheatWarning || require('./compatibility').hasAntiCheat(gameDir,exePath)};
  const issue = routes.renoMfgReason(target) || routes.routeGpuReason(controls.route,
    {name:options.gpuName,nvidiaPresent:options.nvidiaPresent});
  if (issue) throw fail(issue);
  if (target.api !== options.api || target.apiLabel !== options.apiLabel)
    throw fail('所选渲染 API 与当前扫描结果不匹配，请重新选择。');
  if (scan.reshade?.installed) throw conflict(scan.reshade.file);
  return target;
}

function checkConflicts(options, local, old, plan) {
  for (const name of [...conflictingFiles, ...(!old ? freshOnly : [])]) {
    if (fs.existsSync(local(name))) throw conflict(name);
  }
  const bin = path.dirname(options.exePath);
  const installed = release.forRecord(old);
  if (old && (!installed || !controls.choices.entry.slice(1).includes(old.proxy) ||
      old.files?.[path.relative(options.gameDir,local(old.proxy))] !== installed.sha256))
    throw fail('RenoDX 独立版安装记录不完整。');
  for (const name of fs.readdirSync(bin)) {
    if (!reserved.isProxy(name) && !/^(?:dsound|wininet|xinput(?:1_[1-4]|9_1_0|uap))\.dll$/i.test(name)) continue;
    const file = local(name);
    if (old && name.toLowerCase() === old.proxy && old.files?.[path.relative(options.gameDir,file)] === installed.sha256) continue;
    // The translator belongs to the game. Never install over it.
    if (options.api === 'vulkan' && !controls.entriesFor(options).includes(name.toLowerCase()) &&
        require('./scan').isVulkanWrapper(file,64)) continue;
    throw conflict(name);
  }
  const reason = reserved.reservation(local(plan.entry));
  if (reason) throw fail(reason);
  if (old && !fs.existsSync(local(old.proxy))) throw fail('上次安装的入口已丢失或改名，请先还原后再安装。');
  if (plan.privateFg && fs.existsSync(local(privateFolder))) {
    const allowed = new Set(companionFiles({...plan,privateSr:true,intel:false}).map(f=>path.basename(f.name).toLowerCase()));
    for (const name of fs.readdirSync(local(privateFolder))) {
      if (/\.dll$/i.test(name) && !allowed.has(name.toLowerCase())) throw conflict(path.join(privateFolder,name));
    }
  }
}

function checkedModel(options) {
  const {model,gpuName,neuralModelSha256} = options;
  if (!model?.filePath || !model.sha256) throw fail('请先在组件库准备所选神经渲染模型。');
  const models = require('./neural-models');
  const info = models.inspectNeuralModelBinary(model.filePath,{fresh:true});
  if (!info.valid || info.sha256 !== model.sha256 || (neuralModelSha256 && neuralModelSha256 !== info.sha256))
    throw fail('所选神经渲染模型缺失或已变化，请重新预览。');
  const support = models.evaluateModelGpuCompatibility(info,gpuName);
  if (!support.compatible) throw fail(support.reason || '模型与显卡不兼容。');
  return {name:modelName, source:model.filePath, sha256:info.sha256};
}

async function deploy(options, {local,manifest,old,files,copy,edit,retireAdded,checkedSource}) {
  const {gameDir,exePath,graphics,userDataDir} = options;
  const target = await scanTarget(options);
  const current = config.readSettings(local);
  const values = config.settings(current, old, graphics);
  const g = controls.effective(values,target);
  const plan = controls.plan(g,target);
  if (!controls.entriesFor(target).includes(plan.entry)) throw fail('RenoDX 入口与当前图形 API 不匹配。');
  if (target.legacyStreamline && g.addFrameGeneration) throw fail('已有 Streamline 1.x，无法添加帧生成。');
  if (g.neural && current.modelPath) throw fail('配置中已指定外部神经模型路径，请先在原工具中清除 RuntimePath。');
  if (g.milesRuntimePair && !controls.canPair(target))
    throw fail('无法核实 Steam 版迈尔斯的原生 DLSS-G 与 Streamline 配套文件。');
  checkConflicts(options,local,old,plan);
  if (g.milesRuntimePair) active()?.notices.add('将核对迈尔斯原生 DLSS-G 与 Streamline，替换前备份，已匹配的文件保留原归属。');
  if (!controls.hasFg(target) && !g.addFrameGeneration)
    active()?.notices.add('未检测到原生 DLSS-G，实验性场景输入已关闭。可在游戏内按 Ctrl+Home 检查输入。');

  const pack = getPack(g.renoPackageId || controls.route);
  const {source,build} = pack && [controls.route,controls.legacyPack].includes(pack.id)
    ? {source:checkedSource(pack,pack.files[0]), build:pack.id === controls.legacyPack ? release.legacy : standalone}
    : await librarySource(g.renoPackageId,userDataDir);
  if (build === release.legacy && release.forRecord(old) === standalone &&
      (current.values.sceneFrameGeneration === false || current.values.sceneForce || current.values.sceneJitter === false))
    active()?.notices.add('2.0.0 无法沿用中间帧生成、深度和运动估算或亚像素抖动的自定义设置。回退时仅撤回本程序写入且未经修改的相关值。');
  const sceneFramesOff = build === standalone && !g.sceneFrameGeneration;
  if (sceneFramesOff) active()?.notices.add('已关闭场景输入的中间帧生成，DLSS 或 DLAA 可单独运行。');
  else if (g.addFrameGeneration) active()?.notices.add('补充帧生成为实验性功能，可能出现重影或界面插帧，修改后需要重启游戏。');
  const notice = build === release.legacy ? release.legacyNotice : release.notice;
  if (!release.isStandalone(source,false,build) || require('./pe').getBitness(source,{dllOnly:true}) !== 64)
    throw fail('RenoDX 独立版入口校验失败。');
  const wanted = [
    {name:plan.entry,source,sha256:build.sha256},
    {name:baseNotice,source:notice.path,sha256:notice.sha256},
    ...companionFiles(plan),
  ];
  if (g.neural) wanted.push(checkedModel(options));

  // Resolve every file and reject foreign bytes before the first change.
  const reused = {}, pending = [], keep = new Set();
  for (const asset of wanted) {
    const dest = local(asset.name), rel = path.relative(gameDir,dest);
    keep.add(rel);
    const exists = fs.existsSync(dest);
    const owned = old?.files?.[rel];
    const before = exists ? digest(dest) : null;
    if (exists && (!fs.lstatSync(dest).isFile() || (owned ? before !== owned : before !== asset.sha256))) throw conflict(rel);
    if (exists && !owned) {
      if (asset.name === plan.entry) throw conflict(rel);
      reused[rel] = asset.sha256;
      filePurpose(dest,'reuse');
      continue;
    }
    if (before === asset.sha256) continue;
    const from = asset.source || checkedSource(asset.pack,asset.item);
    if (asset.source && asset.name !== modelName && digest(from) !== asset.sha256) throw fail('配套文件校验失败：' + asset.name);
    pending.push({from,dest,before,expected:asset.sha256});
  }
  const removable = new Set([baseNotice, modelName, old?.proxy,
    ...companionFiles({privateFg:true,privateSr:true,intel:true}).map(f => f.name)]);
  for (const [rel,sha] of Object.entries(old?.files || {})) {
    if (keep.has(rel) || old.nativeFiles?.[rel]) continue;
    const dest = journal.safePath(gameDir,rel);
    if (!removable.has(path.relative(path.dirname(exePath),dest))) throw conflict(rel);
    await retireAdded(dest,sha);
  }
  for (const {from,dest,before,expected} of pending) {
    await copy(from,dest,expected,false,before);
    await require('./apply').assertFileState(gameDir,dest,expected);
  }
  const shared = old?.shared?.[path.relative(gameDir,local(config.main))];
  await config.writeSettings(local, edit, current, g, target, build, shared, !old);
  const {nativeFiles,nativeRuntimes,reusedNative} = await require('./sm86-native').update({
    gameDir,exePath,route:controls.route,selection:g.milesRuntimePair ? ['fg','streamline'] : [],
    manifest,files,checkedSource,copy
  });
  Object.assign(reused,reusedNative);
  for (const [rel,sha] of Object.entries(reused)) {
    await require('./apply').assertFileState(gameDir,journal.safePath(gameDir,rel),sha);
  }
  manifest.neuralRendering = g.neural
    ? {mode:'latest_compatible', modelId:options.model.modelId || options.model.id,
      sha256:options.model.sha256, modelVersion:options.model.version}
    : {mode:'off'};
  return {
    checkedAbsentAt:old ? old.checkedAbsentAt : manifest.date,
    proxy:plan.entry, renoEngine:g.renoEngine, providerVersion:build.version,providerSha256:build.sha256,
    ...(sceneFramesOff && {sceneFramesOff:true}),
    ...(g.milesRuntimePair && {milesRuntimePair:true,nativeFiles,nativeRuntimes}),
    renoPackageId:g.renoPackageId, reusedFiles:reused, plan, neural:g.neural,
    ...(plan.intel && {intelVersion:getPack('xemfg-intel').version}),
  };
}

function inspect(gameDir,manifest) {
  const exePath = journal.safePath(gameDir,manifest.game.exe);
  const local = localFile(gameDir,exePath);
  const old = manifest.graphicsRoute;
  const status = {route:controls.route,exePath,entryPresent:false,filesPresent:false,enabled:false};
  try {
    const build = release.forRecord(old);
    if (!build || !old?.files || !controls.choices.entry.slice(1).includes(old.proxy) ||
        old.files[path.relative(gameDir,local(old.proxy))] !== build.sha256) throw fail('RenoDX 独立版安装记录不完整。');
    const current = config.readSettings(local);
    const values = config.settings(current,old);
    if (build === release.legacy) {
      for (const key of ['sceneFrameGeneration','sceneForce','sceneJitter']) values[key] = controls.defaults[key];
    }
    const sceneFramesOff = old.plan?.input === 'scene' && values.addFrameGeneration &&
      values.renoEngine !== 'cuda' && !values.sceneFrameGeneration;
    Object.assign(status,values,{sceneFramesOff,enabled:current.enabled,providerVersion:build.version,
      neuralModelId:manifest.neuralRendering?.modelId,
      intelVersion:old.intelVersion,streamlineInstalled:!!old.plan?.privateFg, input:old.plan?.input});
    if (!release.isStandalone(local(old.proxy),true,build)) throw fail('RenoDX 独立版入口已改名、缺失或被修改，请先还原。');
    status.entryPresent = true;
    if (values.neural && current.modelPath) throw fail('配置中已指定外部神经模型路径，请先在原工具中清除 RuntimePath。');
    if (!current.primary.sha256 || !current.secondary.sha256) throw fail('缺少 RenoDX 独立版配置文件。');
    for (const [rel,sha] of Object.entries({...old.files,...old.reusedFiles})) {
      const file = journal.safePath(gameDir,rel);
      const stat = fs.existsSync(file) && fs.lstatSync(file);
      // Windows can preserve identical timestamps and file IDs when switching same-size release notices.
      const cached = !active() && path.basename(file) !== baseNotice;
      if (!stat || !stat.isFile() || !require('./xemfg-optiscaler').matches(file, {size:stat.size, sha256:sha}, cached))
        throw fail('配套文件缺失或内容已变化：' + rel);
    }
    status.filesPresent = true;
  } catch (error) { status.error = error.message; }
  return status;
}

module.exports = {deploy, inspect, resolveSettings, profileSettings, existingPreferences, requiredPacks, companionFiles};
