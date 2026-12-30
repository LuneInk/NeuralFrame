'use strict';
const {fileURLToPath} = require('node:url');
const {createHash} = require('node:crypto');

const origin = process.platform === 'win32' ? 'http://nf-art.localhost/' : 'nf-art://localhost/';
const channels = new Set(['library','recents','details','art-fetch','set-poster','scan-cards','games-batch-scan-state']);
const assets = new Set(['cover','tile','hero']);

function token(url) {
  return createHash('sha256').update(url).digest('hex');
}

// Only the exact version that failed in WebView2 may invalidate a cache hit.
// Do not accept a path decoded from a renderer-provided URL.
function matchesArtwork(source, displayed) {
  return typeof source === 'string' && source.startsWith('file:///') && displayed === origin + token(source);
}

function present(channel, value, send) {
  if (!channels.has(channel)) return value ?? null;
  const resources = new Map();
  const body = JSON.stringify(value ?? null, function(key, item) {
    if (typeof item !== 'string' || !item.startsWith('file:///')) return item;
    const poster = key === 'url' && typeof this.tall === 'boolean';
    if (!poster && !assets.has(key) && !(key === '' && channel === 'set-poster')) return item;
    try {
      const file = fileURLToPath(item);
      if (!/\.(?:png|jpe?g|webp|gif|avif|bmp)$/i.test(file) || file.startsWith('\\\\')) return null;
      const id = token(item);
      resources.set(id,file);
      return origin + id;
    } catch {return null;}
  });
  if (resources.size) send({kind:'art', entries:[...resources]});
  return JSON.parse(body);
}
module.exports = {matchesArtwork,present};
