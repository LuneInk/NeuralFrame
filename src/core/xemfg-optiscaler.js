'use strict';

const path = require('node:path');
const {digest} = require('./runtime-components');
const { fs, active: previewActive } = require('./preview-fs');
const { safePath } = require('./file-journal');
const pe = require('./pe');
const { getIni } = require('./feeder-config');
const { packs } = require('./runtime-catalog.json');
const paired = require('./mfg-host');
const pluginFiles = require('./mfg-plugin-files');
const {compareVersionStrings} = require('../shared/component-version-order');
const cfgPaths = require('./mfg-config-paths');
const pluginConfig = require('./mfg-plugin-config');
const pluginSettings = require('../shared/mfg-plugin-settings');
const pairedHost = paired.hostDll(paired.forEngine('1.7.2'));

// Vulkan host support describes a loading path, not direct XeFG support.
// The 1.8.1 host presents XeMFG through the DLSSG output.
const hosts = new Map([
  ...[...paired.hostPacks,...paired.bilingualPacks].map(pack => {
    const item = paired.hostDll(pack), hostVersion = paired.hostVersion(pack);
    return [item.size, {sha256:item.sha256, hostVersion, vulkan:hostVersion !== 'mfgunlocker-v1.8.0',
      ...(paired.isBilingual(pack) && {bilingualHost:true}),
      ...(['mfgunlocker-v1.8.0','mfgunlocker-v1.8.1'].includes(hostVersion) && {pluginFgInput:true,legacyDynamicDlssg:false})}];
  }),
  // Existing signed redistributions of the same release remain paired.
  [28620960,{sha256:'dd64e1b13642ab118a9edded86e1c7b4e72e8712d5644933eb13359a0e3bc196',vulkan:true,legacy:true,hostVersion:'mfgunlocker-v1.7.2'}],
  [27644928, {sha256:'5a09bcd8733d6192a444d539727b6a06f65e5b5b8f0fe1b87c04f04c9791e8a6', vulkan:false}],
  [28182016, {sha256:'8ea15eecb3066fcb67485a57c951883b6fe4e8809df889a2a5e6d6b759974d0f', vulkan:false}], // nightly-20261118
  [27722752, {sha256:'3545cb32e4d09854a5f06f9df47a0d29adb6b7bede7b2a0ed0ab64ba837c1721', vulkan:true}],
]);
const hostNames = pluginSettings.entries;
const otherProxyNames = ['dinput8.dll','d3d9.dll','d3d10.dll','d3d11.dll','dsound.dll','binkw64.dll','bink2w64.dll',
  'xinput1_1.dll','xinput1_2.dll','xinput1_3.dll','xinput1_4.dll','xinput9_1_0.dll','xinputuap.dll'];
const intel = packs.find(pack => pack.id === 'xemfg-intel').files.filter(file => file.path.endsWith('.dll'));
const engine = packs.find(pack => pack.id === 'mfg-universal');
const license = packs.find(pack => pack.id === 'mfg-license');
const plugin = 'OptiScaler/plugins/MFGUnlocker.asi';
const notice = 'OptiScaler/plugins/MFG-Unlocker-LICENSE.txt';
const hostFilterKeys = {processfilter:['targetprocessname','processexclusionlist'], fakenvapi:['forcexell']};
// Common Config.h pass-through entries in the supported OptiScaler hosts.
const defaultExcluded = new Set([
  'crashpad_handler','crashreport','crashreporter','crs-handler','crs-uploader','crs-video',
  'unitycrashhandler64','idtechlauncher','cefviewwing','ace-setup64','ace-service64','qtwebengineprocess',
  'platformprocess','bugsplathd64','bssndrpt64','pspcsdkappmgr','pspcsdkcore','pspcsdkstttts','pspcsdktelemetry',
  'pspcsdkui','pspcsdkupdatechecker','pspcsdkvoicechat','pspcsdkwebview','windhawk','vscodium','crash_reporter',
  'steamerrorreporter64','crashreportclient','edcefcrashpadprocess','edcefrenderprocess',
].map(name => name + '.exe'));
const hostKeys = {
  ...hostFilterKeys,
  plugins: ['path','loadasiplugins'], libraries: ['optidllpath','xefgpath','xellpath'],
  framegen: ['fginput','customfginput','fgoutput','fgnvngxreplacement','enabled'], inputs: ['enabledlssinputs','enablexessinputs','enableffxinputs','useffxinputs'],
};
const proofs = new Map();
const fail = message => Object.assign(new Error(message), {code:'errGraphicsRoute'});

