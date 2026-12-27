'use strict';

const crypto = require('node:crypto');
const path = require('node:path');
const {fs,active} = require('./preview-fs');
const journal = require('./file-journal');
const {standalone,forRecord} = require('./renodx-mfg-release');

const markers = ['MFGAdaUnlock.session','MFGAdaUnlock.starting','MFGAdaUnlock.safe-mode'];
const freshOnly = ['ReShade.ini',...markers];
const factory = 'a822fd0153e0b6d1480dab9c5a64cefdbf4a663effba6d81c343c43fc0adfdef';
const digest = data => crypto.createHash('sha256').update(data).digest('hex');
const uint = s => /^\d{1,10}$/.test(s) && Number(s) <= 0xffffffff;

// Match only the known marker formats shared by both releases. Unknown logs, ReShade profiles
// and the user's own add-ons are never inferred from a filename pattern.
function generated(name,text) {
  if (name === 'MFGAdaUnlock.session') {
    const parts = text.split(' ');
    return parts.length === 4 && uint(parts[0]) && Number(parts[0]) !== 0 && uint(parts[1]) &&
      /^[01]$/.test(parts[2]) && /^\d{1,20}$/.test(parts[3]) && BigInt(parts[3]) <= 0xffffffffffffffffn;
  }
  if (name === 'MFGAdaUnlock.starting') return uint(text) && Number(text) !== 0;
  if (name === 'MFGAdaUnlock.safe-mode') return uint(text);
  if (name !== 'ReShade.ini' || text.includes('\ufffd')) return false;
  const lines = text.replace(/\r?\n$/,'').split(/\r?\n/);
  const cache = lines.filter(line=>line.startsWith('IntermediateCachePath='));
  return cache.length === 1 && cache[0].endsWith('\\ReShade') &&
    digest(lines.filter(line=>line!==cache[0]).join('\n')) === factory;
}

function identify(gameDir, manifest, name) {
  const record = manifest.graphicsRoute;
  const since = Date.parse(record?.checkedAbsentAt);
  if (manifest.route !== standalone.component || !forRecord(record) ||
      !Number.isFinite(since) || !freshOnly.includes(name)) return null;
  const dir = path.dirname(manifest.game.exe);
  const local = file=>journal.safePath(gameDir,path.join(dir,file));
  const file = local(name);
  if (!fs.existsSync(file)) return null;
  const st = fs.lstatSync(file);
  if (!st.isFile() || st.nlink !== 1 || st.birthtimeMs < since || st.mtimeMs < since ||
      st.size > (name === 'ReShade.ini' ? 64 * 1024 : 64)) return null;
  if (name === 'ReShade.ini' && ['ReShade64.dll','ReShade64.asi','ReShade.asi','renodx-mfgunlock.addon64']
    .some(other=>fs.existsSync(local(other)))) return null;
  const bytes = fs.readFileSync(file);
  if (!generated(name,bytes.toString('utf8'))) return null;
  return {name,rel:path.relative(gameDir,file),sha256:digest(bytes),
    stamp:[st.dev,st.ino,st.birthtimeMs,st.mtimeMs,st.size].join('/')};
}

function plan(gameDir,manifest) {
  const result = [];
  for (const name of freshOnly) {
    const item = identify(gameDir,manifest,name);
    if (!item) continue;
    result.push(item);
    active()?.notices.add('将清理独立版生成的临时文件：' + item.rel);
  }
  return result;
}

async function remove(gameDir,manifest,item) {
  const file = journal.safePath(gameDir,item.rel);
  await journal.capture(gameDir,file,undefined,{deferWrite:true});
  const check = identify(gameDir,manifest,item.name);
  if (!check || check.stamp !== item.stamp || check.sha256 !== item.sha256 || check.rel !== item.rel)
    throw Object.assign(Error('独立版临时文件已变化，请重新预览：' + item.rel), {code:'errPreviewChanged'});
  await journal.guardedUnlink(gameDir,file);
}

module.exports = {freshOnly,plan,remove};
