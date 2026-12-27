'use strict';

const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const { expect } = require('@playwright/test');
const { captureSurface } = require('./qa-surface-motion.cjs');
const { dismissGlassToasts, launchFixture } = require('../test/fixtures/launch-electron.cjs');
const { qaOutput } = require('../test/fixtures/qa-output.cjs');

const center = async locator => {
  const { x, y, width, height } = await locator.boundingBox();
  return [x + width / 2, y + height / 2];
};

async function settle(target) {
  await target.evaluate(async el => {
    getComputedStyle(el).transform;
    await Promise.allSettled(el.getAnimations().map(m => m.finished));
  });
}

async function waitLensSettled(track) {
  await expect(track).not.toHaveAttribute('data-glass-moving', '');
}

// Measure the composited result. Looking at backgroundColor alone misses an
// opaque WebGL canvas obscuring the selected face or blurring the text.
async function compareFace(app, before, after) {
  return app.evaluate(({ nativeImage }, pair) => {
    const [a, b] = pair.map(png => nativeImage.createFromBuffer(Buffer.from(png, 'base64')));
    const { width, height } = a.getSize();
    if (width !== b.getSize().width || height !== b.getSize().height) throw Error('Moving crop');
    const held = a.toBitmap(), landed = b.toBitmap();
    function sample(left, right) {
      let n = 0, error = 0, high = 0, low = 255;
      const first = [0, 0, 0], second = [0, 0, 0];
      for (let y = Math.ceil(height * .30); y < height * .70; y++) {
        for (let x = Math.ceil(width * left); x < width * right; x++) {
          const i = 4 * (y * width + x);
          for (let c = 0; c < 3; c++) {
            first[2 - c] += held[i + c];
            second[2 - c] += landed[i + c];
            error += Math.abs(held[i + c] - landed[i + c]);
          }
          const light = .21 * held[i + 2] + .72 * held[i + 1] + .07 * held[i];
          high = Math.max(high, light);
          low = Math.min(low, light);
          n++;
        }
      }
      const hex = sum => '#' + sum.map(v => Math.round(v / n).toString(16).padStart(2, '0')).join('');
      return { held: hex(first), landed: hex(second), error: +(error / (3 * n)).toFixed(2), range: Math.round(high - low) };
    }
    return { face: sample(.095, .21), text: sample(.27, .73) };
  }, [before, after].map(image => image.toString('base64')));
}

async function verifyTone(app, page, theme, output) {
  const strip = page.locator('.game-detail .tabs-capsule');
  const from = strip.getByRole('tab', { name: '画质与补帧', exact: true });
  const to = strip.getByRole('tab').nth(1);
  async function waitForTabRest(tab) {
    // Lens release starts the label's color transition. The track spring
    // also settles independently, so wait for both before comparing pixels.
    await waitLensSettled(strip);
    await expect.poll(() => strip.evaluate(el => el.style.getPropertyValue('--nav-stretch'))).toBe('');
    await settle(tab);
  }
  await expect(from).toHaveAttribute('aria-selected', 'true');
  await expect(strip).toHaveAttribute('data-glass-host', '');
  await expect(page.locator('.game-detail .skeleton')).toHaveCount(0);
  await settle(page.locator('.page-slot:not([hidden])'));
  await from.hover();
  await waitForTabRest(from);
  const a = await center(from), b = await center(to);
  const box = await from.boundingBox();
  const clip = { x: Math.floor(box.x), y: Math.floor(box.y), width: Math.ceil(box.width), height: Math.ceil(box.height) };

  async function snapshot(bounds, phase) {
    await captureSurface(app, bounds);
    await page.evaluate(() => new Promise(requestAnimationFrame));
    const bytes = await captureSurface(app, bounds);
    if (output) fs.writeFileSync(path.join(output, theme + '-' + phase + '.png'), bytes);
    return bytes;
  }
  const snap = phase => snapshot(clip, phase);

  const accelerated = await page.evaluate(() => window.motionQA.webgl && document.documentElement.dataset.motion !== 'reduced');
  const beforeRest = await snap('rest');
  await page.mouse.move(...a);
  await page.mouse.down();
  await page.mouse.move(...b, { steps: 6 });
  await page.mouse.move(...a, { steps: 6 });
  if (accelerated) {
    await expect(strip).toHaveAttribute('data-glass-moving', '');
    const lensCanvas = strip.locator(':scope > canvas').last();
    await expect.poll(() => lensCanvas.evaluate(el => el.width > 0 && el.height > 0)).toBe(true);
  }
  const held = await snap('held');
  await page.mouse.up();
  await waitForTabRest(from);
  await expect(from).toHaveAttribute('aria-selected', 'true');
  const landed = await snap('landed');
  const restCheck = await compareFace(app, beforeRest, landed);
  assert.ok(restCheck.face.error < 6, 'Resting tab face drifted after drag ' + JSON.stringify(restCheck));
  assert.ok(restCheck.text.error < 8 && restCheck.text.range > 65, 'Resting tab label changed or lost contrast ' + JSON.stringify(restCheck));
  const heldCheck = await compareFace(app, held, landed);
  assert.ok(heldCheck.text.range > 55, 'Held frosted lens must keep label readable ' + JSON.stringify(heldCheck));

  // Cross-tab drag: selection stays on source while held, commits to destination on release,
  // and settles with crisp text contrast and aligned highlight.
  const rect = await to.boundingBox();
  const dest = { x: Math.floor(rect.x), y: Math.floor(rect.y), width: Math.ceil(rect.width), height: Math.ceil(rect.height) };
  await page.mouse.move(...a);
  await page.mouse.down();
  await page.mouse.move(...b, { steps: 8 });
  await expect(from).toHaveAttribute('aria-selected', 'true');
  await expect(to).toHaveAttribute('aria-selected', 'false');
  const preview = await snapshot(dest, 'cross-held');
  await page.mouse.up();
  await expect(to).toHaveAttribute('aria-selected', 'true');
  await waitForTabRest(to);
  const crossLanded = await snapshot(dest, 'cross-landed');
  const cross = await compareFace(app, preview, crossLanded);
  assert.ok(cross.text.range > 55, 'Cross-tab frosted lens must keep destination label readable ' + JSON.stringify(cross));
  const destAligned = await to.evaluate(el => {
    const hl = el.querySelector('[data-glass-highlight]');
    if (!hl) return false;
    const r = el.getBoundingClientRect(), h = hl.getBoundingClientRect();
    return getComputedStyle(hl).opacity === '1' &&
      Math.abs(r.left - h.left) < 2 && Math.abs(r.right - h.right) < 2 &&
      Math.abs(r.top - h.top) < 2 && Math.abs(r.bottom - h.bottom) < 2;
  });
  assert.ok(destAligned, 'Destination highlight must settle aligned on the tab');

  await from.click();
  await waitForTabRest(from);
  console.log(theme, accelerated ? 'WebGL' : 'CSS fallback', JSON.stringify({ restCheck, heldCheck, cross }));
}

