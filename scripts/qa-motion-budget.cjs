'use strict';
const { expect } = require('@playwright/test');

// The recovery gate uses performance.now() before scheduling frames, whereas
// the observer samples rAF timestamps. Advance both clocks together inside
// this fixture so the CSS-only tier also observes the real cooldown rule.
async function pointerFrames(page, interval, count, offset) {
  await page.evaluate(async ({interval, count, offset}) => {
    const raf = window.requestAnimationFrame;
    const originalNow = Object.getOwnPropertyDescriptor(performance, 'now');
    let now = performance.now() + offset, last = -1;
    Object.defineProperty(performance, 'now', { configurable:true, value:() => now });
    window.requestAnimationFrame = callback => raf.call(window, stamp => {
      if (last !== stamp) { last = stamp; now += interval; }
      callback(now);
    });
    try {
      for (let i = 0; i < count; i++) {
        document.body.dispatchEvent(new PointerEvent('pointermove', {
          bubbles:true, clientX:20+i, clientY:24, pointerType:'mouse', isPrimary:true,
        }));
        await new Promise(requestAnimationFrame);
      }
      await new Promise(requestAnimationFrame);
    } finally {
      window.requestAnimationFrame = raf;
      if (originalNow) Object.defineProperty(performance, 'now', originalNow);
      else delete performance.now;
    }
  }, {interval, count, offset});
}

module.exports = async function verifyMotionBudget(page, renderer) {
  const { performanceTier } = await import('../ui/src/performanceTier.ts');
  const env = await page.evaluate(async () => (await window.lab.boot()).motionEnvironment);
  const auto = performanceTier({...env, preference:'auto', renderer});
  const root = page.locator('html');
  const setting = page.locator('.setting-row').filter({has:page.getByRole('combobox', {name:'界面动效', exact:true})});
  await expect(setting).toBeVisible();
  await expect(setting).not.toContainText('首次交互时识别渲染显卡');
  if (auto.label && auto.reason !== 'software') await expect(setting).toContainText(auto.label);
  await expect(root).toHaveAttribute('data-motion', auto.quality);
  if (auto.quality === 'reduced') {
    if (auto.reason === 'software') await expect(setting).toContainText('正在使用软件渲染');
    if (auto.reason === 'unavailable') await expect(setting).toContainText('WebGL 不可用');
    return;
  }
  await page.evaluate(() => window.qa.setMotionBattery(true));
  await expect(setting).toContainText('电池供电');
  await expect(root).toHaveAttribute('data-motion', 'balanced');
  await page.evaluate(() => window.qa.setMotionBattery(false));
  await expect(setting).not.toContainText('电池供电');
  await expect(root).toHaveAttribute('data-motion', auto.quality);
  await expect(root).not.toHaveAttribute('data-background');
  await pointerFrames(page, 36, 12, 600);
  await expect(root).toHaveAttribute('data-glass-budget', 'constrained');
  await expect(root).toHaveAttribute('data-motion', auto.quality === 'full' ? 'balanced' : 'reduced');
  await expect(setting).toContainText('帧率波动，暂时降低动效');
  await pointerFrames(page, 8, 56, 12000);
  await expect(root).not.toHaveAttribute('data-glass-budget');
  await expect(root).toHaveAttribute('data-motion', auto.quality);
  await expect(root).toHaveAttribute('data-motion-preference', 'auto');
  await expect(setting).not.toContainText('帧率波动');
  console.log('PASS: renderer detection, battery, slow frames and recovery', auto.quality);
};
module.exports.pointerFrames = pointerFrames;