function fingerprint(file, stat, cached) {
  const stamp = [stat.dev, stat.ino, stat.size, stat.ctimeMs, stat.mtimeMs].join(':');
  const proof = cached && proofs.get(file);
  if (proof && proof.stamp === stamp) return proof.sha;
  const sha = digest(file);
  if (cached) {
    if (proofs.size >= 128) proofs.delete(proofs.keys().next().value);
    proofs.set(file, {stamp, sha});
  }
  return sha;
}

function matches(file, item, cached) {
  if (!fs.existsSync(file)) return false;
  const stat = fs.statSync(file);
  return stat.isFile() && stat.size === item.size && fingerprint(file, stat, cached) === item.sha256;
}

function configText(file, keys = hostKeys) {
  const stat = fs.statSync(file);
  if (!stat.isFile() || stat.size === 0 || stat.size > 1024 * 1024) return null;
  const bytes = fs.readFileSync(file);
  // Both paired OptiScaler lineages read this file with CSimpleIniA.
  // Accept the same UTF-8 BOM that it strips; UTF-16 leaves embedded NULs.
  const text = new TextDecoder('utf-8', {fatal:true}).decode(bytes);
  return parseConfig(text,keys);
}

function parseConfig(text,keys,values) {
  if (/[\0]|\r(?!\n)/.test(text) || !/^\s*\[[^\]]+\]/m.test(text)) return null;
  // The field editor acts on the first section/key. A later duplicate can
  // leave the real host using a different value after an apparent success.
  const seen = new Set();
  let section;
  for (const line of text.split(/\r?\n/)) {
    const header = /^\s*\[([^\]]+)\](.*)$/.exec(line);
    if (header) {
      // SimpleIni accepts these section headers. The shared field editor
      // cannot round-trip them, and could append a second active section.
      if (header[1] !== header[1].trim() || header[2].trim()) return null;
      section = header[1].toLowerCase();
      if (Object.hasOwn(keys,section) && seen.has(section)) return null;
      seen.add(section);
    } else if (Object.hasOwn(keys,section)) {
      const key = line.split('=',1)[0].trim().toLowerCase();
      if (keys[section].includes(key) && line.includes('=')) {
        const name = section + '/' + key;
        if (seen.has(name)) return null;
        seen.add(name);
        values?.set(name,line.slice(line.indexOf('=') + 1).trim());
      }
    }
  }
  return text;
}

function defaultPath(text, section, key, dir, expected) {
  const value = getIni(text, section, key);
  // An explicitly empty MainDllPath resolves to the EXE directory. Only a
  // missing value or "auto" makes the host choose the OptiScaler subfolder.
  if (value === '' && section === 'Libraries' && key === 'OptiDllPath') return false;
  if (!value || value.toLowerCase() === 'auto') return true;
  return path.relative(path.join(dir,expected), path.resolve(dir,value.replace(/[\\/]/g,path.sep))) === '';
}

function acceptsProcess(text, exePath) {
  const process = path.basename(exePath).toLowerCase();
  const target = (getIni(text,'ProcessFilter','TargetProcessName') ?? 'auto').toLowerCase();
  const list = (getIni(text,'ProcessFilter','ProcessExclusionList') ?? 'auto').toLowerCase();
  const excluded = list === 'auto' ? defaultExcluded.has(process) : list.split('|').includes(process);
  return (target === 'auto' || target === process) && !excluded;
}

function acceptsFrameGenInput(text, exePath) {
  // ForceXeLL overrides both FGInput and FGOutput after reading [FrameGen].
  return acceptsProcess(text,exePath) && getIni(text,'fakenvapi','ForceXeLL')?.toLowerCase() !== 'true';
}

