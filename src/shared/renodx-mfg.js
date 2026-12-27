'use strict';

// The editor, preset reader and installer use the same set of published
// controls. No INI section, DLL path or arbitrary option comes from a preset.
const route = 'mfg-renodx-standalone';
const legacyPack = 'mfg-renodx-standalone-200';
const latestVersion = '2.1.1';
const legacyVersion = '2.0.0';
const rates = Object.freeze([0,60,90,100,120,138,144,165,180,200,240,300,360]);
const multipliers = Object.freeze([0,2,3,4,5,6]);
const entries = ['dxgi.dll','version.dll','winmm.dll','dinput8.dll','d3d12.dll','d3d11.dll'];
const choices = Object.freeze({
  entry:['auto', ...entries], renoEngine:['dlssg','xmx','cuda'], multiplier:multipliers,
  xeMultiplier:[2,3,4,5,6], dynamic:[false,true], dynamicMax:multipliers, targetFps:rates, fpsCap:rates,
  addFrameGeneration:[false,true], sceneDlss:[false,true],
  sceneFrameGeneration:[false,true], sceneForce:[false,true], sceneJitter:[false,true], milesRuntimePair:[false,true],
  dlssMode:['dlaa','quality','balanced','performance','ultra_performance'],
  neural:[false,true], neuralScale:[100,75,50,25], runtimeSource:[0,1,2],
  srPreset:[0,10,11,12,13], rrPreset:[0,4,5,6], fgPreset:[0,1,2,3], hdrMode:[0,1,2,3],
  perfOverlay:[false,true], language:['auto','zh-CN','en','ja','ko','ru','fr','es','pt-BR','uk']
});
const defaults = Object.freeze({
  entry:'auto', renoEngine:'dlssg', multiplier:0, xeMultiplier:4, dynamic:false, dynamicMax:0,
  targetFps:0, fpsCap:0, addFrameGeneration:false, sceneDlss:true, dlssMode:'performance',
  sceneFrameGeneration:true, sceneForce:false, sceneJitter:true, milesRuntimePair:false,
  neural:false, neuralScale:100, runtimeSource:0, srPreset:0, rrPreset:0, fgPreset:0,
  hdrMode:0, perfOverlay:false, language:'auto', renoPackageId:''
});

function parse(value = {}) {
  if (!value || typeof value !== 'object' || Array.isArray(value) || Object.getPrototypeOf(value) !== Object.prototype)
    throw Error('RenoDX 独立版参数格式无效。');
  const settings = {};
  for (const [key, field] of Object.entries(value)) {
    if (key === 'renoPackageId' ? typeof field !== 'string' || (field !== '' && field !== legacyPack && !/^[a-f0-9]{64}$/.test(field))
      : !Object.hasOwn(choices,key) || !choices[key].includes(field))
      throw Error('RenoDX 独立版参数无效：' + key);
    settings[key] = field;
  }
  return settings;
}

function steamMiles(target) { return target?.steamMiles === true && target.apiLabel === 'DirectX 12' && target.api !== 'vulkan'; }
function canPair(target) {
  return steamMiles(target) && hasFg(target) && target.milesPairAvailable === true;
}
function entriesFor(target) {
  if (target?.api === 'vulkan') return ['winmm.dll','version.dll'];
  const preferred = steamMiles(target) ? ['d3d12.dll', ...entries.filter(name=>name !== 'd3d12.dll')] : entries;
  return preferred.filter(name => name !== 'd3d11.dll' && name !== 'd3d12.dll' ||
    (target?.apiLabel === 'DirectX 11' ? name === 'd3d11.dll' : name === 'd3d12.dll'));
}
function hasFg(target) { return !!(target?.hasNativeDlssFg || target?.hasGameStreamlineFg); }
function canAddDlss(target) { return !hasFg(target) && !target?.hasNativeDlss && !target?.hasGameStreamline; }

// Keep the inactive draft values available when switching back in the UI.
// Serialize only effective settings to avoid enabling a second frame generator.
function effective(value, target) {
  const g = {...defaults, ...parse(value)};
  const cuda = g.renoEngine === 'cuda';
  if (g.renoEngine !== 'dlssg') { g.dynamic = false; g.fgPreset = 0; }
  if (target?.api === 'vulkan' || target?.apiLabel === 'DirectX 11') g.dynamic = false;
  if (!g.dynamic) { g.dynamicMax = 0; g.targetFps = 0; }
  if (g.dynamic || cuda) { g.multiplier = 0; g.fpsCap = 0; }
  if (cuda) { g.runtimeSource = 0; g.srPreset = 0; g.rrPreset = 0; }
  if (hasFg(target)) g.addFrameGeneration = false;
  if (cuda || !canAddDlss(target)) g.sceneDlss = false;
  const scene = g.addFrameGeneration && g.renoPackageId !== legacyPack;
  if (!scene || cuda || !canAddDlss(target)) g.sceneFrameGeneration = true;
  if (!scene) g.sceneForce = false;
  if (!scene || !g.sceneDlss) g.sceneJitter = true;
  return g;
}

function plan(value, target) {
  const g = effective(value, target);
  const input = hasFg(target) ? 'native' : target?.hasGameStreamline ? 'streamline' :
    target?.hasNativeDlss ? 'dlss' : 'scene';
  const privateFg = g.addFrameGeneration && (input === 'dlss' || input === 'scene');
  return {
    input, privateFg, privateSr:privateFg && g.sceneDlss, intel:g.renoEngine !== 'dlssg',
    entry:g.entry === 'auto' ? entriesFor(target)[0] : g.entry,
  };
}
module.exports = {route, legacyPack, latestVersion, legacyVersion, steamMiles, canPair, defaults, choices, parse, effective, plan, entriesFor, hasFg, canAddDlss};