async function checkInterruption(page) {
  const strip = page.locator('.home-segments');
  const radios = strip.getByRole('radio');
  await expect(strip).toHaveAttribute('data-glass-host', '');
  await settle(page.locator('.page-slot:not([hidden])'));
  await waitLensSettled(strip);
  const a = await center(radios.first()), b = await center(radios.last());

  for (const cancel of ['return', 'pointercancel', 'blur']) {
    if (cancel === 'blur') {
      await page.evaluate(() => window.dispatchEvent(new Event('blur')));
      await expect(page.locator('html')).toHaveAttribute('data-background', '');
      await page.evaluate(() => window.dispatchEvent(new Event('focus')));
      await expect(page.locator('html')).not.toHaveAttribute('data-background');
      continue;
    }
    const downTracker = await strip.evaluateHandle(el => {
      let id = 1;
      const fn = e => { id = e.pointerId; };
      el.addEventListener('pointerdown', fn, { capture: true });
      return { get() { return id; }, stop() { el.removeEventListener('pointerdown', fn, { capture: true }); } };
    });
    await page.mouse.move(...a);
    await page.mouse.down();
    await page.mouse.move(...b, { steps: 4 });
    await expect(radios.first()).toHaveAttribute('aria-checked', 'true');
    if (cancel === 'return') {
      await page.mouse.move(...a, { steps: 4 });
      await page.mouse.up();
    } else {
      const pointerId = await downTracker.evaluate(t => t.get());
      await page.evaluate(id => {
        window.dispatchEvent(new PointerEvent('pointercancel', {
          pointerId: id, pointerType: 'mouse', isPrimary: true, bubbles: true,
        }));
      }, pointerId);
      await page.mouse.up();
    }
    await downTracker.evaluate(t => t.stop());
    await downTracker.dispose();
    await waitLensSettled(strip);
    await expect(radios.first()).toHaveAttribute('aria-checked', 'true');
  }

  // Quick drag to the second segment commits selection; Home restores first cleanly.
  await page.mouse.move(...a);
  await page.mouse.down();
  await page.mouse.move(...b, { steps: 4 });
  await page.mouse.up();
  await expect(radios.last()).toHaveAttribute('aria-checked', 'true');
  await waitLensSettled(strip);
  await radios.last().focus();
  await radios.last().press('Home');
  await expect(radios.first()).toHaveAttribute('aria-checked', 'true');
  await waitLensSettled(strip);
  const aligned = await radios.first().evaluate(el => {
    const hl = el.querySelector('[data-glass-highlight]');
    if (!hl) return false;
    const r = el.getBoundingClientRect(), h = hl.getBoundingClientRect();
    return Math.hypot(r.x + r.width / 2 - (h.x + h.width / 2), r.y + r.height / 2 - (h.y + h.height / 2)) < 1;
  });
  assert.ok(aligned, 'Segment highlight returns to its selected control');

  // A press in the focus event's turn precedes the new lens's first
  // IntersectionObserver callback. Finish it after the lens becomes visible.
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(page.locator('html')).toHaveAttribute('data-background', '');
  const commits = await strip.evaluate(async el => {
    const options = el.querySelectorAll('[role="radio"]');
    const first = options[0], last = options[options.length - 1];
    const dispatch = (node, type, buttons) => {
      const r = node.getBoundingClientRect();
      node.dispatchEvent(new PointerEvent(type, {
        bubbles: true, pointerId: 71, pointerType: 'mouse', isPrimary: true, button: 0, buttons,
        clientX: r.x + r.width / 2, clientY: r.y + r.height / 2,
      }));
    };
    let clicks = 0;
    const record = () => { clicks++; };
    last.addEventListener('click', record);
    try {
      window.dispatchEvent(new Event('focus'));
      dispatch(first, 'pointerdown', 1);
      await new Promise(requestAnimationFrame);
      await new Promise(requestAnimationFrame);
      dispatch(last, 'pointermove', 1);
      dispatch(last, 'pointerup', 0);
      return clicks;
    } finally {
      last.removeEventListener('click', record);
    }
  });
  assert.equal(commits, 1, 'The first drag on refocus must commit exactly once');
  await expect(radios.last()).toHaveAttribute('aria-checked', 'true');
  await radios.last().press('Home');
  await expect(radios.first()).toHaveAttribute('aria-checked', 'true');
  await waitLensSettled(strip);
}

async function checkDelayedScroll(page) {
  const scroll = page.locator('.game-detail .detail-scroll');
  const trigger = scroll.getByRole('combobox', { name: '渲染资源开销', exact: true });
  await trigger.scrollIntoViewIfNeeded();
  await trigger.click();
  const popup = page.locator('[data-glass-popup][data-open]').last();
  await expect(popup).toBeVisible();
  await page.waitForTimeout(250);
  const readGap = () => trigger.evaluate(el => {
    const panel = [...document.querySelectorAll('[data-glass-popup][data-open]')].at(-1);
    if (!panel) return null;
    const a = el.getBoundingClientRect(), b = panel.getBoundingClientRect();
    return panel.dataset.side === 'top' ? a.top - b.bottom : b.top - a.bottom;
  });
  const initialGap = await readGap();
  assert.ok(initialGap !== null && Math.abs(initialGap - 12) <= 2, 'Select popup lost its initial anchor. Gap ' + initialGap);
  // Scrolling the container keeps the floating popup anchored to the trigger without drifting.
  await scroll.evaluate(el => {
    el.scrollTop += el.scrollTop > 24 ? -20 : 20;
    el.dispatchEvent(new Event('scroll'));
  });
  await page.waitForTimeout(200);
  const afterScrollGap = await readGap();
  assert.ok(afterScrollGap !== null && Math.abs(afterScrollGap - 12) <= 2, 'Select popup drifted on scroll. Gap ' + afterScrollGap);
  await page.keyboard.press('Escape');
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  await expect(popup).toHaveCount(0);
  await scroll.evaluate(el => { el.scrollTop = 0; });
  console.log('Select popup retains anchor alignment across container scroll and dismisses on Escape.');
}

