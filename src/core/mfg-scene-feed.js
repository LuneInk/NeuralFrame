'use strict';

// Explicit opt-in: DX11/12 from 1.8.0, Vulkan frame generation from 1.8.1.
// Vulkan keeps the game upscaler (see upstream docs/scene-feed.md).
// Never auto-selected, never relaxes 1.7.2/legacy XeMFG gates, never borrows
// ShyVortex Streamline files. Only a hosted Vulkan XeMFG output needs
// Streamline presentation on AMD/Intel.
const path = require('node:path');
const crypto = require('node:crypto');
const { fs, active: previewActive } = require('./preview-fs');
const pe = require('./pe');
const catalog = require('./runtime-catalog.json');
const routes = require('../shared/install-routes');
const renderingApi = require('../shared/rendering-api');
const apply = require('./apply');
const journal = require('./file-journal');
const compatibility = require('./compatibility');
const cfgPaths = require('./mfg-config-paths');

const ROUTE = 'mfg-scene-feed';
const proxyFor = api => api === 'vulkan' ? 'winmm.dll' : 'version.dll';
const CONTROL = cfgPaths.MOD_CONTROL;
const ROOT_CONTROL = cfgPaths.CONTROL;
const STREAMLINE_FOLDER = cfgPaths.STREAMLINE_FOLDER;
const XESS_FOLDER = 'RTXMFG-XeSS';

const noticePack = catalog.packs.find(pack => pack.id === 'mfg-license');
const intelPack = catalog.packs.find(pack => pack.id === 'xemfg-intel');
const otherProxyNames = ['version', 'dinput8', 'winmm', 'd3d9', 'd3d10', 'd3d11', 'd3d12', 'dxgi', 'dsound',
  'wininet', 'winhttp', 'binkw64', 'bink2w64', 'xinput1_1', 'xinput1_2', 'xinput1_3',
  'xinput1_4', 'xinput9_1_0', 'xinputuap'].map(stem => stem + '.dll');
const conflicting = [
  'MFGUnlocker.asi', 'OptiScaler/plugins/MFGUnlocker.asi',
  'OptiScaler.ini', 'OptiScaler/OptiScaler.ini',
  'renodx-mfgunlock.addon64', 'renodx-dlss5.addon64', 'renodx-dlss.addon64',
  'dlssg_sm86.ini', 'rtx-encore.jsonc', 'dlss5-feed.cfg',
];
const competingLoaders = [
  catalog.packs.find(pack => pack.id === 'mfg-universal').files[0],
  catalog.packs.find(pack => pack.id === 'mfg-optiscaler-170').files[0],
  catalog.packs.find(pack => pack.id === 'encore').files.find(item => item.path.endsWith('/rtx-encore.dll')),
  catalog.packs.find(pack => pack.id === 'anr').files.find(item => item.path.endsWith('/dxgi.dll')),
];
const neutral = { followGame: true, mode: 'follow', multiplier: 1 };
const hash = data => crypto.createHash('sha256').update(data).digest('hex');
const fail = message => Object.assign(new Error(message), { code: 'errGraphicsRoute' });
const conflict = name => fail('目标已由游戏或其他插件使用：' + name);
const validFrames = value => Number.isInteger(value) && value >= 2 && value <= 6;
const statusCache = new Map();

function localPath(gameDir, exePath, name) {
  return journal.safePath(gameDir, path.relative(gameDir, path.join(path.dirname(exePath), name)));
}

function matches(file, item, diagnostics = false) {
  if (!fs.existsSync(file)) return false;
  const stat = fs.lstatSync(file);
  if (!stat.isFile() || stat.isSymbolicLink() || stat.size !== item.size) return false;
  if (!diagnostics || previewActive()) return hash(fs.readFileSync(file)) === item.sha256;
  const stamp = [stat.ino, stat.ctimeMs, stat.mtimeMs, stat.size].join('/');
  let entry = statusCache.get(file);
  if (!entry || entry.stamp !== stamp) {
    entry = { stamp, sha: hash(fs.readFileSync(file)) };
    if (statusCache.size >= 64) statusCache.delete(statusCache.keys().next().value);
    statusCache.set(file, entry);
  }
  return entry.sha === item.sha256;
}