function hostFile(exePath, cached = true) {
  const bin = path.dirname(exePath);
  try {
    const config = safePath(bin,'OptiScaler.ini');
    if (!fs.existsSync(config) || pe.getBitness(exePath,{exeOnly:true}) !== 64) return null;
    const text = configText(config);
    if (!text || !acceptsFrameGenInput(text,exePath) || !defaultPath(text,'Plugins','Path',bin,'OptiScaler/plugins') ||
        !defaultPath(text,'Libraries','OptiDllPath',bin,'OptiScaler')) return null;
    let found;
    const imports = new Set(pe.getImports(exePath));
    for (const name of hostNames) {
      // DXGI/D3D12 are normal renderer entries; the stock installer also
      // explicitly supports winmm for Vulkan. An arbitrary alternate proxy
      // beside the game does not establish that it will be loaded.
      if (!['dxgi.dll','d3d12.dll','winmm.dll'].includes(name) && !imports.has(name)) continue;
      const file = safePath(bin,name);
      if (!fs.existsSync(file)) continue;
      const stat = fs.statSync(file);
      const host = stat.isFile() && hosts.get(stat.size);
      if (!host || fingerprint(file, stat, cached && !previewActive()) !== host.sha256) continue;
      if (found) return null;
      // Upstream's installer recommends winmm for Vulkan. Other proxy names
      // require a matching EXE import to identify a Vulkan loading path.
      const vulkanLoader = name === 'winmm.dll' || imports.has(name);
      found = {name, sha256:host.sha256, paired:!!host.legacy || host.sha256===pairedHost.sha256,
        ...(host.hostVersion && {hostVersion:host.hostVersion}),
        ...(host.bilingualHost && {bilingualHost:true}),
        ...(host.pluginFgInput && {pluginFgInput:true}),
        ...(host.legacyDynamicDlssg === false && {legacyDynamicDlssg:false}),
        ...(host.pluginFgInput && !host.vulkan && vulkanLoader && {vulkanLoader:true}),
        support:host.vulkan && vulkanLoader ? 'dx12-vulkan' : 'dx12'};
    }
    if (!found) return null;
    for (const item of intel) {
      const name = path.basename(item.path), rel = 'OptiScaler/' + name;
      const key = name === 'libxell.dll' ? 'XeLLPath' : 'XeFGPath';
      if (!defaultPath(text,'Libraries',key,bin,rel) || !matches(safePath(bin,rel),item,cached && !previewActive())) return null;
    }
    return found;
  } catch { return null; }
}
function detectHost(exePath,cached=true) { return hostFile(exePath,cached)?.support || null; }

function assertHostUnclaimed(gameDir, exePath, host) {
  const yanyun = require('./rtxmanager-yanyun');
  if (yanyun.isKitFile(host)) {
    const owner = yanyun.readOwners(gameDir, [path.dirname(host)]).get(require('./path-key').pathKey(host));
    if (owner) throw fail(owner + ' · ' + path.relative(gameDir, host));
  }
  const receipt = safePath(path.dirname(host), '.rtx-fg-v3/mfg-optiscaler-host.json');
  const owners = require('./sm86-native').externalOwners(gameDir, exePath, [{path:host}]);
  if (fs.existsSync(receipt) || owners.has(path.normalize(host).toLowerCase()))
    throw fail('RTXManager 正在管理此宿主，请先在其中还原。');
}

function assertNoOtherLoader(bin) {
  for (const name of [...hostNames, ...otherProxyNames, 'MFGUnlocker.asi', 'RTXMFG.asi']) {
    const file = safePath(bin,name);
    if (fs.existsSync(file) && ['MFGUnlocker.dll','MFG Unlocker','RTXMFG.dll'].some(id => pe.versionMentions(file,id)))
      throw fail('检测到已有 MFG 独立加载器，请先通过原管理工具恢复：' + name);
  }
  const plugins = safePath(bin,'OptiScaler/plugins');
  if (fs.existsSync(plugins)) {
    for (const name of fs.readdirSync(plugins)) {
      if (!name.toLowerCase().endsWith('.asi') || name.toLowerCase() === 'mfgunlocker.asi') continue;
      const file = safePath(plugins,name);
      if (pe.versionMentions(file,'MFG Unlocker') || pe.versionMentions(file,'RTXMFG.dll'))
        throw fail('检测到重复的 MFG 插件：' + name);
    }
  }
}