async function checkHints(page) {
  const copy = page.getByRole('button', { name: '复制游戏目录', exact: true });
  const tip = page.locator('#control-tooltip:popover-open');
  await copy.hover();
  await expect(tip).toHaveText('复制路径');
  await expect(copy).toHaveAttribute('aria-describedby', 'control-tooltip');
  assert.ok(await tip.evaluate(el => {
    const box = el.getBoundingClientRect();
    return box.top >= 0 && box.left >= 0 && box.right <= innerWidth && box.bottom <= innerHeight;
  }));
  // Moving immediately to an adjacent control uses the warm skip-delay window.
  const star = page.locator('.game-detail .favorite-button');
  const starLabel = await star.getAttribute('aria-label');
  const warmStarted = Date.now();
  await star.hover();
  await expect(tip).toHaveText(starLabel, { timeout: 260 });
  const warmElapsed = Date.now() - warmStarted;
  assert.ok(warmElapsed < 320, 'Warm tooltip switch took too long: ' + warmElapsed + 'ms');
  assert.equal(await star.getAttribute('aria-describedby'), null, 'Do not repeat an existing accessible label');
  // Escape closes and clears warmup so the next hover waits normally.
  await page.keyboard.press('Escape');
  await expect(tip).toHaveCount(0);
  assert.equal(await copy.getAttribute('aria-describedby'), null);
  await page.mouse.move(1, 1);
  await expect(tip).toHaveCount(0);
}

async function verifyPopupBounds(page, trigger, popupLocator, expectedSide) {
  await expect(popupLocator).toBeVisible();
  await expect(popupLocator).not.toHaveAttribute('data-glass-arriving', '');
  const meta = await trigger.evaluate((el, pop) => {
    const a = el.getBoundingClientRect();
    const b = pop.getBoundingClientRect();
    return {
      side: pop.dataset.side || '',
      left: b.left,
      right: b.right,
      top: b.top,
      bottom: b.bottom,
      triggerTop: a.top,
      triggerBottom: a.bottom,
      vw: window.innerWidth,
      vh: window.innerHeight,
    };
  }, await popupLocator.elementHandle());
  assert.ok(meta.left >= 4 && meta.right <= meta.vw - 4 && meta.top >= 4 && meta.bottom <= meta.vh - 4,
    'Popup clipped outside viewport: ' + JSON.stringify(meta));
  if (expectedSide) {
    assert.equal(meta.side, expectedSide, 'Unexpected popup placement side: ' + JSON.stringify(meta));
  }
  if (meta.side === 'top') {
    assert.ok(meta.bottom <= meta.triggerTop + 1, 'Top-placed popup overlaps trigger: ' + JSON.stringify(meta));
  } else if (meta.side === 'bottom') {
    assert.ok(meta.top >= meta.triggerBottom - 1, 'Bottom-placed popup overlaps trigger: ' + JSON.stringify(meta));
  }
  return meta;
}

