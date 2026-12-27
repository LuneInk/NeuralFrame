'use strict';

// Settings portable between verified MFG Unlocker plugins. File paths, plugin
// names, loading switches, input selection, language and keys stay on the PC.
const versions = ['1.7.3', '1.8.0', '1.8.1'];
const entries = ['dxgi.dll', 'winmm.dll', 'version.dll', 'dbghelp.dll', 'd3d12.dll', 'wininet.dll', 'winhttp.dll'];
const tri = ['auto', 'true', 'false'];
const ratios = ['auto', '1', '2', '3', '4', '5'];
const overrides = ['auto', '0', '1', '2', '3', '4', '5'];
const field = (section, key, values, min) => ({section, key, values, ...(min !== undefined && {min})});
const specs = {
  enabled: field('FrameGen', 'Enabled', tri),
  output: field('FrameGen', 'FGOutput', ['auto', 'DLSSG', 'XeFG', 'FSRFG', 'NoFG']),
  provider: field('FrameGen', 'FGNvngxReplacement', ['auto', 'None', 'MFGUnlocker', 'FFX']),
  dlssCount: field('DLSSG', 'InterpolationCount', ratios),
  xeCount: field('XeFG', 'InterpolationCount', ratios),
  xeDynamic: field('XeFG', 'DynamicMFG', tri),
  xeTarget: field('XeFG', 'FramerateTargetDMFG', ['auto'], 10),
  xeRounding: field('XeFG', 'RoundingDMFG', ['auto', '0', '1', '2']),
  xeAllow1x: field('XeFG', 'DynamicAllow1X', tri),
  xeTargetAsCap: field('XeFG', 'TargetAsCapDMFG', tri),
  dlssOverrideDynamic: field('DLSSG', 'OverrideForceDMFG', tri),
  dlssDynamic: field('DLSSG', 'ForceDMFG', tri),
  dlssTarget: field('DLSSG', 'FramerateTargetDMFG', ['auto'], 0),
  reflexMarkers: field('DLSSG', 'UseGamesReflexMarkers', tri),
  dlssOverride: field('DLSSG', 'OverrideInterpolationCount', overrides),
  xeOverride: field('XeFG', 'OverrideInterpolationCount', overrides),
  limit: field('Framerate', 'FramerateLimit', ['auto'], 0),
  sceneEnabled: field('SceneFeed', 'Enabled', ['1', '0']),
  sceneDlss: field('SceneFeed', 'Dlss', ['1', '0']),
  sceneMode: field('SceneFeed', 'OptiDlssMode', ['auto', 'dlaa', 'quality', 'balanced', 'performance', 'ultra_performance']),
  sceneJitter: field('SceneFeed', 'Jitter', ['1', '0']),
};
const isScene = key => specs[key]?.section === 'SceneFeed';
const supports = version => versions.includes(version);
const supportsScene = version => version === '1.8.0' || version === '1.8.1';

// Sliders persist six decimal places. Keep the exact decimal representation,
// without accepting exponents, signed values or rounding to a display preset.
function normalize(key, input) {
  if (!Object.hasOwn(specs, key) || typeof input !== 'string') return null;
  const {values, min} = specs[key];
  let value = input.toLowerCase();
  if (min !== undefined && /^(?:0|[1-9]\d{0,3})(?:\.\d{1,6})?$/.test(value) &&
      Number(value) >= min && Number(value) <= 1000)
    return value.includes('.') ? value.replace(/0+$/, '').replace(/\.$/, '') : value;
  if (values === tri) {
    if (value === '1') value = 'true';
    if (value === '0') value = 'false';
  }
  if (isScene(key)) {
    if (value === 'true' || value === 'on') value = '1';
    if (value === 'false' || value === 'off') value = '0';
    if (value === 'ultraperformance') value = 'ultra_performance';
  }
  return values.find(v => v.toLowerCase() === value) ?? null;
}

function visible(key, values, input) {
  const dlss = values.output === 'DLSSG', xe = values.output === 'XeFG';
  switch (key) {
    case 'sceneMode': case 'sceneJitter': return input === 'MFGUnlocker' && values.sceneDlss === '1';
    case 'sceneEnabled': case 'sceneDlss': return input === 'MFGUnlocker';
    case 'provider': case 'dlssCount': case 'reflexMarkers': case 'dlssOverrideDynamic': return dlss;
    case 'dlssDynamic': return dlss && values.dlssOverrideDynamic === 'true';
    case 'dlssTarget': return dlss && values.dlssOverrideDynamic === 'true' && values.dlssDynamic === 'true';
    case 'xeTarget': case 'xeRounding': case 'xeAllow1x': case 'xeTargetAsCap':
      return xe && values.xeDynamic === 'true';
    case 'xeCount': case 'xeDynamic': return xe;
    case 'xeOverride': return input === 'XeFG';
    case 'dlssOverride': return dlss || input === 'DLSSG' || input === 'NvngxFG';
    default: return true;
  }
}

function parse(value, {capture = false, scene = true, version} = {}) {
  if (value === undefined) return {};
  if (!value || typeof value !== 'object' || Object.getPrototypeOf(value) !== Object.prototype)
    throw Error('MFG 插件预设参数无效。');
  const result = {};
  for (const [key, raw] of Object.entries(value)) {
    if (capture && (!Object.hasOwn(specs, key) || raw === 'custom' || raw === undefined)) continue;
    const item = normalize(key, raw);
    if (item === null) throw Error('MFG 插件预设参数无效。');
    if (isScene(key) && !scene) throw Error('场景输入参数仅适用于 MFG 场景输入插件。');
    if (version !== undefined && (!supports(version) ||
        ((isScene(key) || (key === 'provider' && item === 'MFGUnlocker')) && !supportsScene(version))))
      throw Error('所选 MFG 插件版本不支持这些预设参数。');
    result[key] = item;
  }
  return result;
}

function capture(values, input, version) {
  const result = {};
  if (!supports(version)) return result;
  for (const [key, raw] of Object.entries(values || {})) {
    if (!Object.hasOwn(specs, key) || !visible(key, values, input)) continue;
    const value = normalize(key, raw);
    if (value === null || (!supportsScene(version) && (isScene(key) || (key === 'provider' && value === 'MFGUnlocker')))) continue;
    result[key] = value;
  }
  return result;
}

function summary(values) {
  const xe = values.output === 'XeFG', dlss = values.output === 'DLSSG';
  const disabled = values.enabled === 'false' || values.output === 'NoFG' || values.sceneEnabled === '0';
  const dynamic = xe ? values.xeDynamic === 'true' : dlss &&
    values.dlssOverrideDynamic === 'true' && values.dlssDynamic === 'true';
  const count = xe ? values.xeCount : dlss ? values.dlssCount : undefined;
  const target = dynamic ? (xe ? values.xeTarget : values.dlssTarget) : undefined;
  return {disabled, dynamic, count:/^[1-5]$/.test(count) ? Number(count) + 1 : null,
    target:target && target !== 'auto' && target !== 'custom' ? target : null};
}

module.exports = {entries, specs, isScene, supports, supportsScene, normalize, visible, parse, capture, summary};
