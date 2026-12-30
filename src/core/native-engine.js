'use strict';

// Optional differential-test binding. The native desktop links the Rust
// engine directly. The Electron reference works from a plain npm checkout.
const engine = process.platform === 'win32' && process.arch === 'x64' &&
  process.env.NEURALFRAME_USE_RUST === '1'
  ? require('../../src-tauri/neuralframe.node')
  : null;

function translate(error, file) {
  const match = /^(ENOENT|EACCES|EPERM|EBUSY|EINVAL|EIO|ENOTDIR|EISDIR|EEXIST|ESTALE|ENOSPC|errUnsafeTarget|errBackupInvalid|errBackendRecovery|errPreviewChanged): /.exec(error?.message);
  if (match) {
    Object.assign(error, { code: match[1], path: file });
    if (match[1].startsWith('err')) error.message = error.message.slice(match[0].length);
  }
  throw error;
}

function physical(file) {
  return engine && typeof file === 'string' && !require('./preview-fs').active() ? engine : null;
}

module.exports = { engine, physical, translate };
