'use strict';

// Pair verified MFG engine identities with pinned builds. Never infer a
// host from an archive label or follow a floating nightly tag at install time.
const {packs} = require('./runtime-catalog.json');
const runtime = packs.find(pack => pack.id === 'mfg-opti-runtime');
const {MFG_HOST_PACKS,MFG_BILINGUAL_HOST_PACKS} = require('../shared/game-version-policy');
const isBilingual = pack => Object.values(MFG_BILINGUAL_HOST_PACKS).includes(pack?.id);
const hostPacks = packs.filter(pack => Object.values(MFG_HOST_PACKS).includes(pack.id));
const bilingualPacks = packs.filter(isBilingual);
const hostDll = pack => pack.files.find(item => item.path.endsWith('/OptiScaler.dll'));
const hostVersion = pack => 'mfgunlocker-v' + pack.version.replace(/^MFG /,'').split(' ')[0];
function forEngine(version, bilingual = false) {
  const map = bilingual ? MFG_BILINGUAL_HOST_PACKS : MFG_HOST_PACKS;
  return (bilingual ? bilingualPacks : hostPacks).find(pack => pack.id === map[version]);
}

const sl = packs.find(p => p.id === 'sl-modern');
const fg = packs.find(p => p.id === 'fg-modern');
const outputFiles = [
  ...['sl.interposer.dll','sl.common.dll','sl.dlss_g.dll','sl.reflex.dll','sl.pcl.dll','nvngx_dlssg.dll']
    .map(name => [name,name]),
  ['THIRD_PARTY_NOTICES.md','NeuralFrame-Streamline-NOTICES.md'],
  ['nvngx_dlss.license.txt','NeuralFrame-NVIDIA-LICENSE.txt'],
  ['reflex.license.txt','NeuralFrame-Reflex-LICENSE.txt'],
].map(([source,name]) => {
  const pack = source === 'nvngx_dlssg.dll' ? fg : sl;
  const item = pack.files.find(file => file.path.endsWith('/'+source));
  return {pack, item, name:'OptiScaler/streamline/'+name};
});

function needsOutput(api, version, vendor) {
  return vendor === 'nvidia' || (api === 'vulkan' && version === '1.8.1');
}

function requiredPacks(config, target) {
  const id = config.graphics?.mfgPackageId;
  const clean = target?.hasOptiScalerConfig === false && !target.xeMfgOptiHost && !target.optiFgHost;
  const manage = clean || config.managedHost || config.graphics?.upgradeHost;
  let version = '1.7.2';
  if (id) {
    if (!config.userDataDir) return [];
    const library = new (require('./component-library').ComponentLibrary)(config.userDataDir);
    const metadata = require('./engine-packages').describe('mfg-universal', library.package(id), config.userDataDir);
    if (!metadata.compatible) return [];
    version = metadata.version;
  }
  const pack = forEngine(version,config.graphics?.bilingualHost ?? !!target?.xeMfgBilingualHost);
  if (!pack) return [];
  const vendor = config.graphics?.useOptiScaler
    ? require('../shared/install-routes').sceneFeedGpuPlan({name:config.gpuName,nvidiaPresent:config.nvidiaPresent}).vendor
    : 'xemfg';
  return [
    ...(manage ? [pack.id] : []),
    ...(clean || config.managedHost?.original === null ? [runtime.id] : []),
    ...(needsOutput(target?.api,version,vendor) ? [sl.id,fg.id] : []),
    ...(manage || config.managedSupplement ? require('./mfg-plugin-files').requiredPacks(version,target,config) : []),
  ];
}

// Direct XeFG on Vulkan is exclusive to the old host. On 1.8.1 DLSSG
// presents the frames while MFGUnlocker supplies the Xe generator. RTX with
// an automatic provider must explicitly select the real NVIDIA generator.
function frameFields({api, version, sceneFeed, vendor, provider, output}) {
  const vulkanXe = api === 'vulkan' && version === '1.8.1' &&
    (vendor === 'xemfg' || output?.toLowerCase() === 'xefg');
  const nvidia = sceneFeed && vendor === 'nvidia' && !vulkanXe;
  const fields = [
    ['Plugins', 'LoadAsiPlugins', 'true'],
    ['FrameGen', 'FGInput', sceneFeed ? 'Plugin' : 'Upscaler'],
    ['FrameGen', 'FGOutput', nvidia || vulkanXe ? 'DLSSG' : 'XeFG'],
  ];
  if (sceneFeed) fields.push(['FrameGen', 'CustomFGInput', 'MFGUnlocker']);
  if (vulkanXe) fields.push(['FrameGen', 'FGNvngxReplacement', 'MFGUnlocker']);
  else if (nvidia && version === '1.8.1' && (!provider || provider.toLowerCase() === 'auto'))
    fields.push(['FrameGen', 'FGNvngxReplacement', 'None']);
  return fields;
}

module.exports = {runtime, needsOutput, outputFiles, hostPacks, bilingualPacks, hostDll, hostVersion, isBilingual, forEngine, requiredPacks, frameFields};