// Single source of truth shared with UI and runtime-payload.js.
function resolveGpuVendor(options, mode) {
  const plan = routes.sceneFeedGpuPlan({ name: options.gpuName, nvidiaPresent: options.nvidiaPresent }, mode);
  if (plan.reason || !plan.vendor) throw fail(plan.reason);
  return plan.vendor;
}

// Authoritative API resolution: real scan has final veto. User apiOverride may
// disambiguate DXGI/dual-renderer/undetected targets, never override a
// definitively different renderer (e.g. Vulkan, DX9, DX10, OpenGL).
function resolveEffectiveRenderer(scannedExe, options) {
  let api = scannedExe.api;
  let apiLabel = scannedExe.apiLabel;
  const override = options.apiOverride;
  if (override && override !== 'auto') {
    const chosen = renderingApi.resolve(scannedExe, override);
    const dxgiDisambiguate = scannedExe.api === 'dxgi' && scannedExe.apiLabel !== 'DirectX 10';
    const choiceMatches = Array.isArray(scannedExe.apiChoices) &&
      scannedExe.apiChoices.some(choice => choice.api === chosen.api && choice.label === chosen.label);
    if (!scannedExe.api || dxgiDisambiguate || choiceMatches) {
      api = chosen.api;
      apiLabel = chosen.label;
    }
  } else if (scannedExe.api === 'dxgi' && ['DirectX 11/12', 'DirectX (DXGI)'].includes(scannedExe.apiLabel) &&
      ['DirectX 11', 'DirectX 12'].includes(options.apiLabel)) {
    apiLabel = options.apiLabel;
  }
  return { api, apiLabel };
}

async function resolveSceneFeedEngine(packageId, userDataDir, requireStreamline) {
  if (!packageId || typeof packageId !== 'string' || !/^[a-f0-9]{64}$/.test(packageId)) {
    throw fail('MFG 场景输入需要明确选择已核验并入库的 MFG Unlocker 1.8.x 组件包。');
  }
  if (!userDataDir) throw fail('无法读取组件库以核验 MFG Unlocker 1.8.x 组件包。');
  const { ComponentLibrary, safe } = require('./component-library');
  const engines = require('./engine-packages');
  const library = new ComponentLibrary(userDataDir);
  let pkg;
  try { pkg = library.package(packageId); }
  catch { throw fail('所选 MFG Unlocker 1.8.x 组件包不存在或已移除，请重新选择。'); }
  if (pkg.component !== 'mfg-universal') {
    throw fail('所选组件不是 MFG Unlocker 组件包。');
  }
  const metadata = engines.describe('mfg-universal', pkg, userDataDir);
  if (metadata.streamlineMismatch) throw fail(metadata.reason);
  if (!metadata.compatible || !metadata.capabilities?.sceneFeed || !metadata.capabilities?.modFolder) {
    throw fail('所选引擎版本不支持无 DLSS 场景输入；请明确选择已核验的 MFG Unlocker 1.8.x 完整发布包。');
  }
  await library.verify(pkg);
  const dllEntry = pkg.files.find(f => f.rel.toLowerCase() === 'mfgunlocker.dll');
  if (!dllEntry) throw fail('所选组件包缺少 MFGUnlocker.dll。');
  const filePath = safe(library.directory(pkg), dllEntry.rel);
  if (!matches(filePath, metadata)) throw fail('组件库中的 MFGUnlocker.dll 已变化或损坏，请重新导入。');
  if (pe.getBitness(filePath, { dllOnly: true }) !== 64 || !pe.findMarkers(filePath, ['MFGUnlocker']).has('MFGUnlocker')) {
    throw fail('组件库中的 MFGUnlocker.dll 架构或标识不匹配。');
  }

  let streamlineEntries = [];
  if (requireStreamline) {
    const expected = metadata.streamlineFiles || [];
    if (!expected.length) throw fail('所选 MFG Unlocker 版本未定义 RTXMFG-Streamline 配套清单。');
    for (const spec of expected) {
      const entry = pkg.files.find(f => f.rel.replace(/\\/g, '/').toLowerCase() === spec.name.toLowerCase());
      if (!entry) {
        throw fail('所选 ' + metadata.version + ' 组件包缺少 ' + spec.name + '；请重新导入完整官方发布包 MFGUnlocker-v' + metadata.version + '.zip。');
      }
      const src = safe(library.directory(pkg), entry.rel);
      if (!matches(src, spec)) {
        throw fail('所选 ' + metadata.version + ' 组件包中的 ' + spec.name + ' 大小或指纹不匹配，已停止安装。');
      }
      if (path.basename(spec.name).toLowerCase() === 'sl.interposer.dll') {
        if (pe.getBitness(src, { dllOnly: true }) !== 64 ||
            !pe.hasExports(src, ['slInit', 'slShutdown', 'slGetFeatureFunction'], 'sl.interposer.dll')) {
          throw fail('所选组件包中的 sl.interposer.dll 不是有效的 64 位 Streamline interposer。');
        }
      }
      streamlineEntries.push({
        name: spec.name,
        src,
        item: { size: spec.size, sha256: spec.sha256 },
      });
    }
  }

  const licenseEntry = pkg.files.find(f => path.basename(f.rel) === 'MFG-Unlocker-LICENSE.txt');
  const noticePath = licenseEntry ? safe(library.directory(pkg), licenseEntry.rel) : null;
  return { ...metadata, packageId, filePath, noticePath, streamlineEntries };
}

