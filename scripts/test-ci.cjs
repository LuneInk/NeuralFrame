'use strict';
// A clean checkout has repository fixtures, but no offline runtime or native
// builds. Mixed suites mark individual tests with the existing "payload: " prefix.
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const external = require('../test/fixtures/payload-suites.json');
const root = path.resolve(__dirname, '..');

function discover() {
  const files = fs.readdirSync(path.join(root, 'test'), { withFileTypes: true, recursive: true })
    .filter(entry => entry.isFile() && /\.test\.[cm]?js$/.test(entry.name))
    .map(entry => path.relative(path.join(root, 'test'), path.join(entry.parentPath, entry.name)).split(path.sep).join('/'))
    .sort();
  const excluded = new Set(external);
  for (const file of excluded) {
    if (!files.includes(file)) throw new Error('Stale offline suite declaration: ' + file);
  }
  const selected = files.filter(file => !excluded.has(file)).map(file => 'test/' + file);
  if (!selected.length) throw new Error('No repository tests discovered');
  return selected;
}

if (require.main === module) {
  const selected = discover();
  if (process.argv.includes('--list')) {
    console.log(selected.join('\n'));
  } else {
    const result = spawnSync(process.execPath, [
      '--test', '--test-concurrency=2', '--test-skip-pattern=^payload: ', ...selected,
    ], {cwd: root, stdio: 'inherit'});
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
  }
}
module.exports = {discover};
