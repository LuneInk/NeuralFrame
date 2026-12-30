'use strict';

const {engine} = require('./native-engine');
function inspect(operation, data) {
  // Some reference callers provide a different build of the legacy ASI
  // through mfg-manager. Keep Rust responsible for checking its file hash.
  if (['mfgStatus','neuralStatus','mfgGpu'].includes(operation)) {
    const entry = require('./mfg-manager').MFG_UNLOCKERS.asiPlugin;
    if (entry !== require('./mfg-unlockers.json').asiPlugin) {
      data = {...data,legacyAsi:{sha256:entry.sha256,version:entry.version}};
    }
  }
  return JSON.parse(engine.inspectEnhanced(operation, JSON.stringify(data)));
}
module.exports=engine && process.platform==='win32' ? inspect : null;