async function checkInteractionPolish(page) {
  // 1. Game detail scroll container activates data-scrolling guard and releases it.
  const scroll = page.locator('.game-detail .detail-scroll');
  const scrollActivated = await scroll.evaluate(async el => {
    el.scrollTop = 48;
    el.dispatchEvent(new Event('scroll'));
    const active = el.hasAttribute('data-scrolling');
    await new Promise(resolve => setTimeout(resolve, 180));
    const cleared = !el.hasAttribute('data-scrolling');
    el.scrollTop = 0;
    return { active, cleared };
  });
  assert.deepEqual(scrollActivated, { active: true, cleared: true }, 'detail-scroll must toggle data-scrolling');

  // 2. Non-truncated Select trigger avoids redundant native title, and flips placement when near bottom.
  const select = page.getByRole('combobox', { name: '渲染资源开销', exact: true });
  // Its natural position depends on expanded setup rows. Put the first
  // trigger in the middle, then explicitly move it near the bottom below.
  await select.evaluate(el => el.scrollIntoView({block:'center', behavior:'instant'}));
  await select.hover();
  assert.equal(await select.getAttribute('title'), null, 'Non-truncated Select trigger should not set a redundant native title');
  const openAtCurrentPosition = async side => {
    // Locator.click() can scroll the anchor again when retrying a moving
    // glass surface. Hit the visible control without changing its position.
    await expect(select).toBeInViewport({ ratio: .98 });
    const [x, y] = await center(select);
    await page.mouse.click(x, y);
    await expect(select).toHaveAttribute('aria-expanded', 'true');
    const popup = page.locator('[data-slot="select-content"][data-open]');
    const bounds = await verifyPopupBounds(page, select, popup, side);
    assert.ok(Math.abs((bounds.triggerTop + bounds.triggerBottom) / 2 - y) < 2, 'Opening a select must not scroll its anchor');
    await page.keyboard.press('Escape');
    await expect(popup).toHaveCount(0);
  };
  await openAtCurrentPosition('bottom');

  const prevHeightViewport = page.viewportSize();
  await page.setViewportSize({ width: 1280, height: 520 });
  await select.scrollIntoViewIfNeeded();
  await scroll.evaluate((el, trigger) => {
    const r = trigger.getBoundingClientRect();
    const targetTop = window.innerHeight - r.height - 96;
    el.scrollTop += Math.round(r.top - targetTop);
  }, await select.elementHandle());
  await openAtCurrentPosition('top');
  await scroll.evaluate(el => { el.scrollTop = 0; });
  if (prevHeightViewport) await page.setViewportSize(prevHeightViewport);

  // 3. ActionMenu uses unified data-tooltip, opens cleanly above/below within viewport, and closes on window blur.
  const more = page.locator('.game-detail .apply-bar').getByRole('button', { name: '更多操作' });
  assert.equal(await more.getAttribute('title'), null, 'ActionMenu trigger should use data-tooltip instead of native title');
  assert.ok(await more.getAttribute('data-tooltip'), 'ActionMenu trigger should expose data-tooltip');
  await more.click();
  await verifyPopupBounds(page, more, page.locator('[data-glass-popup][data-open]').last(), 'top');
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(more).toHaveAttribute('aria-expanded', 'false');
  await expect(page.locator('[data-glass-popup][data-open]')).toHaveCount(0);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));

  // Verify ActionMenu downward placement in the Components toolbar + horizontal clamping near tight viewport edges.
  const tabs = page.locator('.game-detail .tabs-capsule');
  await tabs.getByRole('tab', { name: '组件与版本', exact: true }).click();
  await waitLensSettled(tabs);
  const compMore = page.locator('.game-tab-content .section-toolbar .action-menu > button').first();
  await expect(compMore).toBeVisible();
  await compMore.click();
  await verifyPopupBounds(page, compMore, page.locator('[data-glass-popup][data-open]').last(), 'bottom');
  await page.keyboard.press('Escape');
  await expect(page.locator('[data-glass-popup][data-open]')).toHaveCount(0);

  const beforeCompact = page.viewportSize();
  await page.setViewportSize({ width: 780, height: 680 });
  try {
    for (const edge of ['left', 'right']) {
      const offset = await more.evaluate((el, side) =>
        (side === 'left' ? 80 : window.innerWidth - 2) - el.getBoundingClientRect().right, edge);
      const style = await page.addStyleTag({
        content: '.apply-bar .action-menu { transform: translateX(' + offset + 'px) !important; }',
      });
      try {
        await more.focus();
        await more.press('Enter');
        await verifyPopupBounds(page, more, page.locator('[data-glass-popup][data-open]').last(), 'top');
        await page.keyboard.press('Escape');
        await expect(page.locator('[data-glass-popup][data-open]')).toHaveCount(0);
      } finally {
        await style.evaluate(el => el.remove());
      }
    }
  } finally {
    if (beforeCompact) await page.setViewportSize(beforeCompact);
  }
  await tabs.getByRole('tab', { name: '画质与补帧', exact: true }).click();
  await waitLensSettled(tabs);

  // 4. RuntimePanel preserves module filter state across tab switches within the same game.
  await page.evaluate(() => window.qa.setRuntimeOverride({
    ok: true,
    checkedAt: Date.now(),
    processState: 'running',
    process: { pid: 4242, exe: 'C:\\Games\\Alpha\\Alpha.exe', startedAt: new Date(Date.now() - 5000).toISOString() },
    nr: { state: 'idle' },
    mfg: { state: 'idle' },
    modules: [
      { name: 'nvngx_dlss.dll', path: 'C:\\Games\\Alpha\\nvngx_dlss.dll' },
      { name: 'kernel32.dll', path: 'C:\\Windows\\System32\\kernel32.dll' },
    ],
  }));
  await tabs.getByRole('tab', { name: '运行诊断', exact: true }).click();
  await expect(page.locator('[data-runtime-ready]')).toBeVisible();
  const modulesDetails = page.locator('.runtime-modules-details');
  await modulesDetails.locator('summary').click();
  await modulesDetails.getByRole('searchbox', { name: '筛选已加载模块' }).fill('dlss');
  await modulesDetails.getByRole('button', { name: '仅看图形与注入模块' }).click();
  await expect(modulesDetails.getByRole('button', { name: '仅看图形与注入模块' })).toHaveAttribute('aria-pressed', 'true');
  await tabs.getByRole('tab', { name: '画质与补帧', exact: true }).click();
  await tabs.getByRole('tab', { name: '运行诊断', exact: true }).click();
  await expect(page.locator('[data-runtime-ready]')).toBeVisible();
  await modulesDetails.locator('summary').click();
  await expect(modulesDetails.getByRole('searchbox', { name: '筛选已加载模块' })).toHaveValue('dlss');
  await expect(modulesDetails.getByRole('button', { name: '仅看图形与注入模块' })).toHaveAttribute('aria-pressed', 'true');
  await page.evaluate(() => window.qa.setRuntimeOverride({ processState: 'stopped',
    nr: { state: 'stopped', label: '游戏未运行' }, mfg: { state: 'stopped', label: '游戏未运行' } }));
  await tabs.getByRole('tab', { name: '画质与补帧', exact: true }).click();
  await waitLensSettled(tabs);

  // 5. Narrow viewport (960px) at 18px font scale avoids horizontal document overflow.
  const prevViewport = page.viewportSize();
  await page.setViewportSize({ width: 960, height: 720 });
  const overflow = await page.evaluate(() => {
    const prev = document.documentElement.style.fontSize;
    document.documentElement.style.fontSize = '18px';
    const delta = document.documentElement.scrollWidth - window.innerWidth;
    document.documentElement.style.fontSize = prev;
    return delta;
  });
  if (prevViewport) await page.setViewportSize(prevViewport);
  assert.ok(overflow <= 1, 'Unexpected horizontal overflow at 960px/18px: ' + overflow);

  // 6. Home empty search provides status feedback + clear/refocus, and a guaranteed non-truncated GameCard avoids native cover titles.
  const favBtn = page.locator('.game-detail .favorite-button');
  const wasFav = await favBtn.getAttribute('aria-pressed') === 'true';
  if (!wasFav) {
    await favBtn.click();
    await expect(favBtn).toHaveAttribute('aria-pressed', 'true');
  }
  const nav = page.getByRole('navigation');
  await nav.getByRole('tab', { name: '首页', exact: true }).click();
  await waitLensSettled(nav);
  const homeSearch = page.locator('.home-tools').getByRole('searchbox', { name: '搜索游戏' });
  await homeSearch.fill('___no_match_xyz___');
  const emptyStatus = page.locator('.home-results-empty p[role="status"]');
  await expect(emptyStatus).toHaveText('没有匹配的游戏');
  await page.locator('.home-results-empty').getByRole('button', { name: '清除搜索', exact: true }).click();
  await expect(homeSearch).toHaveValue('');
  await expect(homeSearch).toBeFocused();
  const cardMain = page.locator('.home-game-card .card-main').first();
  assert.ok(await cardMain.count() >= 1, 'Expected at least one favorite GameCard on Home for non-truncated title check');
  await cardMain.hover();
  const cardClip = await cardMain.evaluate(el => {
    const label = el.querySelector('.card-title');
    const clipped = Boolean(label && (label.scrollWidth > label.clientWidth + 1 || label.scrollHeight > label.clientHeight + 1));
    return { clipped, hasTitle: el.hasAttribute('title'), text: label?.textContent || '' };
  });
  assert.equal(cardClip.clipped, false, 'Expected an unclipped favorite GameCard title sample, got clipped: ' + cardClip.text);
  assert.equal(cardClip.hasTitle, false, 'Non-truncated GameCard should not attach native title over artwork');
  await nav.getByRole('tab', { name: '游戏', exact: true }).click();
  await waitLensSettled(nav);
  if (!wasFav) {
    await favBtn.click();
    await expect(favBtn).toHaveAttribute('aria-pressed', 'false');
    await dismissGlassToasts(page);
  }
  console.log('Interaction polish passed: detail-scroll guard, Select & ActionMenu geometry/clamping, runtime filter persistence, narrow 18px fit, home empty-search & GameCard.');
}

