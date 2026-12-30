'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { physical, translate } = require('./native-engine');
const { setTimeout: delay } = require('node:timers/promises');

async function publishFile(source, destination) {
  const rust = physical(destination);
  if (rust?.publishFile && typeof source === 'string') {
    try { await rust.publishFile(path.resolve(source), path.resolve(destination)); }
    catch (error) { translate(error, destination); }
    return;
  }
  for (let attempt = 0; ; attempt++) {
    try {
      return await fs.promises.rename(source, destination);
    } catch (error) {
      if (process.platform !== 'win32' || !['EBUSY', 'EPERM'].includes(error.code) || attempt >= 4) throw error;
      await delay(40 * (attempt + 1));
    }
  }
}

module.exports = publishFile;
