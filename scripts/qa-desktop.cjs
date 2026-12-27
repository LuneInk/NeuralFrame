'use strict';

const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

// The default local run still covers every suite in the original order.
// CI isolates groups so a failed scenario doesn't hide later regressions.
const groups = {
  navigation: [
    'workflow', 'library-actions', 'ui-guards', 'artwork',
    'desktop-guards', 'game-drafts', 'overlay-drafts',
  ],
  graphics: [
    'graphics-evidence', 'xemfg', 'renodx-mfg', 'mfg-scene-feed',
    'setup-guards', 'engine-versions', 'version-policies',
  ],
  components: [
    'component-status', 'diagnostics-export', 'component-sources', 'component-updates',
    'component-panel', 'alignment', 'liquid-glass',
  ],
  motion: [
    'motion', 'motion-tiers', 'glass-renderer', 'ui-feedback',
    'backdrop-glass', 'upstream',
  ],
};
const group = process.argv[2];
if (group && !Object.hasOwn(groups, group)) throw Error('Unknown desktop group: ' + group);
const suites = group ? groups[group] : Object.values(groups).flat();
const failures = [];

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
    if (result.error || result.status !== 0) {
      if (result.error) console.error(result.error);
      failures.push(suite);
      process.exitCode = result.status || 1;
      if (!group) break;
    }
  }
} finally {
  fs.rmSync(cache, {recursive:true, force:true, maxRetries:5, retryDelay:150});
}
if (failures.length) console.error('[desktop] failed: ' + failures.join(', '));
else console.log('[desktop] passed ' + suites.length + ' suites');