async function checkTooltipAndToast(page) {
  const nav = page.getByRole('navigation');
  await nav.getByRole('tab', { name: '游戏', exact: true }).click();
  await waitLensSettled(nav);
  const copy = page.getByRole('button', { name: '复制游戏目录', exact: true });
  const star = page.locator('.game-detail .favorite-button');
  const starLabel = await star.getAttribute('aria-label');
  const tip = page.locator('#control-tooltip:popover-open');
  const scroll = page.locator('.game-detail .detail-scroll');

  await page.mouse.move(1, 1);
  await expect(tip).toHaveCount(0);

  // 1. GlassToast lifecycle on real native clock (before installing Playwright's fake clock for tooltips):
  // appears at top below action bar, pauses while hovered past 4s duration, auto-dismisses after unhover,
  // and supports immediate corner close.
  const activeToast = page.locator('[data-glass-toast][data-type="success"]:not([data-ending-style])').filter({ hasText: '已复制路径' });
  const allToast = page.locator('[data-glass-toast][data-type="success"]').filter({ hasText: '已复制路径' });
  await copy.click();
  await expect(activeToast).toBeVisible();
  const toastTop = (await activeToast.boundingBox()).y;
  assert.ok(toastTop >= 88, 'Top GlassToast must sit below titlebar & top action buttons, got y=' + toastTop);
  await activeToast.hover();
  await page.waitForTimeout(4400);
  assert.equal(await activeToast.count(), 1, 'GlassToast must pause auto-dismiss while hovered');
  await page.mouse.move(1, 1);
  await expect(allToast).toHaveCount(0, { timeout: 7000 });

  await copy.click();
  await expect(activeToast).toBeVisible();
  await activeToast.hover();
  await activeToast.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(allToast).toHaveCount(0);

  // 2-8. Verify deterministic tooltip timing under paused clock.
  // Give the renderer a single monotonic timeline. Installing a clock over
  // in-flight glass springs resets performance.now() underneath their last
  // frame and can invalidate a canvas before the next pointer event.
  const url = page.url();
  await page.goto('about:blank');
  await page.clock.install({ time: Date.now() });
  await page.goto(url);
  await nav.getByRole('tab', { name: '游戏', exact: true }).click();
  await waitLensSettled(nav);
  await expect(copy).toBeVisible();
  await page.mouse.move(1, 1);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1000));

  await copy.hover();
  await page.clock.runFor(200);
  assert.equal(await tip.count(), 0, 'Tooltip opened before 420ms cold-start delay (at 200ms)');
  await page.clock.runFor(260);
  await expect(tip).toHaveText('复制路径');

  await star.hover();
  await page.clock.runFor(60);
  await expect(tip).toHaveText(starLabel);

  await page.keyboard.press('Escape');
  await expect(tip).toHaveCount(0);
  await page.mouse.move(1, 1);
  await copy.hover();
  await page.clock.runFor(200);
  assert.equal(await tip.count(), 0, 'Tooltip did not restore cold-start delay after Escape');
  await page.clock.runFor(260);
  await expect(tip).toHaveText('复制路径');

  await page.evaluate(() => document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 })));
  await expect(tip).toHaveCount(0);
  await star.hover();
  await page.clock.runFor(200);
  assert.equal(await tip.count(), 0, 'Tooltip did not restore cold-start delay after pointerdown');
  await page.clock.runFor(260);
  await expect(tip).toHaveText(starLabel);

  await scroll.evaluate(el => { el.scrollTop = 24; el.dispatchEvent(new Event('scroll')); el.scrollTop = 0; });
  await expect(tip).toHaveCount(0);
  await copy.hover();
  await page.clock.runFor(200);
  assert.equal(await tip.count(), 0, 'Tooltip did not restore cold-start delay after scroll');
  await page.clock.runFor(260);
  await expect(tip).toHaveText('复制路径');

  await page.evaluate(() => { window.dispatchEvent(new Event('blur')); window.dispatchEvent(new Event('focus')); });
  await expect(tip).toHaveCount(0);
  await star.hover();
  await page.clock.runFor(200);
  assert.equal(await tip.count(), 0, 'Tooltip did not restore cold-start delay after blur');
  await page.clock.runFor(260);
  await expect(tip).toHaveText(starLabel);

  await page.mouse.move(1, 1);
  await expect(tip).toHaveCount(0);
  await page.clock.runFor(460);
  await copy.hover();
  await page.clock.runFor(200);
  assert.equal(await tip.count(), 0, 'Tooltip did not expire warmup window after 460ms');
  await page.clock.runFor(260);
  await expect(tip).toHaveText('复制路径');
  await page.mouse.move(1, 1);
  await expect(tip).toHaveCount(0);

  await page.clock.resume();
  console.log('Tooltip clock checks and GlassToast lifecycle passed.');
}

async function checkPress(page) {
  const strip = page.locator('.game-detail .tabs-capsule');
  const active = strip.locator('[role="tab"][aria-selected="true"]');
  await waitLensSettled(strip);
  const accelerated = await page.evaluate(() => window.motionQA.webgl && document.documentElement.dataset.motion !== 'reduced');

  await page.mouse.move(...await center(active));
  await page.mouse.down();
  if (accelerated) await expect(strip).toHaveAttribute('data-glass-moving', '');
  else await expect(strip).not.toHaveAttribute('data-glass-moving', '');
  const layout = await strip.evaluate(el => ({
    docOverflow: document.documentElement.scrollWidth - window.innerWidth,
    tabsInside: [...el.querySelectorAll('[role="tab"]')].every(tab => {
      const a = tab.getBoundingClientRect(), b = el.getBoundingClientRect();
      return a.left >= b.left - 1 && a.right <= b.right + 1;
    }),
  }));
  assert.ok(layout.docOverflow <= 1 && layout.tabsInside,
    'Holding tab lens must not cause page horizontal overflow or push tabs outside track: ' + JSON.stringify(layout));
  await page.mouse.up();
  await waitLensSettled(strip);
  await expect(active).toHaveAttribute('aria-selected', 'true');

  // Verify GlassButton press swell and clean spring-back on release outside.
  const btn = page.locator('.game-detail .apply-bar button.primary:enabled');
  await page.mouse.move(1, 1);
  await page.waitForTimeout(180);
  const initial = await btn.boundingBox();
  await page.mouse.move(...await center(btn));
  await page.mouse.down();
  if (accelerated) {
    await expect.poll(async () => {
      const b = await btn.boundingBox();
      return b.width > initial.width + 2 && b.height > initial.height + 1;
    }).toBe(true);
  } else {
    await settle(btn);
    assert.deepEqual(await btn.boundingBox(), initial, 'Reduced press must not move the action');
  }
  await page.mouse.move(1, 1);
  await page.mouse.up();
  await expect.poll(async () => Math.abs((await btn.boundingBox()).width - initial.width)).toBeLessThan(0.5);
}