async function upscalerFields(gameDir, exePath, api, target, text) {
  const disabled = key => getIni(text,'Inputs',key)?.toLowerCase() === 'false';
  const dlss = ['EnableDlssInputs'], xess = ['EnableXeSSInputs'], fidelity = ['EnableFfxInputs','UseFfxInputs'];
  // All supported inputs default on. Only an explicitly disabled input may
  // require a change; leave every unrelated hook in the player's chosen state.
  if (![...dlss,...xess,...fidelity].some(disabled)) return [];
  const nativeDlss = api === 'vulkan' ? target.hasXeMfgDlssSrVk : target.hasXeMfgDlssSrDx12;
  const choices = nativeDlss ? [dlss] : [];
  if (choices.some(keys => !keys.some(disabled))) return [];
  if (api === 'vulkan' ? target.hasXeMfgVkUpscaler : target.hasXeMfgDx12Upscaler) {
    const scan = await require('./scan').scanGame(gameDir,exePath);
    const routes = require('../shared/install-routes');
    const present = api === 'vulkan' ? routes.nativeXeMfgVkUpscalerPresent : routes.nativeXeMfgDx12UpscalerPresent;
    for (const [pattern,keys] of [[/^libxess\.dll$/i,xess],[/^amd_fidelityfx_/i,fidelity]]) {
      if (present({...scan,upscalerFiles:scan.upscalerFiles.filter(file => pattern.test(file.name))})) choices.push(keys);
    }
  }
  if (choices.some(keys => !keys.some(disabled))) return [];
  return (choices[0] || []).filter(disabled).map(key => ['Inputs',key,'true']);
}

const runtimeName = item => item.archivePath.startsWith('Licenses/')
  ? 'OptiScaler/' + item.archivePath : item.archivePath;
const streamlineName = item => 'OptiScaler/streamline/' + path.basename(item.name);

function assertVacantHost(local) {
  for (const name of ['OptiScaler.ini', 'OptiScaler/OptiScaler.ini', 'OptiScaler.dll',
    'MFGUnlocker.asi', 'RTXMFG.asi', 'dlss5-feed.cfg', 'dlssg_sm86.ini', 'rtx-encore.jsonc',
    'renodx-mfgunlock.addon64', 'renodx-dlss5.addon64', 'renodx-dlss.addon64']) {
    if (fs.existsSync(local(name))) throw fail('已有宿主或其他插件，请先核对：' + name);
  }
  for (const name of [...hostNames, ...otherProxyNames]) {
    const file = local(name);
    if (fs.existsSync(file) && (hosts.has(fs.statSync(file).size) || pe.versionMentions(file, 'OptiScaler')))
      throw fail('已有未能核验的 OptiScaler 宿主：' + name);
  }
  const plugins = local('OptiScaler/plugins');
  if (fs.existsSync(plugins) && fs.readdirSync(plugins).some(name => /\.asi$/i.test(name)))
    throw fail('已有 ASI 插件，无法自动启用插件加载。请先核对 OptiScaler/plugins。');
}

