'use strict';

const { expect } = require('@playwright/test');

// A working WebGL context can still be WARP. Observe the application's own
// adapter event so we neither create an extra context nor spoof a faster GPU.
async function reloadWithRenderer(page) {
  await page.addInitScript(() => {
    document.addEventListener('neuralframe-glass-renderer', e => {
      window.qaRenderer = e.detail;
    }, { once: true });
  });
  await page.reload({ timeout: 30000 });
  await page.waitForFunction(() => window.qaRenderer !== undefined, null, { timeout: 30000 });
  const input = await page.evaluate(async () => ({
    renderer: window.qaRenderer,
    logicalCores: navigator.hardwareConcurrency,
    ...(await window.lab.boot()).motionEnvironment,
  }));
  const { performanceTier } = await import('../ui/src/performanceTier.ts');
  const auto = performanceTier({ ...input, preference: 'auto' });
  const forced = performanceTier({ ...input, preference: 'full' }).quality === 'reduced';
  if (forced) {
    await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
    console.log('[renderer] enforced reduced motion:', auto.reason, input.renderer);
  }
  return { forced, auto, webgl: input.renderer !== null };
}

// After emulating a media change Chromium queues a change event. Reading
// matchMedia().matches synchronously can consume it before the app sees it.
async function resumeMotion(page) {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  return page.evaluate(async () => {
    await new Promise(requestAnimationFrame);
    await new Promise(requestAnimationFrame);
    return document.documentElement.dataset.motion !== 'reduced';
  });
}

module.exports = { reloadWithRenderer, resumeMotion };