// Use the fixture's local mock receipt. The two read phases are independently
// gated so a regression can't hide behind a fast machine or a long animation.
async function checkRefresh(page) {
  const editor = page.locator('.game-detail-body');
  const verify = editor.locator('.deployment-verification');
  const footer = page.locator('.apply-bar');
  const panel = editor.locator('.game-tab-content');
  const setup = panel.locator('.game-setup');
  await expect(verify).toBeVisible();
  await expect(setup).toBeVisible();
  await expect(footer).toHaveCSS('backdrop-filter', 'none');
  const hasGlass = await footer.evaluate(el =>
    !matchMedia('(prefers-reduced-transparency: no-preference) and (forced-colors: none)').matches ||
    getComputedStyle(el, '::after').backdropFilter.includes('blur('));
  assert.ok(hasGlass, 'Apply bar retains its glass background');

  const geometry = () => page.evaluate(() => ['.tabs-capsule', '.apply-bar', '.apply-target', '.game-setup'].map(name => {
    const { x, y, height } = document.querySelector('.game-detail ' + name).getBoundingClientRect();
    return [x, y, height].map(Math.round);
  }));
  const refresh = async () => {
    const rescanBtn = footer.getByRole('button', { name: '重新检测文件', exact: true });
    if (await rescanBtn.isVisible()) return rescanBtn.click();
    await footer.getByRole('button', { name: '更多操作' }).click();
    await page.getByRole('menuitem', { name: '重新检测文件', exact: true }).click();
  };
  const previous = await geometry();
  for (const phase of ['details', 'status']) {
    await page.evaluate(key => window.qa.holdGameRead(key), phase);
    await refresh();
    await expect(panel).toHaveAttribute('aria-busy', 'true');
    await expect(verify).toHaveAttribute('inert', '');
    await expect(setup.locator('fieldset').first()).toHaveJSProperty('disabled', true);
    await expect(panel).toHaveJSProperty('inert', true);
    await expect(editor.locator('.launch-button').first()).toBeDisabled();
    await expect(panel.locator('.skeleton')).toHaveCount(0);
    assert.deepEqual(await geometry(), previous, 'No layout jump while waiting for ' + phase);
    await page.evaluate(key => window.qa.finishGameRead(key), phase);
    await expect(panel).toHaveAttribute('aria-busy', 'false');
    await expect(verify).not.toHaveAttribute('inert', '');
    await expect(setup.locator('fieldset').first()).toHaveJSProperty('disabled', false);
    await expect(panel).toHaveJSProperty('inert', false);
    assert.deepEqual(await geometry(), previous, 'No layout jump after ' + phase);
  }
  await page.evaluate(() => window.qa.holdGameRead('details'));
  await refresh();
  await expect(panel).toHaveAttribute('aria-busy', 'true');
  await page.evaluate(() => window.qa.finishGameRead('details', 'Fixture read failed'));
  const error = panel.getByRole('alert').filter({ hasText: 'Fixture read failed' });
  await expect(error).toBeVisible();
  await expect(verify).toHaveCount(0);
  await expect(setup).toHaveCount(0);
  await error.getByRole('button', { name: '重试' }).click();
  await expect(setup).toBeVisible();
  await expect(verify).toBeVisible();
  await expect(error).toHaveCount(0);
  console.log('Same-game refresh preserves geometry, locks stale edits and recovers from errors.');

  // Switching to Components & Versions keeps cached geometry steady during background revalidation.
  const componentsTab = editor.getByRole('tab', { name: '组件与版本', exact: true });
  const graphicsTab = editor.getByRole('tab', { name: '画质与补帧', exact: true });
  await page.evaluate(() => {
    window.qa.setInventoryRows([
      { name: 'nvngx_dlss.dll', rel: 'nvngx_dlss.dll', present: true, selectionTarget: true, bitness: 64, version: '3.6.0.0', sha256: '1'.repeat(64) },
    ]);
    window.qa.setComponentSelection('D:\\QA\\Game', { 'dlss-sr': 'qa-sr' });
  });
  await componentsTab.click();
  const table = panel.locator('.installed-files-table');
  const restoreRow = panel.locator('.restore-row');
  const versionLink = panel.locator('.file-version-link').first();
  const previewBtn = footer.getByRole('button', { name: '预览版本变更', exact: true });
  await expect(table).toBeVisible();
  await expect(restoreRow).toBeVisible();
  await expect(versionLink).toBeEnabled();
  await expect(previewBtn).toBeEnabled();
  await page.waitForTimeout(180);
  const compGeometry = () => page.evaluate(() => ['.section-toolbar h2', '.installed-files-table', '.restore-row'].map(sel => {
    const { x, y, height } = document.querySelector('.game-detail .game-tab-content ' + sel).getBoundingClientRect();
    return [x, y, height].map(Math.round);
  }));
  const steadyGeometry = await compGeometry();

  await graphicsTab.click();
  await expect(setup).toBeVisible();
  await page.evaluate(() => window.qa.holdGameRead('components'));
  await componentsTab.click();
  await expect(table).toBeVisible();
  await expect(restoreRow).toBeVisible();
  await expect(panel.locator('.skeleton')).toHaveCount(0);
  await expect(panel.locator('.version-lock')).not.toContainText('正在读取');
  await expect(versionLink).toBeDisabled();
  await expect(previewBtn).toBeDisabled();
  await expect(versionLink).toHaveCSS('opacity', '1');
  await expect(previewBtn).toHaveAttribute('data-revalidating', 'true');
  await expect(previewBtn).toHaveCSS('opacity', '1');
  await page.waitForTimeout(180);
  assert.deepEqual(await compGeometry(), steadyGeometry, 'Cached Components tab must not jump while revalidating');
  await page.evaluate(() => window.qa.finishGameRead('components'));
  await expect(versionLink).toBeEnabled();
  await expect(previewBtn).toBeEnabled();
  assert.deepEqual(await compGeometry(), steadyGeometry, 'Components tab geometry must stay steady after revalidation');

  await graphicsTab.click();
  await page.evaluate(() => window.qa.holdGameRead('components'));
  await componentsTab.click();
  await page.evaluate(() => window.qa.finishGameRead('components', 'Components read failed'));
  const compError = panel.locator('.error').filter({ hasText: 'Components read failed' });
  await expect(compError).toBeVisible();
  await expect(restoreRow).toBeVisible();
  const coldImmediate = await page.evaluate(async () => {
    window.qa.holdGameRead('components');
    document.querySelector('.game-detail .game-tab-content .error button').click();
    await new Promise(requestAnimationFrame);
    return {
      restoreRows: document.querySelectorAll('.game-detail .game-tab-content .restore-row').length,
      skeletons: document.querySelectorAll('.game-detail .game-tab-content .skeleton').length,
    };
  });
  assert.deepEqual(coldImmediate, { restoreRows: 0, skeletons: 0 }, 'Cold read must not flash restore-row alone before loading grace period');
  await expect(panel.locator('.skeleton').first()).toBeVisible();
  await expect(restoreRow).toBeVisible();
  await page.evaluate(() => window.qa.finishGameRead('components'));
  await expect(table).toBeVisible();
  await graphicsTab.click();
  await expect(setup).toBeVisible();
  console.log('Components tab switch preserves cached geometry without flashing.');
}

