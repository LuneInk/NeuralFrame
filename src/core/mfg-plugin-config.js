'use strict';

const crypto = require('node:crypto');
const {fs} = require('./preview-fs');
const ini = require('./feeder-config');
const cfg = require('./mfg-config-paths');
const settings = require('../shared/mfg-plugin-settings');

const hash = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const fail = message => Object.assign(Error(message), {code:'errGraphicsRoute'});
const hostKeys = {framegen:['fginput','customfginput']};
const menuKeys = {overlay:['language'],scenefeed:['streamlinepath','driverfiles']};
for (const [id,spec] of Object.entries(settings.specs)) {
  const keys = settings.isScene(id) ? menuKeys : hostKeys;
  (keys[spec.section.toLowerCase()] ??= []).push(spec.key.toLowerCase());
}

function check(text, keys) {
  // A newly created menu may contain only comments or be completely empty.
  const source = keys === menuKeys ? text + '\n[__end__]' : text;
  const values = new Map();
  if (!require('./xemfg-optiscaler').parseConfig(source,keys,values))
    throw fail('MFG 插件配置含重复设置或无法解析，请检查后重新读取。');
  return values;
}
function rawValue(source,section,key) {
  const value = source instanceof Map ? source.get((section+'/'+key).toLowerCase()) : ini.getIni(source,section,key);
  return value?.split(/\s+[;#]/,1)[0].trim() || '';
}
const valueOf = (text,id) => {
  const {section,key} = settings.specs[id];
  const value = rawValue(text,section,key);
  if (!value) return settings.isScene(id) && id !== 'sceneMode' ? '1' : 'auto';
  return settings.normalize(id,value) ?? 'custom';
};

function read(text, menu, version) {
  // Collect the approved host keys in one pass, including for large INIs.
  const host = check(text,hostKeys);
  const overlay = settings.supportsScene(version) ? check(menu,menuKeys) : null;
  const input = rawValue(host,'FrameGen','FGInput').toLowerCase() || 'auto';
  const pluginInput = input === 'plugin' && rawValue(host,'FrameGen','CustomFGInput').toLowerCase() === 'mfgunlocker'
    ? 'MFGUnlocker' : ['auto','NoFG','Upscaler','DLSSG','NvngxFG','FSRFG','FSRFG30','XeFG']
      .find(name => name.toLowerCase() === input) || 'custom';
  const pluginSettings = {};
  for (const id of Object.keys(settings.specs)) {
    if (settings.isScene(id) && (!overlay || pluginInput !== 'MFGUnlocker')) continue;
    pluginSettings[id] = valueOf(settings.isScene(id) ? overlay : host,id);
  }
  return {pluginInput,pluginSettings};
}

function inspect(bin, text, engine, entry) {
  let menu = '';
  if (settings.supportsScene(engine.version)) {
    const active = cfg.resolveUiConfigForInspect(bin,cfg.usesModFolder(engine));
    if (active.conflict || active.pendingMigration)
      throw fail('MFG 插件菜单配置位置不明确，请先检查安装目录。');
    const file = require('./file-journal').safePath(bin,active.rel);
    if (fs.existsSync(file)) menu = cfg.readUiSettings(file).text;
  }
  const result = read(text,menu,engine.version);
  const {disabled,dynamic,count} = settings.summary(result.pluginSettings);
  return {...result, hostEntry:entry, enabled:disabled ? false : result.pluginSettings.enabled === 'true' ? true : null,
    dynamic:!disabled && dynamic, multiplier:!disabled && !dynamic ? count : null};
}

function validated(value, version, scene) {
  try { return settings.parse(value, {version,scene}); }
  catch (error) { throw fail(error.message); }
}

// Retain the game's formatting and trailing comments, including numbers that
// were persisted as 143.856000 or booleans written with different casing.
function formatted(text,section,key,value) {
  const original = ini.getIni(text,section,key);
  const comment = original?.match(/\s+[;#].*$/)?.[0] || '';
  return value + comment;
}

function mergeHostFields(fields, {text, patch, version, api, old, vendor}) {
  if (!settings.supports(version)) return fields;
  const current = check(text,hostKeys);
  const input = rawValue(current,'FrameGen','CustomFGInput').toLowerCase();
  if (input && !['auto','mfgunlocker'].includes(input) && fields.some(([,key])=>key === 'CustomFGInput'))
    throw fail('现有宿主已指定其他帧生成输入插件，请先核对原设置。');
  const output = valueOf(current,'output');
  const forceVulkan = api === 'vulkan' && version === '1.8.1';
  if (forceVulkan && vendor === 'xemfg' && valueOf(current,'provider') === 'custom')
    throw fail('现有宿主已指定其他帧生成提供程序，请先核对原设置。');
  if (forceVulkan && (patch.output === 'XeFG' ||
      (vendor === 'xemfg' && (patch.output && patch.output !== 'DLSSG' || patch.provider && patch.provider !== 'MFGUnlocker'))))
    throw fail('Vulkan 下的 XeMFG 需要 DLSSG 输出和 MFG Unlocker 提供程序。');
  const result = fields.filter(([section,key,value]) => {
    if (section !== 'FrameGen') return true;
    if (key === 'FGOutput' && (patch.output || (old && output !== 'auto' &&
        !(forceVulkan && (output === 'XeFG' || vendor === 'xemfg'))))) return false;
    if (key === 'FGNvngxReplacement' && (patch.provider || (patch.output && patch.output !== 'DLSSG'))) return false;
    if (key === 'Enabled' && patch.enabled) return false;
    return value === null || rawValue(current,section,key).toLowerCase() !== value.toLowerCase();
  });
  for (const [id,value] of Object.entries(patch)) {
    if (settings.isScene(id) || valueOf(current,id) === value) continue;
    const {section,key} = settings.specs[id];
    // A custom provider is a local plugin name, never a portable alias.
    if (id === 'provider' && valueOf(current,id) === 'custom') continue;
    result.push([section,key,formatted(text,section,key,value)]);
  }
  return result;
}

function checkedBytes(snapshot, text) {
  const {bytes,encoding,bom} = snapshot;
  if (bytes && !Buffer.from(bom + snapshot.text,encoding).equals(bytes))
    throw fail('MFG 插件菜单文件编码不可安全写回。');
  const next = Buffer.from(bom + text,encoding);
  if (next.length > 65536) throw fail('UI 配置文件超出 64 KiB 限制。');
  return next;
}

function menuPatch(snapshot, patch, defaults, previous) {
  let {text} = snapshot;
  check(text,menuKeys);
  const fields = [...(previous?.fields || [])], created = [...(previous?.created || [])];
  function set(section,key,value,onlyDefault) {
    const current = ini.getIni(text,section,key);
    const index = fields.findIndex(field => field.section === section && field.key === key);
    const saved = fields[index];
    if (value === null) {
      // A preset or a player may have changed the scene input since install.
      // Old receipts tracked the private path without a separate source tag.
      if (section !== 'SceneFeed' || !saved || current !== saved.value ||
          (key !== 'StreamlinePath' && !saved.supplementDefault)) return;
      text = ini.editIniField(text,section,key,saved.before,created);
      fields.splice(index,1);
      return;
    }
    if ((onlyDefault && current) || current === value) return;
    const before = saved && current === saved.value ? saved.before : current;
    if (saved) fields.splice(index,1);
    const rendered = formatted(text,section,key,value);
    fields.push({section,key,before,value:rendered,
      ...(onlyDefault && section === 'SceneFeed' && {supplementDefault:true})});
    text = ini.editIniField(text,section,key,rendered,created);
  }
  // These defaults come only from the verified, local host installation
  // plan. No path, language or arbitrary INI triple is accepted from IPC.
  for (const [section,key,value] of defaults) set(section,key,value === null ? null : String(value),true);
  for (const [id,value] of Object.entries(patch)) {
    if (!settings.isScene(id) || valueOf(text,id) === value) continue;
    const {section,key} = settings.specs[id];
    set(section,key,value,false);
  }
  return {bytes:checkedBytes(snapshot,text), fields, created, changed:text !== snapshot.text};
}

function planMenu({local, selected, migration, patch, defaults, old}) {
  const previous = old?.pluginMenu;
  if (!previous && typeof defaults !== 'function' && !defaults.length && !Object.keys(patch).some(settings.isScene)) return null;
  const mod = cfg.usesModFolder(selected);
  const rel = cfg.uiConfigRelName(mod), dest = local(rel);
  const source = migration.uiPlan.from || dest;
  const snapshot = fs.existsSync(source) ? cfg.readUiSettings(source) : {encoding:'utf8',bom:'',text:''};
  const sha = snapshot.bytes ? hash(snapshot.bytes) : null;
  const initial = typeof defaults === 'function' ? defaults(snapshot.text,source) : defaults;
  const verify = (_manifest,gameDir) => require('./apply').assertFileState(gameDir,dest,sha);
  if (!previous && !initial.length && !Object.keys(patch).some(settings.isScene)) return {commit:verify};
  const next = menuPatch(snapshot,patch,initial,previous);
  if (!next.changed && !previous) return {commit:verify};
  const ui = migration.record.uiControl;
  if (ui?.installed && migration.uiPlan.from && ui.installed !== sha)
    throw fail('MFG 插件菜单文件在读取期间已变化，请重新预览。');
  const installed = hash(next.bytes);
  const edited = previous ? previous.edited || previous.installed !== sha : Boolean(ui?.edited);
  const createdFile = previous ? previous.createdFile : sha === null;
  return {
    record:{
      uiControl:{...(ui || {origin:sha ? (mod ? 'mod' : 'root') : 'none',originRel:sha ? rel : null,originSha:sha}),
        rel, installed, edited},
      pluginMenu:{fields:next.fields,created:next.created,createdFile,installed,edited},
    },
    async commit(manifest,gameDir) {
      if (!next.changed) return verify(manifest,gameDir);
      await require('./apply').writeTracked(manifest,gameDir,dest,next.bytes,{kind:'config',expectedBefore:sha});
    },
  };
}

function revertMenu(snapshot, record) {
  let {text} = snapshot;
  check(text,menuKeys);
  for (const {section,key,value,before} of record.fields) {
    if (!menuKeys[section.toLowerCase()]?.includes(key.toLowerCase()) || ini.getIni(text,section,key) !== value) continue;
    text = ini.editIniField(text,section,key,before,record.created);
  }
  return checkedBytes(snapshot,text);
}

module.exports = {read,inspect,validated,mergeHostFields,menuPatch,planMenu,revertMenu,rawValue};