async function intelSelection(id, userData) {
  if (!id) return null;
  if (!userData || !/^[a-f0-9]{64}$/.test(id)) throw fail('请选择已核验的 Intel XeSS 帧生成与 XeLL 组合。');
  const { ComponentLibrary, safe } = require('./component-library');
  const library = new ComponentLibrary(userData);
  const pkg = library.package(id);
  if (pkg.component !== intelPack.component || !library.compatibility(pkg).gameSelectable) {
    throw fail('请选择已核验的 Intel XeSS 帧生成与 XeLL 组合。');
  }
  await library.verify(pkg);
  return {
    version: pkg.version,
    files: Object.fromEntries(pkg.files.map(f => [f.rel, { sha256: f.sha256, size: f.size }])),
    source: name => safe(library.directory(pkg), name),
  };
}

function planControl(current, previous, vendor, multiplier, startingLoader, allowXemfgOffFrame) {
  const data = { ...current?.data };
  const fields = { ...previous?.fields };
  function set(key, value) {
    if (data[key] === value) return;
    const saved = fields[key];
    if (saved && data[key] === saved.value) fields[key] = { ...saved, value };
    else fields[key] = Object.hasOwn(data, key) ? { before: data[key], value } : { value };
    data[key] = value;
  }
  if (!current) for (const [key, value] of Object.entries(neutral)) set(key, value);
  cfgPaths.validateControlJson(data, { allowXemfgOffFrame, label: ROOT_CONTROL });
  if (startingLoader && data.dlss5 === true) {
    throw fail('现有配置已开启神经渲染，请先在原配置中关闭。');
  }
  if (vendor === 'xemfg') {
    if (!previous || multiplier !== undefined || !current) {
      set('xemfgStandalone', 1);
      set('xemfgFrames', multiplier ?? (data.xemfgFrames >= 2 && data.xemfgFrames <= 6 ? data.xemfgFrames : 2));
      set('xemfgDynamic', 0);
    }
  } else {
    if (multiplier !== undefined) {
      set('followGame', false);
      set('mode', 'fixed');
      set('multiplier', multiplier);
    } else if (!current) {
      set('followGame', true);
      set('mode', 'follow');
      set('multiplier', 1);
    }
    if (data.xemfgStandalone === 1 && !previous) {
      throw fail('现有配置已开启 XeMFG 独立模式，请先在原配置中关闭或选择 AMD/Intel XeMFG 路线。');
    }
  }
  cfgPaths.validateControlJson(data, { allowXemfgOffFrame, label: ROOT_CONTROL });
  const changed = !current || Object.keys(data).some(k => data[k] !== current.data[k]);
  const text = changed ? cfgPaths.serializeControlJson(data, ROOT_CONTROL) : null;
  return {
    text,
    record: {
      fields,
      created: previous?.created ?? !current,
      edited: !!(previous?.edited || (previous && current?.sha !== previous.installed)),
      installed: changed ? hash(text) : current.sha,
    },
  };
}