async function checkBackground(page) {
  await page.evaluate(() => window.qa.setRuntimeOverride(null));
  const strip = page.locator('.game-detail .tabs-capsule');
  await expect(page.locator('html')).not.toHaveAttribute('data-background');
  await strip.getByRole('tab', { name: '运行诊断', exact: true }).click();
  await expect(page.locator('html')).toHaveAttribute('data-game-running', '');
  await strip.getByRole('tab', { name: '画质与补帧', exact: true }).click();
  await waitLensSettled(strip);
  const reads = await page.evaluate(() => window.qa.audit().runtimeReads);
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(page.locator('html')).toHaveAttribute('data-background', 'game');
  assert.equal(await page.evaluate(() => window.qa.audit().runtimeReads), reads);
  const resume = await page.evaluate(() => {
    const slot = document.querySelector('.page-slot:not([hidden])');
    const stripEl = slot.querySelector('.game-detail .tabs-capsule');
    const top = stripEl.getBoundingClientRect().top;
    window.dispatchEvent(new Event('focus'));
    const shift = Math.abs(stripEl.getBoundingClientRect().top - top);
    const replay = [slot, ...slot.querySelectorAll('.game-setup-panel,.tab-panel-body')].some(el =>
      el.getAnimations().some(a => a instanceof CSSAnimation || a.transitionProperty === 'transform'));
    return { shift, replay };
  });
  assert.ok(resume.shift < .1 && !resume.replay, 'Focus must not replay page or tab entry ' + JSON.stringify(resume));
  await expect(page.locator('html')).not.toHaveAttribute('data-background');
  await page.evaluate(() => window.qa.setRuntimeOverride({ processState: 'stopped',
    nr: { state: 'stopped', label: '游戏未运行' }, mfg: { state: 'stopped', label: '游戏未运行' } }));
  await strip.getByRole('tab', { name: '运行诊断', exact: true }).click();
  await expect(page.locator('html')).not.toHaveAttribute('data-game-running');
  await strip.getByRole('tab', { name: '画质与补帧', exact: true }).click();
  await waitLensSettled(strip);
}

async function checkFallback(page) {
  const strip = page.locator('.game-detail .tabs-capsule');
  const radios = strip.getByRole('tab');
  await waitLensSettled(strip);
  const a = await center(radios.first()), b = await center(radios.nth(1));
  const session = await page.context().newCDPSession(page);
  const media = features => session.send('Emulation.setEmulatedMedia', { features });
  try {
    for (const [name, value] of [['prefers-reduced-transparency', 'reduce'], ['forced-colors', 'active']]) {
      await media([{ name, value }]);
      assert.ok(await page.evaluate(query => matchMedia(query).matches, '(' + name + ': ' + value + ')'));
      await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
      await expect(strip).toHaveCSS('backdrop-filter', 'none');
      await radios.nth(1).click();
      await expect(radios.nth(1)).toHaveAttribute('aria-selected', 'true');
      await radios.first().click();
      await expect(radios.first()).toHaveAttribute('aria-selected', 'true');
    }
  } finally {
    await media([]);
    await session.detach();
  }

  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await page.mouse.move(...a);
  await page.mouse.down();
  await page.mouse.move(...b, { steps: 5 });
  const losses = await page.evaluate(() => {
    let count = 0;
    for (const context of window.motionQA.contexts) {
      const ext = context.getExtension('WEBGL_lose_context');
      if (ext) { ext.loseContext(); count++; }
    }
    return count;
  });
  await page.mouse.up();
  if (losses) {
    await expect(strip).not.toHaveAttribute('data-glass-ready', '');
    await expect(strip).not.toHaveAttribute('data-glass-moving', '');
  }
  await radios.nth(1).click();
  await expect(radios.nth(1)).toHaveAttribute('aria-selected', 'true');
  await radios.first().click();
  await expect(radios.first()).toHaveAttribute('aria-selected', 'true');
  const aligned = await radios.first().evaluate(el => {
    const hl = el.querySelector('[data-glass-highlight]');
    if (!hl) return false;
    const r = el.getBoundingClientRect(), h = hl.getBoundingClientRect();
    return Math.hypot(r.x + r.width / 2 - (h.x + h.width / 2), r.y + r.height / 2 - (h.y + h.height / 2)) < 1;
  });
  assert.ok(aligned, 'CSS selection highlight survived WebGL context loss');
  console.log('Reduced transparency, forced colors and context loss checked. Contexts dropped:', losses);
}

async function checkThemeChanges(page) {
  const field = page.getByRole('combobox', { name: '主题', exact: true });
  const root = page.locator('html');
  const saved = () => page.evaluate(() => localStorage.getItem('neuralframe.theme'));
  const pick = async key => {
    await field.focus();
    await field.press('ArrowDown');
    await expect(page.locator('[data-glass-popup][data-open]').last()).toBeVisible();
    await page.keyboard.press(key);
    await page.keyboard.press('Enter');
    await expect(page.locator('[data-glass-popup][data-open]')).toHaveCount(0);
  };
  await expect(root).toHaveAttribute('data-theme', 'dark');
  // Delay the first save until the user has already reversed the choice.
  await page.evaluate(() => window.qa.holdThemeSave('light'));
  await pick('Home');
  await expect(field).toContainText('浅色');
  await pick('End');
  await expect(field).toContainText('深色');
  await expect.poll(() => page.evaluate(() => window.qa.audit().themeWrites)).toEqual(['light', 'dark']);
  await page.evaluate(() => window.qa.finishThemeSave('light'));
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await expect(root).toHaveAttribute('data-theme', 'dark');
  assert.equal(await saved(), 'dark');

  // A failed save restores both the selection and the last confirmed surface.
  await page.evaluate(() => window.qa.holdThemeSave('light'));
  await pick('Home');
  await expect(field).toContainText('浅色');
  await page.evaluate(() => window.qa.finishThemeSave('light', 'Fixture theme save failed'));
  const error = page.locator('[data-glass-toast][data-type="error"]').filter({ hasText: 'Fixture theme save failed' });
  await expect(error).toBeVisible();
  await expect(field).toContainText('深色');
  await expect(root).toHaveAttribute('data-theme', 'dark');
  assert.equal(await saved(), 'dark');
  await error.hover();
  await error.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(error).toHaveCount(0);
  console.log('Rapid theme reversal and save failure checked.');
}