function planHost({gameDir, exePath, api, current, old, local, sceneFeed, graphics, version}) {
  const bilingualHost = graphics.bilingualHost ?? old?.bilingualHost ?? !!current?.bilingualHost;
  const pack = paired.forEngine(version,bilingualHost);
  if (bilingualHost && !pack) throw fail('双语宿主仅适用于 MFG 1.7.3、1.8.0 和 1.8.1。');
  const fresh = !current;
  if (fresh && old) throw fail('已安装的 OptiScaler 宿主缺失或已变化，请先核对原安装。');
  if (fresh) assertVacantHost(local);
  const requested = graphics.hostEntry;
  if (requested !== undefined) {
    if (!pluginSettings.supports(version) || !hostNames.includes(requested))
      throw fail('所选 MFG 插件版本或宿主入口无效。');
    if (current && current.name !== requested)
      throw fail('当前游戏已有其他宿主入口，请保留原入口或先卸载并恢复。');
    if (!current && requested !== 'winmm.dll' && (api === 'vulkan' || !['dxgi.dll','d3d12.dll'].includes(requested)) &&
        !pe.getImports(exePath).includes(requested))
      throw fail('此游戏无法确认预设的宿主入口，请重新选择。');
  }
  const name = current?.name || requested || (api === 'vulkan' ? 'winmm.dll' : 'dxgi.dll');
  const dest = local(name), rel = path.relative(gameDir, dest);
  if (old?.hostUpgrade && old.hostUpgrade.rel !== rel) throw fail('配套宿主位置已变化，请先核对原安装。');
  if (old?.hostUpgrade) {
    const saved = paired.forEngine(old.providerVersion,old.bilingualHost);
    if (old.files?.[rel] !== current.sha256 || !!old.bilingualHost !== !!current.bilingualHost ||
        (saved && current.hostVersion !== paired.hostVersion(saved)))
      throw fail('配套宿主与安装记录不符，已保留现有文件。');
  }
  const manage = fresh || !!old?.hostUpgrade || !!graphics.upgradeHost;
  if (manage && !pack) throw fail('此引擎没有已核验的配套宿主，请重新选择 MFG Unlocker 版本。');
  // A 1.8.0 winmm proxy can load the paired replacement, even though that
  // old host cannot provide Vulkan input itself. Never infer a DXGI load.
  const upgradeVulkan = manage && current?.vulkanLoader && version === '1.8.1';
  if (api === 'vulkan' && (version === '1.8.0' || (current && current.support !== 'dx12-vulkan' && !upgradeVulkan)))
    throw fail('当前宿主不支持所选 Vulkan 路线，请选择 1.8.1 配套版本。');
  if (!old?.hostUpgrade && current?.pluginFgInput && graphics.upgradeHost &&
      compareVersionStrings(paired.hostVersion(pack), current.hostVersion) < 0)
    throw fail('当前宿主为 dashdogy ' + current.hostVersion + '，不自动降级已有宿主。');
  // Menu variants share a semantic version with the original proxy. Match
  // the exact binary before deciding whether a replacement is unnecessary.
  const compatible = pack && (current?.sha256 === paired.hostDll(pack).sha256 ||
    (current?.paired && pack.id === 'xemfg-opti-host'));
  if (!manage && !compatible && (sceneFeed || current.pluginFgInput || version.startsWith('1.8.') ||
      bilingualHost || current.bilingualHost))
    throw fail('现有 OptiScaler 宿主与所选 MFG 版本不匹配，请选择配套版本或先在原工具中还原。');
  const replace = manage && !compatible;
  assertHostUnclaimed(gameDir, exePath, dest);
  const hostUpgrade = old?.hostUpgrade || (replace ? {rel, original:current?.sha256 ?? null} : undefined);
  return {pack, dest, replace, hostUpgrade, manage, bilingualHost, fullRuntime:hostUpgrade?.original === null};
}

