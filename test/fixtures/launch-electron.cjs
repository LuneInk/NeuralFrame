'use strict';

const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { _electron, expect } = require('@playwright/test');

// A cold ANGLE shader compile for the glass layer can outlast an entire
// interaction timeout. Never copy Local Storage, Cookies or other app data.
let standaloneCache;
async function shaderCache() {
  if (process.env.NEURALFRAME_QA_GPU_CACHE) return process.env.NEURALFRAME_QA_GPU_CACHE;
  if (!standaloneCache) {
    standaloneCache = await fs.mkdtemp(path.join(os.tmpdir(), 'neuralframe-qa-shaders-'));
    process.once('exit', () => require('node:fs').rmSync(standaloneCache,
      {recursive:true, force:true, maxRetries:5, retryDelay:150}));
  }
  return standaloneCache;
}

// Chromium keeps Local Storage and preferences in userData. Give each scenario
// its own profile, including separate runs of the same suite.
async function launchFixture({ main = 'neuralframe-flow-main.cjs', env = {} } = {}) {
  const profile = await fs.mkdtemp(path.join(os.tmpdir(), 'neuralframe-fixture-'));
  const environment = { ...process.env, ...env, NEURALFRAME_QA_FLOW_PROFILE: profile };
  delete environment.ELECTRON_RUN_AS_NODE;
  const removeProfile = () => fs.rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 150 });
  let app;
  let cache;
  const gpu = path.join(profile, 'GPUCache');
  try {
    // Only full desktop fixtures render the glass surfaces. Leave the overlay
    // bridge and the explicit no-WebGL scenario entirely cold.
    if (path.basename(main) !== 'neuralframe-overlay-main.cjs' && environment.NEURALFRAME_QA_NO_WEBGL !== '1') {
      const seed = path.join(await shaderCache(), 'GPUCache');
      try {
        await fs.cp(seed, gpu, {recursive:true});
      } catch (error) {
        if (error.code !== 'ENOENT') throw error;
        cache = seed;
      }
    }
    app = await _electron.launch({
      executablePath: require('electron'),
      args: [path.resolve(__dirname, main)],
      env: environment,
    });
    if (cache) {
      const page = await app.firstWindow();
      await page.getByRole('navigation').waitFor({timeout:120000});
      // A cold window now responds before its shaders have finished. Reloading
      // it during the link can stall WebGL teardown and save an incomplete seed.
      // Wait only for the stock accelerated fixture. Timing probes and alternate
      // windows must still see first use, including the interactive CSS fallback.
      if (path.basename(main) === 'neuralframe-flow-main.cjs' &&
          await app.evaluate(({app}) => app.getGPUFeatureStatus().webgl?.startsWith('enabled'))) {
        await page.waitForFunction(() => document.querySelectorAll('.home-tools button[data-glass-ready]').length >= 2,
          null, {timeout:90000});
      }
      await page.waitForFunction(() => new Promise(resolve => requestAnimationFrame(() =>
        requestAnimationFrame(() => resolve(true)))), null, {timeout:120000});
    }
  } catch (error) {
    await app?.close().catch(() => {});
    await removeProfile();
    throw error;
  }
  return {
    app,
    async close() {
      try {
        await app.close();
        if (cache) {
          await fs.cp(gpu, cache, {recursive:true}).catch(error => {
            if (error.code !== 'ENOENT') throw error;
          });
        }
      } finally {
        await removeProfile();
      }
    },
  };
}

// The compact footer mounts its actions in a menu portal outside the footer.
async function clickGameAction(page, name) {
  const footer = page.locator('.game-detail .apply-bar');
  const button = footer.getByRole('button', {name, exact:true});
  if (await button.isVisible()) return button.click();
  await footer.getByRole('button', {name:'更多操作', exact:true}).click();
  await page.getByRole('menuitem', {name, exact:true}).click();
}

async function openGamePresets(page) {
  await clickGameAction(page, '配置预设');
}

async function selectGameOption(page, option) {
  await option.click();
  // Selecting an option must dismiss its own popup. Sending Escape here
  // would mask the duplicate activation caused by a surrounding label.
  await expect(page.getByRole('combobox', {expanded:true})).toHaveCount(0);
  await expect(page.locator('[data-slot="select-content"]:popover-open')).toHaveCount(0);
  await expect(page.getByRole('listbox')).toHaveCount(0);
}

// Closing one toast changes the indices of all its neighbours. Always resolve
// the front one again, including when it auto-dismisses during a click.
async function dismissGlassToasts(page) {
  const active = page.locator('[data-glass-toast]:not([data-ending-style])');
  const front = page.locator('[data-glass-toast][data-front]:not([data-ending-style])');
  await expect(async () => {
    if (await active.count()) {
      await front.hover({timeout:1200});
      await front.getByRole('button', {name:'Close', exact:true}).click({timeout:1200});
    }
    expect(await active.count()).toBe(0);
  }).toPass({timeout:10000, intervals:[150, 250]});
  await expect(page.locator('[data-glass-toast]')).toHaveCount(0);
}

// Pass directly to locator.evaluate(). Liquid Glass inflates its drawing
// canvases for refraction. Only visible UI content should count as overflow.
function horizontalOverflow(container) {
  const bounds = container.getBoundingClientRect();
  return [...container.querySelectorAll(':not(canvas, .card-backdrop[aria-hidden="true"])')].flatMap(node => {
    const rect = node.getBoundingClientRect();
    if (!rect.width || !rect.height || (rect.left >= bounds.left - 1 && rect.right <= bounds.right + 1)) return [];
    return [{tag:node.localName, name:node.getAttribute('aria-label') || node.classList[0],
      left:Math.round(rect.left-bounds.left), right:Math.round(rect.right-bounds.right)}];
  });
}

module.exports = { dismissGlassToasts, horizontalOverflow, launchFixture, openGamePresets, clickGameAction, selectGameOption };