async function run() {
  const { app, close } = await launchFixture();
  try {
    const page = await app.firstWindow(), errors = [];
    const { motion: output } = qaOutput();
    if (output) fs.mkdirSync(output, { recursive: true });
    page.setDefaultTimeout(10000);
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', entry => { if (entry.type() === 'error') errors.push(entry.text()); });
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].show());
    await page.addInitScript(() => {
      const actual = HTMLCanvasElement.prototype.getContext;
      const qa = window.motionQA = { webgl: false, contexts: new Set() };
      HTMLCanvasElement.prototype.getContext = function(type, ...args) {
        const context = actual.call(this, type, ...args);
        if (context && type.startsWith('webgl') && !qa.contexts.has(context)) {
          qa.webgl = true;
          qa.contexts.add(context);
        }
        return context;
      };
    });
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.setViewportSize({ width: 960, height: 680 });
    await page.evaluate(() => localStorage.setItem('neuralframe.motionQuality', 'invalid'));
    const { forced, auto } = await require('./qa-renderer.cjs').reloadWithRenderer(page);
    const root = page.locator('html'), nav = page.getByRole('navigation');
    const go = async name => {
      await nav.getByRole('tab', { name, exact: true }).click();
      await waitLensSettled(nav);
    };
    async function appearance() {
      await go('设置');
      await page.getByRole('tab', { name: '界面外观', exact: true }).click();
    }
    async function choose(name, option) {
      await page.getByRole('combobox', { name, exact: true }).click();
      await page.getByRole('option', { name: option, exact: true }).click();
      await expect(page.locator('[data-glass-popup][data-open]')).toHaveCount(0);
    }

    await expect(root).toHaveAttribute('data-motion', auto.quality);
    await expect(page.locator('vite-error-overlay')).toHaveCount(0);
    await checkInterruption(page);

    await page.setViewportSize({ width: 1280, height: 900 });
    await page.evaluate(async () => {
      const dir = 'D:\\QA\\Game';
      await window.lab.install(dir, dir + '\\game.exe', 'native', 'auto', 'route-plan');
      window.qa.setReceiptExe('game.exe');
      window.qa.setRuntimeOverride({ processState: 'stopped', nr: { state: 'stopped', label: '游戏未运行' }, mfg: { state: 'stopped', label: '游戏未运行' } });
    });
    await appearance();
    await checkThemeChanges(page);

    for (const [theme, label, mode, quality] of [['dark', '深色', 'balanced', '平衡动效'], ['light', '浅色', 'full', '完整动效']]) {
      await appearance();
      await choose('主题', label);
      await expect(root).toHaveAttribute('data-theme', theme);
      await choose('界面动效', quality);
      await expect(root).toHaveAttribute('data-motion-preference', mode);
      await expect(root).toHaveAttribute('data-motion', forced ? 'reduced' : mode);
      await go('游戏');
      await verifyTone(app, page, theme, output);
      await checkPress(page);
      if (theme === 'dark') {
        await checkDelayedScroll(page);
        await checkHints(page);
        await checkRefresh(page);
        await checkInteractionPolish(page);
      }
    }

    await checkBackground(page);
    await checkFallback(page);

    await appearance();
    await choose('界面动效', '精简动效');
    await expect(root).toHaveAttribute('data-motion', 'reduced');
    await page.reload({ timeout: 30000 });
    await expect(root).toHaveAttribute('data-motion', 'reduced');
    await go('游戏');
    const strip = page.locator('.game-detail .tabs-capsule');
    const radios = strip.getByRole('tab');
    await radios.nth(1).click();
    await expect(radios.nth(1)).toHaveAttribute('aria-selected', 'true');

    await appearance();
    await choose('界面动效', '完整动效');
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await go('组件');
    const categories = page.locator('.component-category-segments');
    const nextIndex = await categories.getByRole('radio').evaluateAll(els => els.findIndex(el => el.getAttribute('aria-checked') === 'false'));
    const next = categories.getByRole('radio').nth(nextIndex);
    await next.click();
    await expect(categories).not.toHaveAttribute('data-glass-moving', '');
    await expect(next).toHaveAttribute('aria-checked', 'true');

    const cache = page.getByRole('button', { name: '缓存管理', exact: true });
    await cache.click();
    const dialog = page.getByRole('dialog', { name: '组件缓存管理' });
    await expect(dialog).toBeVisible();
    await expect(dialog).toHaveCSS('transition-duration', '0s');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(cache).toBeFocused();

    // Close the dialog while its top-layer select popup is open: double Escape closes cleanly without size jump.
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await cache.click();
    await dialog.getByRole('combobox', { name: '闲置时间', exact: true }).click();
    await expect(page.locator('[data-glass-popup][data-open]').last()).toBeVisible();
    const sizes = await dialog.evaluateHandle(el => {
      const samples = new Set();
      const sample = () => {
        if (!el.isConnected || !el.open) return;
        samples.add([el.offsetHeight, el.clientWidth, el.clientHeight].join('/'));
        requestAnimationFrame(sample);
      };
      sample();
      return samples;
    });
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    await expect(page.locator('dialog[open]')).toHaveCount(0);
    const dimensions = await sizes.evaluate(samples => Array.from(samples));
    await sizes.dispose();
    assert.equal(dimensions.length, 1, 'Dialog changed size on double Escape: ' + dimensions.join(', '));
    await expect(cache).toBeFocused();
    console.log('Menu and dialog exit without a scrollbar jump.');

    // A hidden page measures zero pixels. It must not start its first visible
    // frame in compact mode when there is room for all the preset actions.
    const games = nav.getByRole('tab', { name: '游戏', exact: true });
    for (const width of [1280, 960, 1280]) {
      await page.setViewportSize({ width, height: 720 });
      const states = await games.evaluate(async button => {
        button.click();
        const visible = [];
        for (let i = 0; i < 10; i++) {
          await new Promise(requestAnimationFrame);
          const bar = document.querySelector('.game-detail .apply-bar');
          if (bar?.clientWidth) visible.push(bar.hasAttribute('data-compact'));
        }
        return [...new Set(visible)];
      });
      assert.deepEqual(states, [width === 960], 'Unexpected footer layout at ' + width + 'px');
      await go('组件');
      await expect(cache).toBeVisible();
    }
    console.log('Footer controls stable after resizing the hidden game page.');

    await checkTooltipAndToast(page);
    assert.deepEqual(errors, []);
    console.log('Motion passed: cancellation, composited face and glyphs, quality persistence, system override, dialog focus.');
  } finally { await close(); }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
