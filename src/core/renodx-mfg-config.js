'use strict';

const path = require('node:path');
const { fs } = require('./preview-fs');
const ini = require('./feeder-config');
const { defaults, choices, parse, effective, legacyPack, legacyVersion, latestVersion, steamMiles } = require('../shared/renodx-mfg');

const main = 'MFGAdaUnlock.ini';
const core = 'MFGUnlock-Core.ini';
const section = 'RenoDX.MFGUnlock';
const mainFields = [
  ['XeFG','Multiplier','xeMultiplier'],
  ['DLSSG','AddFrameGeneration','addFrameGeneration'],
  ['SceneFeed','Dlss','sceneDlss'],
  ['SceneFeed','DlssMode','dlssMode'],
  ['DLSS5','Enabled','neural'],
  ['DLSS5','Scale','neuralScale'],
  ['Overlay','PerfOverlay','perfOverlay'],
  ['Panel','Language','language'],
];
const sceneFields = [
  ['SceneFeed','FrameGeneration','sceneFrameGeneration'],
  ['SceneFeed','Force','sceneForce'],
  ['SceneFeed','Jitter','sceneJitter'],
];
const coreFields = [
  ['ForceMultiplier','multiplier'], ['DynamicMFG','dynamic'],
  ['DynamicMaxMultiplier','dynamicMax'], ['DynamicTargetFPS','targetFps'],
  ['ReflexSourceFpsCap','fpsCap'], ['RuntimeSelectionMode','runtimeSource'],
  ['DlssSuperResolutionPreset','srPreset'], ['DlssRayReconstructionPreset','rrPreset'],
  ['DlssFrameGenerationPreset','fgPreset'], ['HDRCompatibilityMode','hdrMode'],
].map(([key, name]) => [section, key, name]);

function read(file, fields) {
  if (!fs.existsSync(file)) return {text:'', sha256:null};
  const data = require('./optional-graphics').readConfig(file);
  if (data.encoding === 'utf8' && data.text.includes('\ufffd')) throw Error('配置文件包含无法识别的字符：' + path.basename(file));
  // Reject ambiguous keys before preview. ReShade and the standalone parser
  // can disagree on whether the first or last occurrence wins.
  const known = new Set(fields.map(([s,k]) => (s+'/'+k).toLowerCase()));
  const seen = new Set();
  let current = '';
  for (const line of data.text.split(/\r?\n/)) {
    const header = /^\s*\[([^\]]+)\]\s*$/.exec(line);
    if (header) current = header[1].toLowerCase();
    const field = /^\s*([^;#=\s][^=]*?)\s*=/.exec(line);
    if (!field) continue;
    const key = current + '/' + field[1].toLowerCase();
    if (known.has(key) && seen.has(key)) throw Error('配置文件包含重复参数：' + path.basename(file) + ' · ' + field[1]);
    seen.add(key);
  }
  return data;
}
function raw(text, group, key) {
  return ini.getIni(text, group, key)?.replace(/\s*[;#].*$/, '').trim().replace(/^(\d+)\.0+$/, '$1').toLowerCase();
}
function readSettings(local) {
  const primary = read(local(main), [...mainFields, ...sceneFields, ['Backend','Selected'], ['DLSSG','XmxGenerator']]);
  const secondary = read(local(core), [...coreFields, [section,'Enabled']]);
  const result = {};
  function decode(text, fields) {
    for (const [group, key, name] of fields) {
      const value = raw(text, group, key);
      if (!value) continue;
      const parsed = choices[name].find(choice => String(choice).toLowerCase() === value ||
        (typeof choice === 'boolean' && String(Number(choice)) === value));
      if (parsed !== undefined) result[name] = parsed;
    }
  }
  decode(primary.text,mainFields);
  decode(primary.text,sceneFields);
  decode(secondary.text,coreFields);
  const backend = raw(primary.text,'Backend','Selected');
  if (backend === 'xemfg') result.renoEngine = 'cuda';
  else if (backend === 'dlssg') result.renoEngine = raw(primary.text,'DLSSG','XmxGenerator') === '1' ? 'xmx' : 'dlssg';
  return {
    primary, secondary, values:result,
    enabled:!['0','false'].includes(raw(secondary.text,section,'Enabled')),
    modelPath:ini.getIni(primary.text,'DLSS5','RuntimePath')?.trim(),
  };
}
function settings(current, old, patch) {
  // An empty ID used to select 2.0.0. Keep that installation pinned until
  // the user explicitly selects the recommended build again.
  const previous = old && {entry:old.proxy, milesRuntimePair:!!old.milesRuntimePair,
    renoPackageId:old.renoPackageId || (old.providerVersion === legacyVersion ? legacyPack : '')};
  return {...defaults, ...current.values, ...previous, ...parse(patch)};
}
function outputField(current,group,key,value) {
  const comment = ini.getIni(current.text,group,key)?.match(/\s*[;#].*$/)?.[0] || '';
  return [group,key,String(typeof value === 'boolean' ? Number(value) : value) + comment];
}
function outputFields(fields, options, current) {
  return fields.map(([group,key,name]) => outputField(current,group,key,options[name]));
}
async function writeSettings(local, edit, current, settings, target, build, previous, fresh) {
  const g = effective(settings, target);
  const primary = [
    outputField(current.primary,'Backend','Selected',g.renoEngine === 'cuda' ? 'XeMFG' : 'DLSSG'),
    outputField(current.primary,'DLSSG','XmxGenerator',g.renoEngine === 'xmx'),
    ...outputFields(mainFields,g,current.primary),
  ];
  const secondary = [outputField(current.secondary,section,'Enabled',true), ...outputFields(coreFields,g,current.secondary)];
  if (build.version === latestVersion) {
    primary.push(...outputFields(sceneFields,g,current.primary));
  } else {
    // Downgrading restores only our untouched edits. Leave manually edited
    // 2.1 settings and comments intact for a later upgrade.
    for (const [section,key] of sceneFields) {
      const saved = previous?.fields?.find(field => field.section === section && field.key === key);
      if (saved && ini.getIni(current.primary.text,section,key) === saved.value)
        primary.push([section,key,saved.before]);
    }
  }
  if (fresh && steamMiles(target) && g.renoEngine !== 'cuda' && !current.secondary.sha256 &&
      [undefined,'1'].includes(raw(current.primary.text,'DLSSG','AutoEarlyLoad')))
    secondary.push(['MFGUNLOCK','EarlyLoad','1']);
  await edit(local(main), '', primary, true, 'utf8', current.primary.sha256);
  await edit(local(core), '', secondary, true, 'utf8', current.secondary.sha256);
}

module.exports = {main, core, readSettings, settings, writeSettings};