async function install(options, installComponent) {
  const { gameDir, exePath, graphics = {}, payloadDir, userDataDir } = options;
  const local = name => localPath(gameDir, exePath, name);
  journal.safePath(gameDir, path.relative(gameDir, exePath));

  // Backend strictly re-scans the real executable directory; real scan has final veto.
  const realScan = await require('./scan').scanGame(gameDir, exePath);
  const scannedExe = realScan?.chosen && path.resolve(realScan.chosen.path).toLowerCase() === path.resolve(exePath).toLowerCase()
    ? realScan.chosen
    : realScan?.exeCandidates?.find(item => path.resolve(item.path).toLowerCase() === path.resolve(exePath).toLowerCase());
  if (!scannedExe) {
    throw fail('所选游戏程序不在当前扫描结果中，请重新选择。');
  }
  if (previewActive()) previewActive().observedTargetExe = exePath;

  const { api, apiLabel } = resolveEffectiveRenderer(scannedExe, options);
  const effectiveTarget = {
    ...options.target,
    ...scannedExe,
    api,
    apiLabel,
    bitness: scannedExe.bitness,
    emulator: scannedExe.emulator || options.target?.emulator || null,
    launcherProtected: Boolean(scannedExe.launcherProtected || options.target?.launcherProtected || require('./wuthering-waves').gameRoot(gameDir, exePath)),
    antiCheatWarning: Boolean(scannedExe.antiCheatWarning || options.target?.antiCheatWarning || compatibility.hasAntiCheat(gameDir, exePath)),
    hasNativeDlss: Boolean(scannedExe.hasNativeDlss || (api !== 'vulkan' && options.target?.hasNativeDlss)),
    sceneFeedHost: !!scannedExe.sceneFeedHost,
    hasNativeDlssFg: Boolean(scannedExe.hasNativeDlssFg || options.target?.hasNativeDlssFg),
    hasGameStreamlineFg: Boolean(scannedExe.hasGameStreamlineFg || options.target?.hasGameStreamlineFg),
    hasOptiScalerConfig: Boolean(scannedExe.hasOptiScalerConfig || options.target?.hasOptiScalerConfig),
    optiFgHost: Boolean(scannedExe.optiFgHost || options.target?.optiFgHost),
    xeMfgOptiHost: scannedExe.xeMfgOptiHost || options.target?.xeMfgOptiHost || null,
  };
  const reason = routes.sceneFeedReason(effectiveTarget);
  if (reason) throw fail(reason);

  if (api !== options.api) throw fail('场景输入的渲染 API 与当前扫描不符，请重新选择 DirectX 11、DirectX 12 或 Vulkan。');
  const proxy = proxyFor(api);
  const allowedKeys = new Set(['mfgPackageId', 'intelPackageId', 'multiplier', 'useOptiScaler', 'upgradeHost', 'hostEntry', 'pluginSettings', 'bilingualHost', 'supplementFg']);
  if (graphics.useOptiScaler !== undefined && typeof graphics.useOptiScaler !== 'boolean')
    throw fail('请选择有效的场景输入安装方式。');
  for (const key of Object.keys(graphics)) {
    if (!allowedKeys.has(key)) throw fail('MFG 场景输入不支持此设置：' + key);
  }
  if (graphics.multiplier !== undefined && !validFrames(graphics.multiplier)) {
    throw fail('MFG 场景输入倍率需要为 2–6 的整数。');
  }

  return journal.transaction(gameDir, async () => {
    const manifest = apply.beginManifest(gameDir, exePath, effectiveTarget.api, { requireSameExe: true });
    if (manifest.route && manifest.route !== ROUTE) throw conflict(manifest.route);
    const old = manifest.graphicsRoute;
    const hosted = graphics.useOptiScaler ?? old?.useOptiScaler ?? false;
    if (!hosted && (graphics.hostEntry !== undefined || graphics.pluginSettings !== undefined))
      throw fail('宿主入口和插件预设仅适用于插件模式。');
    const vendor = resolveGpuVendor(options, {vulkan:api === 'vulkan', hosted});
    if (vendor === 'nvidia' && graphics.intelPackageId) {
      throw fail('NVIDIA RTX 场景输入使用 RTXMFG-Streamline 补件，不需选择 Intel XeSS 组合。');
    }
    if (old?.vendor && old.vendor !== vendor) {
      throw fail('当前游戏已按其他显卡路径部署 MFG 场景输入，请先一键卸载并恢复后再切换。');
    }
    if (['bilingualHost','supplementFg'].some(key => graphics[key] !== undefined && (!hosted || typeof graphics[key] !== 'boolean')))
      throw fail('双语宿主和 MFG 补件仅可在插件模式下选择。');
    if (graphics.upgradeHost !== undefined && (!hosted || typeof graphics.upgradeHost !== 'boolean'))
      throw fail('仅插件模式可以同步更新宿主。');
    if (old && (!!old.useOptiScaler !== hosted || (!hosted && old.proxy && old.proxy !== proxy)))
      throw fail('切换场景输入的加载方式前，请先卸载并恢复当前安装。');
    const packageId = graphics.mfgPackageId !== undefined ? graphics.mfgPackageId : old?.mfgPackageId;
    const needsStreamline = vendor === 'nvidia' && !effectiveTarget.hasNativeDlss;
    const selected = await resolveSceneFeedEngine(packageId, userDataDir, needsStreamline);
    if (api === 'vulkan' && !selected.capabilities.sceneFeedVulkan)
      throw fail('Vulkan 场景输入需要已核验的 MFG Unlocker 1.8.1 或兼容更新版本。');
    if (hosted) {
      if (graphics.multiplier !== undefined || graphics.intelPackageId)
        throw fail('插件模式使用配套运行库，倍率请在 OptiScaler 游戏内菜单设置。');
      return installComponent({...options, api, apiLabel, bitness:effectiveTarget.bitness, target:effectiveTarget},
        { manifest, selected, vendor, needsStreamline });
    }
    const reserved = require('./reserved-proxies').reservation(local(proxy));
    if (reserved && !old) throw fail(reserved);
    if (old || manifest.performanceMonitor) require('./optional-graphics').checkOwned(gameDir, manifest);

    const intelPackageId = vendor === 'xemfg' ? (graphics.intelPackageId ?? old?.intelPackageId) : undefined;
    const sdk = vendor === 'xemfg' ? await intelSelection(intelPackageId, userDataDir) : null;

    // Check conflicts before copying or writing a single file.
    for (const name of conflicting) {
      if (fs.existsSync(local(name))) throw conflict(name);
    }
    for (const name of otherProxyNames) {
      if (name === proxy) continue;
      const file = local(name);
      if (fs.existsSync(file) && (competingLoaders.some(item => matches(file, item)) ||
          ['MFG Unlocker', 'MFGUnlocker.dll', 'RTXMFG.dll', 'OptiScaler'].some(marker => pe.versionMentions(file, marker)))) {
        throw conflict(name);
      }
    }

    // Build exact vendor-scoped deployment list (NO ShyVortex borrowing, NO NVIDIA files on AMD/Intel).
    const entries = [
      { name: proxy, src: selected.filePath, item: { size: selected.size, sha256: selected.sha256 } },
    ];
    const noticeItem = noticePack.files[0];
    const noticeSrc = selected.noticePath || (payloadDir && journal.safePath(payloadDir, noticeItem.path));
    if (!noticeSrc || !matches(noticeSrc, noticeItem)) {
      throw Object.assign(fail('请重新准备组件：' + noticePack.name), { dependencies: ['runtime:' + noticePack.id] });
    }
    entries.push({ name: path.basename(noticeItem.path), src: noticeSrc, item: noticeItem });

    if (vendor === 'nvidia') {
      for (const comp of selected.streamlineEntries) {
        entries.push({ name: comp.name, src: comp.src, item: comp.item });
      }
    } else {
      for (const item of intelPack.files) {
        const member = path.basename(item.path);
        const expected = sdk ? sdk.files[member] : item;
        const src = sdk ? sdk.source(member) : (payloadDir && journal.safePath(payloadDir, item.path));
        if (!src || !matches(src, expected)) {
          throw Object.assign(fail('请重新准备组件：' + intelPack.name), { dependencies: ['runtime:' + intelPack.id] });
        }
        entries.push({ name: path.join(XESS_FOLDER, member), src, item: expected });
      }
    }

    // Re-check every destination before touching disk. Never overwrite foreign same-name files.
    const files = { ...old?.files };
    const pending = [];
    for (const entry of entries) {
      const dest = local(entry.name);
      const rel = path.relative(gameDir, dest);
      if (matches(dest, entry.item)) continue;
      const exists = fs.existsSync(dest);
      const ownedHash = old?.files?.[rel];
      if (exists) {
        const canReplace = ownedHash && hash(fs.readFileSync(dest)) === ownedHash;
        if (!canReplace) {
          if (entry.name === proxy) throw fail(require('./reserved-proxies').occupied(dest) + ' 场景输入需要此入口，请在原工具中核对。');
          throw conflict(entry.name);
        }
      }
      pending.push({ src: entry.src, dest, item: entry.item, expectedBefore: exists ? ownedHash : null });
      files[rel] = entry.item.sha256;
    }

    // Prepare control JSON in MFG-Unlocker/RTXMFG-Universal.json
    const control = local(CONTROL);
    const rootControl = local(ROOT_CONTROL);
    const controlRel = path.relative(gameDir, control);
    const targetExists = fs.existsSync(control);
    const rootExists = fs.existsSync(rootControl);
    cfgPaths.assertNoDualControlConflict(rootExists, targetExists);
    const migrating = rootExists && !targetExists;
    const sourceControl = migrating ? rootControl : (targetExists ? control : rootControl);
    const allowOffFrame = Boolean(selected.capabilities?.xemfgOffFrame);
    const current = cfgPaths.readControlJson(sourceControl, ROOT_CONTROL);
    const { text, record } = planControl(
      current,
      old?.control,
      vendor,
      graphics.multiplier,
      !fs.existsSync(local(proxy)),
      allowOffFrame,
    );
    record.originRel = cfgPaths.resolveControlOriginRel({
      gameDir, manifest, exePath, old, controlName: CONTROL, otherName: ROOT_CONTROL, migrating, created: record.created,
    });

    const uiPlan = cfgPaths.planUiMigration({ manifest, local, old, prevEngine: selected, targetModFolder: true });
    const migratedFrom = new Set(Array.isArray(old?.migratedFrom) ? old.migratedFrom : []);
    if (migrating) migratedFrom.add(ROOT_CONTROL);

    // Commit binary copies and config writes.
    manifest.route = ROUTE;
    Object.assign(manifest.game, { bitness: effectiveTarget.bitness, apiLabel: effectiveTarget.apiLabel });
    manifest.graphicsRoute = {
      files,
      settings: [controlRel],
      control: record,
      controlRel: CONTROL,
      ...(migratedFrom.size && { migratedFrom: [...migratedFrom] }),
      ...(uiPlan.uiControl && { uiControl: uiPlan.uiControl }),
      version: selected.version,
      mfgPackageId: selected.packageId,
      providerSha256: selected.sha256,
      vendor,
      streamlineInstalled: needsStreamline,
      xeMfgInstalled: vendor === 'xemfg',
      ...(sdk && { intelPackageId, intelVersion: sdk.version, intelFiles: sdk.files }),
      proxy,
    };

    for (const { src, dest, item, expectedBefore } of pending) {
      await apply.copyTracked(manifest, gameDir, src, dest, { kind: 'addon', expectedBefore, fixedSource:true });
      if (!matches(dest, item)) throw fail('部署后组件指纹不匹配：' + path.basename(dest));
    }
    await cfgPaths.commitControl({
      manifest, gameDir, control, otherControl: rootControl, current, text, migrating,
    });
    await cfgPaths.commitUiMigration({ manifest, gameDir, uiPlan });
    await apply.saveActiveManifest(gameDir, manifest);
    return manifest;
  });
}

