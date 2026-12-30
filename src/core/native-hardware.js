'use strict';

const { engine } = require('./native-engine');

// Pure policy is also shared by previews. File-backed queries use physical()
// at their call sites so virtual writes always stay inside the preview.
module.exports = process.platform === 'win32' && engine
  ? (operation, data) => JSON.parse(engine.hardwarePolicy(operation, JSON.stringify(data)))
  : null;
