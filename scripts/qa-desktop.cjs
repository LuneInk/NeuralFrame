'use strict';

const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const suites = [
  'workflow', 'library-actions', 'ui-guards', 'artwork',
  'desktop-guards', 'game-drafts', 'overlay-drafts', 'graphics-evidence',
  'xemfg', 'renodx-mfg', 'mfg-scene-feed', 'setup-guards',
  'engine-versions', 'version-policies', 'component-status', 'diagnostics-export',
  'component-sources', 'component-updates', 'component-panel', 'alignment',
  'liquid-glass', 'motion', 'motion-tiers', 'glass-renderer', 'ui-feedback', 'backdrop-glass', 'upstream',
];

// Only compiled GPU shaders are reused, scoped to this invocation. Every
// scenario still launches a new Electron process with an empty user profile.
const cache = fs.mkdtempSync(path.join(os.tmpdir(), 'neuralframe-qa-shaders-'));
try {
  for (const suite of suites) {
    console.log('\n[desktop] ' + suite);
    const result = spawnSync(process.execPath, [path.join(__dirname, 'qa-' + suite + '.cjs')], {
      stdio: 'inherit',
      env: { ...process.env, NEURALFRAME_QA_GPU_CACHE: cache },
    });
    if (result.error) throw result.error;
    if (result.status !== 0) {
      process.exitCode = result.status ?? 1;
      break;
    }
  }
} finally {
  fs.rmSync(cache, {recursive:true, force:true, maxRetries:5, retryDelay:150});
}