function inspect(gameDir, manifest, userDataDir) {
  if (manifest?.route !== ROUTE) return null;
  const state = inspectInstalled(gameDir, manifest, userDataDir);
  if (manifest.game.api !== 'vulkan' || state.error) return state;
  // Read the player's switch without silently re-enabling the bridge.
  try {
    const bin = path.dirname(state.exePath);
    const menu = cfgPaths.resolveUiConfigForInspect(bin, true);
    if (menu.conflict) throw fail('同时检测到两份 MFG 菜单设置，请先核对配置位置。');
    const file = localPath(gameDir,state.exePath,menu.rel);
    if (fs.existsSync(file) && require('./feeder-config').getIni(cfgPaths.readUiSettings(file).text, 'SceneFeed', 'BridgeVulkan') === '0')
      return {...state,enabled:false,error:'Vulkan 场景输入已在 RTX40MFG-UI.ini 中关闭（BridgeVulkan=0）。'};
  } catch (error) { return {...state,error:error.message}; }
  return state;
}

function inspectInstalled(gameDir, manifest, userDataDir) {
  const exePath = journal.safePath(gameDir, manifest.game.exe);
  const local = name => localPath(gameDir, exePath, name);
  const receipt = manifest.graphicsRoute || {};
  if (receipt.useOptiScaler) return require('./xemfg-optiscaler').inspect(gameDir,manifest,userDataDir);
  const proxy = proxyFor(manifest.game.api);
  const vendor = receipt.vendor === 'xemfg' ? 'xemfg' : 'nvidia';
  const state = {
    route: ROUTE,
    exePath,
    version: receipt.version,
    mfgPackageId: receipt.mfgPackageId,
    intelPackageId: receipt.intelPackageId,
    intelVersion: receipt.intelVersion || (vendor === 'xemfg' ? intelPack.version : undefined),
    vendor,
    proxy,
    streamlineInstalled: vendor === 'nvidia' && receipt.streamlineInstalled !== false,
    xeMfgInstalled: vendor === 'xemfg',
    controlRel: CONTROL,
    engine: vendor === 'xemfg' ? 'XeSS' : 'DLSS',
    neural: false,
    multiplier: null,
    dynamic: null,
    enabled: null,
    filesPresent: false,
  };
  try {
    const engineInfo = require('./engine-packages').byVersion('mfg-universal', receipt.version, receipt.providerSha256, userDataDir);
    if (!engineInfo?.capabilities?.sceneFeed || (receipt.proxy && receipt.proxy !== proxy) ||
        (manifest.game.api === 'vulkan' && !engineInfo.capabilities.sceneFeedVulkan)) {
      return { ...state, error: '当前场景输入引擎指纹无法识别。' };
    }
    const required = [
      [proxy, engineInfo],
      [path.basename(noticePack.files[0].path), noticePack.files[0]],
    ];
    if (vendor === 'nvidia') {
      if (state.streamlineInstalled) for (const spec of engineInfo.streamlineFiles || []) required.push([spec.name, spec]);
    } else {
      for (const item of intelPack.files) {
        const member = path.basename(item.path);
        const expected = receipt.intelPackageId ? receipt.intelFiles?.[member] : item;
        required.push([path.join(XESS_FOLDER, member), expected]);
      }
    }
    const intact = required.every(([rel, spec]) => spec && matches(local(rel), spec, true));
    if (intact) state.providerVersion = engineInfo.version;
    const controlPath = fs.existsSync(local(CONTROL)) ? local(CONTROL)
      : (fs.existsSync(local(ROOT_CONTROL)) ? local(ROOT_CONTROL) : local(CONTROL));
    state.controlRel = path.relative(path.dirname(exePath), controlPath).split(path.sep).join('/');
    state.filesPresent = intact && fs.existsSync(controlPath);
    const control = cfgPaths.readControlJson(controlPath, ROOT_CONTROL);
    if (!control) throw fail('缺少 ' + CONTROL);
    const allowOffFrame = Boolean(engineInfo.capabilities?.xemfgOffFrame);
    cfgPaths.validateControlJson(control.data, { allowXemfgOffFrame: allowOffFrame, label: ROOT_CONTROL });
    const data = control.data;
    if (vendor === 'xemfg') {
      return {
        ...state,
        ...cfgPaths.readXemfgState(data, allowOffFrame),
      };
    }
    return {
      ...state,
      multiplier: data.followGame ? null : data.multiplier,
      dynamic: data.mode === 'dynamic',
      enabled: data.followGame ? true : data.multiplier >= 2 || data.mode === 'dynamic',
    };
  } catch (error) {
    return { ...state, error: error.message };
  }
}

const { isSharedConfig, restoreSharedConfig } = cfgPaths.createSharedConfigHandlers(ROUTE, CONTROL);

module.exports = {
  ROUTE,
  resolveEffectiveRenderer,
  install,
  inspect,
  isSharedConfig,
  restoreSharedConfig,
};