async function deploy({gameDir,exePath,api,apiLabel,bitness,target,graphics = {},old,local,copy,retireAdded,edit,checkedSource,
  manifest,sceneFeed,payloadDir,userDataDir,gpuName,nvidiaPresent}) {
  const current = hostFile(exePath, false);
  if (['bilingualHost','supplementFg'].some(key => graphics[key] !== undefined && typeof graphics[key] !== 'boolean'))
    throw fail('双语宿主和 MFG 补件仅可在插件模式下选择。');
  if (!sceneFeed) {
    const antiCheatWarning = require('./compatibility').hasAntiCheat(gameDir,exePath) || !!target?.antiCheatWarning;
    const issue = require('../shared/install-routes').xemfgOptiReason({...target,api,apiLabel,bitness,
      xeMfgOptiHost:current?.support || null,sceneFeedHost:!!current?.pluginFgInput,
      xeMfgVulkanUpgrade:!!current?.vulkanLoader,antiCheatWarning});
    if (issue) throw fail(issue);
    if (Object.keys(graphics).some(key=>!['upgradeHost','mfgPackageId','pluginSettings','hostEntry','bilingualHost','supplementFg'].includes(key)) ||
        (graphics.upgradeHost!==undefined && typeof graphics.upgradeHost!=='boolean'))
      throw fail('XeMFG 插件倍率由 OptiScaler 的游戏内菜单设置。');
  }
  const packageId = graphics.mfgPackageId !== undefined ? graphics.mfgPackageId : old?.mfgPackageId;
  const engines = require('./engine-packages');
  const selected = sceneFeed?.selected || await engines.xeMfgSelection(packageId,{payloadDir,userDataDir});
  const version = selected?.version || engine.version;
  assertNoOtherLoader(path.dirname(exePath));
  const host = planHost({gameDir,exePath,api,current,old,local,sceneFeed,graphics,version});
  if (!sceneFeed && (graphics.supplementFg ?? old?.supplementFg)) {
    // Hosted scene input was already re-scanned by mfg-scene-feed. Never
    // decide to add an SDK based on a stale game-page snapshot.
    const scanned = await require('./scan').scanGame(gameDir,exePath);
    const chosen = scanned?.chosen;
    if (!chosen || path.relative(chosen.path,exePath) !== '')
      throw fail('所选游戏程序不在当前扫描结果中，请重新选择。');
    target = {...chosen,api,apiLabel};
  }
  const supplement = pluginFiles.planSupplement({version,target,gpuName,nvidiaPresent,graphics,old,local,matches,
    managed:host.manage || !!old?.supplementFg});
  const prevEngine = old && engines.byVersion('mfg-universal',old.providerVersion,old.providerSha256,userDataDir);
  const migration = cfgPaths.planPluginMigration({gameDir,exePath,local,manifest,old,selected,prevEngine});
  const config = local('OptiScaler.ini');
  const configSha = current ? digest(config) : null;
  const template = paired.runtime.files.find(item => item.archivePath === 'OptiScaler.ini');
  const initial = current ? '' : fs.readFileSync(checkedSource(paired.runtime, template), 'utf8');
  const text = current ? configText(config) : parseConfig(initial, hostKeys);
  if (!text || !acceptsFrameGenInput(text,exePath)) throw fail('OptiScaler 配置或进程筛选不兼容。');
  const patch = pluginConfig.validated(graphics.pluginSettings,version,!!sceneFeed);
  let fields = paired.frameFields({api, version, sceneFeed:!!sceneFeed, vendor:sceneFeed?.vendor || 'xemfg',
    provider:pluginConfig.rawValue(text,'FrameGen','FGNvngxReplacement'), output:pluginConfig.rawValue(text,'FrameGen','FGOutput')});
  const privateOutput = paired.needsOutput(api,version,sceneFeed?.vendor || 'xemfg');
  const original = old?.shared?.[path.relative(gameDir,config)]?.fields?.find(field =>
    field.section === 'FrameGen' && field.key === 'FGNvngxReplacement');
  // If a downgrade retires an override, undo only the value we still own.
  if (old?.providerVersion === '1.8.1' && version !== '1.8.1' && original &&
      getIni(text,'FrameGen','FGNvngxReplacement') === original.value)
    fields.push(['FrameGen','FGNvngxReplacement',original.before ?? null]);
  if (!old) fields.push(['FrameGen','Enabled','true']);
  fields = pluginConfig.mergeHostFields(fields,{text,patch,version,api,old,vendor:sceneFeed?.vendor || 'xemfg'});
  if (!sceneFeed) fields.push(...await upscalerFields(gameDir,exePath,api,target,text));

  // Validate every source and destination before the first write. Identical
  // game files are reused without transferring their ownership to us.
  const queue = [];
  function add(dest, item, source, replaceHost = false) {
    const rel = path.relative(gameDir,dest);
    const owned = old?.files?.[rel];
    const exists = fs.existsSync(dest);
    if (exists && matches(dest,item,false)) return;
    if (exists && !owned && !replaceHost) throw fail('目标已由游戏或其他插件使用：' + rel);
    queue.push({dest,item,source,replaceHost,expectedBefore:exists ? (owned || current?.sha256) : null});
  }
  if (host.replace) {
    const dll = paired.hostDll(host.pack);
    add(host.dest,dll,checkedSource(host.pack,dll),!!current);
  }
  if (host.hostUpgrade) {
    for (const item of host.pack.files.filter(f=>f.path.endsWith('.txt'))) {
      add(local('OptiScaler/plugins/MFG-Unlocker-Host-'+path.basename(item.path)),item,checkedSource(host.pack,item));
    }
  }
  if (host.fullRuntime) {
    for (const item of paired.runtime.files) {
      if (item !== template) add(local(runtimeName(item)),item,checkedSource(paired.runtime,item));
    }
  }
  const companions = sceneFeed?.selected.streamlineEntries || [];
  for (const entry of companions) add(local(streamlineName(entry)),entry.item,entry.src);
  // DLSSG presentation needs a private Streamline stack even when the frames
  // are generated by XeMFG. A scene package can already supply the interposer.
  if (privateOutput) {
    for (const {name,item,pack} of paired.outputFiles) {
      const companion = companions.find(entry => streamlineName(entry) === name);
      if (companion) {
        if (companion.item.sha256 !== item.sha256) throw fail('场景输入补件与宿主运行库不匹配。');
      } else add(local(name),item,checkedSource(pack,item));
    }
  }
  add(local(plugin),selected || engine.files[0],selected?.filePath || checkedSource(engine,engine.files[0]));
  add(local(notice),license.files[0],selected?.noticePath && matches(selected.noticePath,license.files[0],false)
    ? selected.noticePath : checkedSource(license,license.files[0]));

  pluginFiles.enqueue(supplement,{local,checkedSource,add,matches});
  const pluginMenuDefaults = text => pluginFiles.menuDefaults({text,bilingualHost:host.bilingualHost,supplement,old});
  const menuPlan = pluginConfig.planMenu({local,selected,migration,patch,old,
    defaults:pluginSettings.supports(version) || old?.pluginMenu ? pluginMenuDefaults : []});
  const receipt = {
    providerDir:path.relative(gameDir, local('OptiScaler/plugins')), providerVersion:version,
    ...(host.bilingualHost && {bilingualHost:true}), ...supplement.record,
    ...(packageId && {mfgPackageId:packageId,providerSha256:selected.sha256}),
    hostUpgrade:host.hostUpgrade, privateOutput, ...migration.record, ...menuPlan?.record,
    ...(sceneFeed && {useOptiScaler:true, version, vendor:sceneFeed.vendor,
      streamlineInstalled:sceneFeed.needsStreamline, xeMfgInstalled:sceneFeed.vendor === 'xemfg'}),
  };
  manifest.graphicsRoute = receipt;
  for (const {dest,item,source,replaceHost,expectedBefore} of queue) {
    await copy(source,dest,item.sha256,replaceHost,expectedBefore);
    if (!matches(dest,item,false)) throw fail('部署后组件指纹不匹配：' + path.basename(dest));
  }
  await pluginFiles.retire(supplement,{gameDir,local,manifest,retireAdded});
  if (!pluginFiles.present(receipt,local,matches,false))
    throw fail('部署后无法核验 MFG 补件。');
  if (old?.hostUpgrade && !!old.bilingualHost !== host.bilingualHost) {
    const previous = paired.forEngine(old.providerVersion,old.bilingualHost);
    for (const item of previous?.files || []) {
      if (item.path.endsWith('.txt') && !host.pack.files.some(file => path.basename(file.path) === path.basename(item.path)))
        await retireAdded(local('OptiScaler/plugins/MFG-Unlocker-Host-'+path.basename(item.path)),item.sha256);
    }
  }
  if (old?.privateOutput && !privateOutput) {
    for (const {name,item} of paired.outputFiles) await retireAdded(local(name),item.sha256);
  }
  await edit(config, initial, fields, true, 'utf8', configSha);
  const detected = hostFile(exePath,false);
  if (!detected || detected.sha256 !== (host.replace ? paired.hostDll(host.pack).sha256 : current.sha256))
    throw fail('安装后无法核验 OptiScaler 宿主和配套运行库。');
  await migration.commit();
  await menuPlan?.commit(manifest,gameDir);
  return receipt;
}

