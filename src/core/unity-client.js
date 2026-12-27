'use strict';

// Some Unity builds embed the player in the game EXE. Only pair siblings in
// the same installation. Never search recursively for a similarly named EXE.
const path = require('node:path');
const { fs } = require('./preview-fs');
const { safePath } = require('./file-journal');
const { getBitness } = require('./pe');
const { isReporter } = require('./steam-identity');

const helper = /(?:launcher|crash(?:pad|handler|report)|unins|updater|installer|(?:^|[-_ ])(?:install|setup|helper|reporter|editor|tool|service)(?:[-_ .]|$)|unityhub|unitypackage|unityshadercompiler|qtwebengineprocess|easyanticheat)/i;
const markers = ['globalgamemanagers', 'globalgamemanagers.assets', 'boot.config'];
const limit = 512;

function titleOf(dir, data) {
  const folder = safePath(dir, data);
  if (!fs.lstatSync(folder).isDirectory()) return null;
  for (const name of markers) {
    const stat = fs.lstatSync(safePath(dir, path.join(data, name)));
    if (!stat.isFile() || !stat.size) return null;
  }
  const info = safePath(dir, path.join(data, 'app.info'));
  const stat = fs.lstatSync(info);
  if (!stat.isFile() || !stat.size || stat.size > 4096) return null;
  const title = new TextDecoder('utf-8', { fatal: true }).decode(fs.readFileSync(info)).split(/\r?\n/, 2)[1]?.trim();
  if (!title || [...title].length > 160 || /[\p{Cc}\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u.test(title)) return null;
  return title;
}

// Launcher roots can contain huge unrelated applications. Stop enumerating
// after the limit, even on a disk with millions of files.
function boundedEntries(dir) {
  if (!fs.lstatSync(dir).isDirectory()) return [];
  const cursor = fs.opendirSync(dir);
  const entries = [];
  try {
    for (let item; entries.length <= limit && (item = cursor.readSync());) entries.push(item);
  } finally { cursor.closeSync(); }
  return entries;
}

function embeddedUnity(dir, entries) {
  try {
    if (!entries) entries = boundedEntries(dir);
    if (entries.length > limit || entries.some(e => /^unityplayer\.dll$/i.test(e.name))) return null;
    const folders = entries.filter(e => e.isDirectory() && /.+_data$/i.test(e.name));
    if (!folders.length) return null;
    const exes = entries.filter(e => e.isFile() && /\.exe$/i.test(e.name) && !helper.test(e.name) && !isReporter(e.name));
    let found = null;
    for (const folder of folders) {
      const match = folder.name.slice(0, -5).toLowerCase() + '.exe';
      const candidates = exes.filter(e => e.name.toLowerCase() === match);
      if (candidates.length !== 1) continue;
      const exe = safePath(dir, candidates[0].name);
      if (!getBitness(exe, { exeOnly: true })) continue;
      const title = titleOf(dir, folder.name);
      if (!title) continue;
      if (found) return null; // ambiguous collection, keep the generic picker
      found = { exe, title };
    }
    return found;
  } catch { return null; } // incomplete update, link or unreadable resource
}

module.exports = { embeddedUnity };