function inspect(gameDir,manifest,userDataDir) {
  const exePath = safePath(gameDir,manifest.game.exe), bin = path.dirname(exePath);
  const detected = hostFile(exePath);
  const receipt = manifest.graphicsRoute;
  const sceneFeed = !!receipt?.useOptiScaler;
  const state = {route:manifest.route,exePath,filesPresent:false,providerVersion:undefined,enabled:null,mfgPackageId:receipt?.mfgPackageId,
    ...(detected?.hostVersion && {hostVersion:detected.hostVersion}),
    ...(receipt?.bilingualHost && {bilingualHost:true}),
    ...(receipt?.supplementFg && {supplementFg:true,supplementPlan:receipt.supplementPlan,
      ...(receipt.supplementManual && {supplementManual:receipt.supplementManual})}),
    ...(sceneFeed && {useOptiScaler:true,vendor:receipt.vendor,streamlineInstalled:receipt.streamlineInstalled,
      xeMfgInstalled:receipt.xeMfgInstalled,controlRel:receipt.controlRel})};
  try {
    if (receipt?.supplementFg) pluginFiles.checkReceipt(gameDir,manifest);
    const rel=path.relative(gameDir,safePath(bin,plugin));
    const saved=require('./engine-packages').byVersion('mfg-universal',receipt?.providerVersion,receipt?.providerSha256 || receipt?.files?.[rel],userDataDir);
    const present = (!state.mfgPackageId || !!saved) && matches(safePath(bin,plugin),saved || engine.files[0],true);
    if (present) state.providerVersion = saved?.version || engine.version;
    state.upgradeHost = !!receipt?.hostUpgrade;
    const text = configText(safePath(bin,'OptiScaler.ini'));
    const pair = paired.forEngine(state.providerVersion,receipt?.bilingualHost);
    state.filesPresent = !!detected && (manifest.game.api !== 'vulkan' || detected.support === 'dx12-vulkan') && present &&
      matches(safePath(bin,notice),license.files[0],true) &&
      (!receipt?.hostUpgrade || (receipt.hostUpgrade.rel === path.relative(gameDir,safePath(bin,detected.name)) &&
        receipt.files?.[receipt.hostUpgrade.rel] === detected.sha256)) &&
      !!detected.bilingualHost === !!receipt?.bilingualHost &&
      (!receipt?.bilingualHost || !!pair && detected.sha256 === paired.hostDll(pair).sha256) &&
      pluginFiles.present(receipt,name => safePath(bin,name),matches,!previewActive()) &&
      (!sceneFeed || (pair && detected.hostVersion === paired.hostVersion(pair) && saved?.capabilities?.sceneFeed &&
        (manifest.game.api !== 'vulkan' || saved.capabilities.sceneFeedVulkan))) &&
      (!receipt?.privateOutput || paired.outputFiles.every(({name,item}) => matches(safePath(bin,name),item,true))) &&
      (!receipt?.streamlineInstalled || !!saved?.streamlineFiles?.every(item => matches(safePath(bin,streamlineName(item)),item,true))) &&
      (receipt?.hostUpgrade?.original !== null || paired.runtime.files.every(item =>
        item.archivePath === 'OptiScaler.ini' || matches(safePath(bin,runtimeName(item)),item,true)));
    if (text) {
      state.enabled = getIni(text,'FrameGen','Enabled')?.toLowerCase() === 'true';
      const fields = paired.frameFields({api:manifest.game.api, version:receipt.providerVersion, sceneFeed,
        vendor:receipt.vendor || 'xemfg', provider:pluginConfig.rawValue(text,'FrameGen','FGNvngxReplacement')});
      const portable = state.filesPresent && pluginSettings.supports(state.providerVersion);
      if (portable) {
        try { Object.assign(state,pluginConfig.inspect(bin,text,saved,detected.name)); }
        catch (error) { state.error = error.message; }
      }
      if (!state.error && !fields.every(([section,key,value]) => {
        if (portable && key === 'FGOutput' && manifest.game.api !== 'vulkan') return true;
        if (portable && key === 'FGNvngxReplacement' && receipt.vendor === 'nvidia') return true;
        return pluginConfig.rawValue(text,section,key).toLowerCase() === value.toLowerCase();
      })) state.error = 'OptiScaler 的插件加载、帧生成输入或输出已变化。';
    }
  } catch { /* An externally removed or edited host needs a fresh preparation. */ }
  return state;
}

module.exports = {hostFile, detectHost, assertHostUnclaimed, deploy, inspect, matches, defaultPath, configText,
  parseConfig, hostFilterKeys, acceptsProcess, acceptsFrameGenInput, ...cfgPaths.createSharedConfigHandlers('xemfg-optiscaler')};
