'use strict';

const assert = require('node:assert/strict');
const { expect } = require('@playwright/test');
const { pointerFrames } = require('./qa-motion-budget.cjs');
const { dismissGlassToasts, launchFixture } = require('../test/fixtures/launch-electron.cjs');

async function center(locator) {
  const box = await locator.boundingBox();
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

function parseCssMs(raw) {
  const s = String(raw || '').trim();
  if (s.endsWith('ms')) return parseFloat(s);
  if (s.endsWith('s')) return parseFloat(s) * 1000;
  return parseFloat(s);
}

function installProbe() {
  const stats = (window.tierQA = { draws: 0, frames: 0, byContext: [] });
  const contexts = new WeakMap();
  const glProto = window.WebGL2RenderingContext?.prototype;
  if (glProto) {
    const origDraw = glProto.drawArrays;
    glProto.drawArrays = function(...args) {
      stats.draws++;
      if (!contexts.has(this)) contexts.set(this, stats.byContext.push(0) - 1);
      stats.byContext[contexts.get(this)]++;
      return origDraw.apply(this, args);
    };
  }
  const origRaf = window.requestAnimationFrame;
  window.requestAnimationFrame = cb => {
    stats.frames++;
    return origRaf.call(window, cb);
  };
}

// Real pointer events cross the sidebar while a settings switch is visible.
// Count both renderers. A CSS hover or a pending press must not hide a stale
// secondary cursor loop behind a stationary primary lens.
async function checkCursorSweep(page, name, enabled) {
  const nav = page.locator('nav.sidebar button.nav-item');
  const first = await center(nav.first()), last = await center(nav.last());
  const counts = () => page.evaluate(() => [...window.tierQA.byContext]);
  await page.mouse.move(1, 1);
  await expect.poll(async () => {
    const before = await counts();
    await page.waitForTimeout(650);
    return JSON.stringify(before) === JSON.stringify(await counts());
  }, { timeout: 7000, message: name + ' must settle before hover' }).toBe(true);
  const before = await counts();
  await page.mouse.move(first.x, first.y);
  await page.mouse.move(last.x, last.y, { steps: 32 });
  await page.mouse.move(first.x, first.y, { steps: 32 });
  await page.mouse.move(1, 1);
  await page.waitForTimeout(100);
  const after = await counts();
  const draws = after.map((v, i) => v - (before[i] || 0));
  if (enabled) assert.ok(draws.filter(n => n > 0).length >= 2, name + ' must restore cursor response in both renderers: ' + draws);
  else assert.equal(draws.reduce((n, v) => n + v, 0), 0, name + ' must not draw WebGL on pointer motion: ' + draws);
  console.log('[cursor]', name, draws);
}

async function setMotionPreference(page, label, expectedQuality) {
  const nav = page.getByRole('navigation');
  await nav.getByRole('tab', { name: '设置', exact: true }).click();
  await expect(nav).not.toHaveAttribute('data-glass-moving', '');
  const categories = page.getByRole('tablist', { name: '设置分类' });
  await categories.getByRole('tab', { name: '界面外观', exact: true }).click();
  await expect(categories).not.toHaveAttribute('data-glass-moving', '');
  const trigger = page.getByRole('combobox', { name: '界面动效', exact: true });
  await trigger.click();
  const popup = page.locator('[data-glass-popup][data-open]').last();
  await expect(popup).toBeVisible();
  await popup.getByRole('option', { name: label, exact: true }).click();
  await expect(popup).toHaveCount(0);
  if (expectedQuality) {
    await expect(page.locator('html')).toHaveAttribute('data-motion', expectedQuality);
  }
  await dismissGlassToasts(page);
}

/**
 * Click `targetTab` inside `track` and measure whether `data-glass-moving` activated
 * and how long the lens took from start to settle.
 */
async function measureTabSwitch(page, track, targetTab, expectSlide) {
  await expect(track).not.toHaveAttribute('data-glass-moving', '');
  const watcher = await track.evaluateHandle(el => {
    let sawMoving = false;
    let startedAt = 0;
    let settledAt = 0;
    const mo = new MutationObserver(() => {
      const moving = el.hasAttribute('data-glass-moving');
      if (moving) {
        if (!sawMoving) startedAt = performance.now();
        sawMoving = true;
      } else if (sawMoving && !settledAt) {
        settledAt = performance.now();
      }
    });
    mo.observe(el, { attributes: true, attributeFilter: ['data-glass-moving'] });
    return {
      read() {
        return {
          sawMoving,
          movingNow: el.hasAttribute('data-glass-moving'),
          elapsed: sawMoving && settledAt ? settledAt - startedAt : 0,
        };
      },
      stop() { mo.disconnect(); },
    };
  });
  const t0 = Date.now();
  await targetTab.click();
  await expect(targetTab).toHaveAttribute('aria-selected', 'true');
  if (expectSlide) {
    await expect.poll(() => watcher.evaluate(w => w.read().sawMoving), { timeout: 3000 }).toBe(true);
    await expect(track).not.toHaveAttribute('data-glass-moving', '');
  } else {
    // Wait briefly to catch any late async data-glass-moving activation in reduced/paused mode.
    await page.waitForTimeout(100);
    await expect(track).not.toHaveAttribute('data-glass-moving', '');
  }
  const wallMs = Date.now() - t0;
  const result = await watcher.evaluate(w => {
    const out = w.read();
    w.stop();
    return out;
  });
  await watcher.dispose();
  const aligned = await targetTab.evaluate(el => {
    const hl = el.querySelector('[data-glass-highlight]');
    if (!hl) return false;
    const r = el.getBoundingClientRect();
    const h = hl.getBoundingClientRect();
    return getComputedStyle(hl).opacity === '1' &&
      Math.abs(r.left - h.left) < 2 && Math.abs(r.right - h.right) < 2 &&
      Math.abs(r.top - h.top) < 2 && Math.abs(r.bottom - h.bottom) < 2;
  });
  assert.ok(aligned, 'Tab highlight must align immediately on selected tab');
  return { ...result, wallMs };
}

async function verifyReducedDrag(page, track, from, to, cancel) {
  await expect(from).toHaveAttribute('aria-selected', 'true');
  const start = await center(from);
  const end = await center(to);
  const probe = await to.evaluateHandle((el, trackEl) => {
    let clicks = 0;
    let pointerId = 1;
    let sawMoving = false;
    const ac = new AbortController();
    window.addEventListener('pointerdown', e => { pointerId = e.pointerId; }, { signal: ac.signal, capture: true });
    el.addEventListener('click', () => { clicks++; }, { signal: ac.signal });
    const mo = new MutationObserver(() => {
      if (trackEl.hasAttribute('data-glass-moving')) sawMoving = true;
    });
    mo.observe(trackEl, { attributes: true, attributeFilter: ['data-glass-moving'] });
    return {
      pointerId: () => pointerId,
      finish: () => {
        ac.abort();
        mo.disconnect();
        return { clicks, sawMoving: sawMoving || trackEl.hasAttribute('data-glass-moving') };
      },
    };
  }, await track.elementHandle());

  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move((start.x + end.x) / 2, (start.y + end.y) / 2, { steps: 5 });
  await expect(from).toHaveAttribute('aria-selected', 'true');
  await page.mouse.move(end.x, end.y, { steps: 5 });

  if (cancel === 'return') {
    await page.mouse.move(start.x, start.y, { steps: 5 });
    await page.mouse.up();
  } else if (cancel === 'blur') {
    await page.evaluate(() => {
      window.dispatchEvent(new Event('blur'));
      window.dispatchEvent(new Event('focus'));
    });
    await page.mouse.up();
  } else if (cancel === 'pointercancel') {
    const id = await probe.evaluate(p => p.pointerId());
    await page.evaluate(pid => {
      window.dispatchEvent(new PointerEvent('pointercancel', {
        pointerId: pid, pointerType: 'mouse', isPrimary: true, bubbles: true,
      }));
    }, id);
    await page.mouse.up();
  } else {
    await page.mouse.up();
  }

  await expect(cancel ? from : to).toHaveAttribute('aria-selected', 'true');
  const out = await probe.evaluate(p => p.finish());
  await probe.dispose();
  assert.equal(out.sawMoving, false, 'Reduced drag must never activate WebGL GlassLens sliding');
  assert.equal(out.clicks, cancel ? 0 : 1, 'Unexpected click count for reduced drag (' + (cancel || 'commit') + ')');
}

async function run() {
  const { app, close } = await launchFixture({ env: { NEURALFRAME_QA_SAFE_GRAPHICS: '0' } });
  try {
    const page = await app.firstWindow();
    page.setDefaultTimeout(15000);
    const errors = [];
    page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
    page.on('pageerror', err => errors.push(err.message));
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].show());
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.setViewportSize({ width: 1360, height: 850 });
    await page.addInitScript(installProbe);
    const { forced } = await require('./qa-renderer.cjs').reloadWithRenderer(page);
    const effective = tier => forced ? 'reduced' : tier;
    await page.waitForSelector('[data-glass-ready]');
    await page.evaluate(() => window.qa.setRuntimeOverride({
      processState: 'stopped',
      nr: { state: 'stopped', label: '游戏未运行' },
      mfg: { state: 'stopped', label: '游戏未运行' },
    }));

    const nav = page.getByRole('navigation');
    const categories = page.getByRole('tablist', { name: '设置分类' });
    const tab = name => categories.getByRole('tab', { name, exact: true });

    // 1. Full vs Balanced vs Manual Reduced on Settings tabs (real WebGL2).
    await setMotionPreference(page, '完整动效', effective('full'));
    const fullDur = parseCssMs(await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--dur-page')));
    await expect(page.locator('html')).toHaveAttribute('data-motion-preference', 'full');
    if (!forced) assert.equal(fullDur, 165, 'Full tier keeps full CSS duration token');
    const fullRun = await measureTabSwitch(page, categories, tab('数据与缓存'), !forced);
    assert.equal(fullRun.sawMoving, !forced, 'Full motion must respect renderer protection');
    await measureTabSwitch(page, categories, tab('界面外观'), !forced);

    await setMotionPreference(page, '平衡动效', effective('balanced'));
    const balDur = parseCssMs(await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--dur-page')));
    await expect(page.locator('html')).toHaveAttribute('data-motion-preference', 'balanced');
    if (!forced) assert.equal(balDur, 110, 'Balanced tier shortens CSS duration token');
    const balRun = await measureTabSwitch(page, categories, tab('数据与缓存'), !forced);
    assert.equal(balRun.sawMoving, !forced, 'Balanced motion must respect renderer protection');
    if (forced) {
      assert.equal(fullDur, balDur, 'Both manual preferences must resolve to the reduced duration');
      assert.equal(fullRun.elapsed + balRun.elapsed, 0, 'Software rendering must not start a slide');
    } else assert.ok(balRun.elapsed < fullRun.elapsed * 0.82,
      `Balanced slide must settle noticeably faster than full (${balRun.elapsed.toFixed(0)}ms vs ${fullRun.elapsed.toFixed(0)}ms)`);
    await measureTabSwitch(page, categories, tab('界面外观'), !forced);

    // Manual reduced must direct-snap even while OS prefers-reduced-motion is no-preference.
    await setMotionPreference(page, '精简动效', 'reduced');
    assert.equal(await page.evaluate(() => matchMedia('(prefers-reduced-motion: reduce)').matches), false);
    const reducedRun = await measureTabSwitch(page, categories, tab('数据与缓存'), false);
    assert.equal(reducedRun.sawMoving, false, 'Manual reduced must direct-snap without GlassLens sliding');
    assert.ok(reducedRun.wallMs < 350, 'Manual reduced tab switch must not stall (~1s): ' + reducedRun.wallMs + 'ms');
    const reducedBack = await measureTabSwitch(page, categories, tab('界面外观'), false);
    assert.equal(reducedBack.sawMoving, false, 'Manual reduced return tab switch must direct-snap');

    // Verify zero trailing rAF & WebGL draws after manual reduced tab switch.
    await page.mouse.move(1, 1);
    await expect.poll(async () => {
      const a = await page.evaluate(() => ({ ...window.tierQA }));
      await page.waitForTimeout(160);
      const b = await page.evaluate(() => ({ ...window.tierQA }));
      return b.frames - a.frames === 0 && b.draws - a.draws === 0;
    }, { timeout: 2500 }).toBe(true);

    await checkCursorSweep(page, 'manual reduced', false);
    // 2. Preserved interactions in manual reduced: keyboard, direct drag, GlassButton, Switch, RangeSlider.
    await tab('界面外观').focus();
    await page.keyboard.press('ArrowRight');
    await expect(tab('窗口与启动')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(tab('窗口与启动')).toHaveAttribute('aria-selected', 'true');
    await expect(categories).not.toHaveAttribute('data-glass-moving', '');

    // Switch click, Space, and drag in manual reduced.
    const traySwitch = page.getByRole('switch', { name: '关闭窗口时保留托盘' });
    const initialTray = await traySwitch.getAttribute('aria-checked');
    await traySwitch.click();
    await expect(traySwitch).toHaveAttribute('aria-checked', String(initialTray !== 'true'));
    await traySwitch.press('Space');
    await expect(traySwitch).toHaveAttribute('aria-checked', String(initialTray));
    const swBox = await traySwitch.boundingBox();
    const swY = swBox.y + swBox.height / 2;
    await page.mouse.move(swBox.x + (initialTray === 'true' ? swBox.width - 8 : 8), swY);
    await page.mouse.down();
    await page.mouse.move(swBox.x + (initialTray === 'true' ? 6 : swBox.width - 6), swY, { steps: 6 });
    await page.mouse.up();
    await expect(traySwitch).toHaveAttribute('aria-checked', String(initialTray !== 'true'));
    await traySwitch.click();
    await expect(traySwitch).toHaveAttribute('aria-checked', String(initialTray));

    // Direct tab drag in manual reduced: return cancel, pointercancel, commit.
    await verifyReducedDrag(page, categories, tab('窗口与启动'), tab('游戏库与扫描'), 'return');
    await verifyReducedDrag(page, categories, tab('窗口与启动'), tab('游戏库与扫描'), 'pointercancel');
    await verifyReducedDrag(page, categories, tab('窗口与启动'), tab('游戏库与扫描'), 'blur');
    await verifyReducedDrag(page, categories, tab('窗口与启动'), tab('界面外观'));

    // RangeSlider live drag + keyboard step in manual reduced.
    const slider = page.getByRole('slider', { name: '界面字体大小' });
    const track = page.locator('.font-scale-control [data-slot="slider-track"]');
    const sBox = await track.boundingBox();
    await page.mouse.move(sBox.x + sBox.width / 3, sBox.y + sBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(sBox.x + sBox.width + 10, sBox.y + sBox.height / 2, { steps: 5 });
    await expect(slider).toHaveValue('18');
    await page.mouse.up();
    await expect.poll(() => page.evaluate(() => document.documentElement.style.getPropertyValue('--user-font-size'))).toBe('18px');
    await slider.focus();
    await slider.press('Home');
    await slider.press('ArrowRight');
    await slider.press('ArrowRight');
    await expect(slider).toHaveValue('14');

    // Vertical sidebar direct drag in manual reduced + GlassButton disables gel pull and clears cleanly.
    await verifyReducedDrag(page, nav, nav.getByRole('tab', { name: '设置', exact: true }), nav.getByRole('tab', { name: '首页', exact: true }));
    const addGame = page.locator('.home-tools').getByRole('button', { name: '添加游戏', exact: true });
    await expect(addGame).toHaveAttribute('data-glass-ready', '');
    const btnCenter = await center(addGame);
    const buttonSize = () => addGame.evaluate(el => {
      const box = el.getBoundingClientRect();
      return [box.width, box.height, getComputedStyle(el).scale, getComputedStyle(el).translate];
    });
    const base = await buttonSize();
    await page.mouse.move(btnCenter.x, btnCenter.y);
    await page.waitForTimeout(150);
    assert.deepEqual(await buttonSize(), base, 'Reduced hover must not enlarge the hit target');
    await page.mouse.down();
    await page.waitForTimeout(150);
    assert.deepEqual(await buttonSize(), base, 'Reduced press must not move or resize the hit target');
    await page.mouse.move(btnCenter.x + 60, btnCenter.y + 30, { steps: 5 });
    const btnTranslateDuringPull = await addGame.evaluate(el => el.style.translate);
    assert.equal(btnTranslateDuringPull, '', 'Reduced GlassButton must not pull/translate under drag');
    await page.mouse.move(1, 1);
    await page.mouse.up();
    await expect.poll(() => addGame.evaluate(el => [el.style.scale, el.style.translate])).toEqual(['', '']);

    // 3. Unified sources: system reduced motion, safeGraphics, and frame-budget auto-downgrade.
    await setMotionPreference(page, '完整动效', effective('full'));

    // 3a. System prefers-reduced-motion overrides manual full -> direct snap.
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
    await checkCursorSweep(page, 'system reduced', false);
    const sysRun = await measureTabSwitch(page, categories, tab('数据与缓存'), false);
    assert.equal(sysRun.sawMoving, false, 'System reduced motion must direct-snap');
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await expect(page.locator('html')).toHaveAttribute('data-motion', effective('full'));
    await measureTabSwitch(page, categories, tab('界面外观'), !forced);

    await checkCursorSweep(page, 'full after system recovery', !forced);

    // 3b. safeGraphics overrides manual full -> direct snap.
    const safeSwitch = page.getByRole('switch', { name: '界面兼容模式' });
    await safeSwitch.click();
    await expect(page.locator('html')).toHaveAttribute('data-safe-graphics', 'true');
    await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
    const safeRun = await measureTabSwitch(page, categories, tab('数据与缓存'), false);
    assert.equal(safeRun.sawMoving, false, 'safeGraphics must direct-snap');
    await measureTabSwitch(page, categories, tab('界面外观'), false);
    await safeSwitch.click();
    await expect(page.locator('html')).toHaveAttribute('data-safe-graphics', 'false');
    await expect(page.locator('html')).toHaveAttribute('data-motion', effective('full'));

    // 3c. Auto-downgrade from balanced via slow-frame budget -> direct snap, then recover.
    await setMotionPreference(page, '平衡动效', effective('balanced'));
    await pointerFrames(page, 36, 12, 600);
    if (forced) await expect(page.locator('html')).not.toHaveAttribute('data-glass-budget');
    else await expect(page.locator('html')).toHaveAttribute('data-glass-budget', 'constrained');
    await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
    const budgetRun = await measureTabSwitch(page, categories, tab('数据与缓存'), false);
    assert.equal(budgetRun.sawMoving, false, 'Auto-downgraded reduced tier must direct-snap');
    await measureTabSwitch(page, categories, tab('界面外观'), false);
    await pointerFrames(page, 8, 56, 12000);
    await expect(page.locator('html')).not.toHaveAttribute('data-glass-budget');
    await expect(page.locator('html')).toHaveAttribute('data-motion', effective('balanced'));
    const recoveredRun = await measureTabSwitch(page, categories, tab('数据与缓存'), !forced);
    assert.equal(recoveredRun.sawMoving, !forced, 'Frame rate recovery must respect renderer protection');
    await measureTabSwitch(page, categories, tab('界面外观'), !forced);

    // 4. Blur pause/resume & game-running pause/resume (no replay, restores cleanly).
    await setMotionPreference(page, '完整动效', effective('full'));
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));
    await expect(page.locator('html')).toHaveAttribute('data-background', '');
    const blurRun = await measureTabSwitch(page, categories, tab('数据与缓存'), false);
    assert.equal(blurRun.sawMoving, false, 'Blurred window must pause GlassLens sliding');
    const resumeState = await page.evaluate(() => {
      const slot = document.querySelector('.page-slot:not([hidden])');
      window.dispatchEvent(new Event('focus'));
      const replay = slot ? slot.getAnimations({ subtree: true }).some(a => a instanceof CSSAnimation) : false;
      return { replay };
    });
    assert.equal(resumeState.replay, false, 'Resuming focus must not replay CSS entry animations');
    await expect(page.locator('html')).not.toHaveAttribute('data-background');
    const resumedRun = await measureTabSwitch(page, categories, tab('界面外观'), !forced);
    assert.equal(resumedRun.sawMoving, !forced, 'Window focus must respect renderer protection');

    // Game-running pause.
    await page.evaluate(() => window.qa.setRuntimeOverride(null));
    await nav.getByRole('tab', { name: '游戏', exact: true }).click();
    await expect(nav).not.toHaveAttribute('data-glass-moving', '');
    const gameTabs = page.locator('.game-detail .tabs-capsule');
    await gameTabs.getByRole('tab', { name: '运行诊断', exact: true }).click();
    await expect(page.locator('html')).toHaveAttribute('data-game-running', '');
    const gamePausedRun = await measureTabSwitch(page, gameTabs, gameTabs.getByRole('tab', { name: '画质与补帧', exact: true }), false);
    assert.equal(gamePausedRun.sawMoving, false, 'Active running game must pause GlassLens sliding');
    await page.evaluate(() => window.qa.setRuntimeOverride({
      processState: 'stopped',
      nr: { state: 'stopped', label: '游戏未运行' },
      mfg: { state: 'stopped', label: '游戏未运行' },
    }));
    await gameTabs.getByRole('tab', { name: '运行诊断', exact: true }).click();
    await expect(page.locator('html')).not.toHaveAttribute('data-game-running');
    const gameResumedRun = await measureTabSwitch(page, gameTabs, gameTabs.getByRole('tab', { name: '画质与补帧', exact: true }), !forced);
    assert.equal(gameResumedRun.sawMoving, !forced, 'Game exit must respect renderer protection');

    // 5. Mid-flight tier switch anti-residue: start slide & specular card glow, switch to paused/reduced mid-flight.
    await nav.getByRole('tab', { name: '首页', exact: true }).click();
    await expect(nav).not.toHaveAttribute('data-glass-moving', '');
    const card = page.locator('.home-continue').first();
    const cBox = await card.boundingBox();
    await page.mouse.move(cBox.x + cBox.width / 2, cBox.y + cBox.height / 2);
    const glow = () => card.evaluate(el => el.style.getPropertyValue('--gx'));
    if (forced) assert.equal(await glow(), '');
    else await expect.poll(glow).not.toBe('');

    await nav.getByRole('tab', { name: '设置', exact: true }).click();
    await expect(nav).not.toHaveAttribute('data-glass-moving', '');
    await tab('界面外观').click();
    await expect(categories).not.toHaveAttribute('data-glass-moving', '');
    // Trigger a long slide across the settings tabs, then pause mid-flight.
    await tab('数据与缓存').click();
    if (forced) await expect(categories).not.toHaveAttribute('data-glass-moving', '');
    else await expect(categories).toHaveAttribute('data-glass-moving', '');
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));
    await expect(categories).not.toHaveAttribute('data-glass-moving', '');
    await expect(categories).not.toHaveAttribute('data-glass-traveling', '');

    const residues = await page.evaluate(() => ({
      moving: document.querySelectorAll('[data-glass-moving], [data-glass-traveling]').length,
      styledButtons: [...document.querySelectorAll('button[data-glass-host]')].filter(el => el.style.scale || el.style.translate).length,
      specularCards: [...document.querySelectorAll('[style*="--gx"], [style*="--gy"], [style*="--tilt-x"], [style*="--tilt-y"]')].length,
    }));
    assert.deepEqual(residues, { moving: 0, styledButtons: 0, specularCards: 0 },
      'Mid-flight transition to paused/reduced must leave zero visual or inline style residue');
    await page.evaluate(() => window.dispatchEvent(new Event('focus')));
    await expect(page.locator('html')).not.toHaveAttribute('data-background');

    // Also verify mid-flight safeGraphics switch while sliding leaves zero residue.
    await tab('界面外观').click();
    await expect(categories).not.toHaveAttribute('data-glass-moving', '');
    await tab('数据与缓存').click();
    if (forced) await expect(categories).not.toHaveAttribute('data-glass-moving', '');
    else await expect(categories).toHaveAttribute('data-glass-moving', '');
    await page.evaluate(() => { document.documentElement.dataset.safeGraphics = 'true'; });
    await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
    await expect(categories).not.toHaveAttribute('data-glass-moving', '');
    await expect(categories).not.toHaveAttribute('data-glass-traveling', '');
    await page.evaluate(() => { document.documentElement.dataset.safeGraphics = 'false'; });
    await expect(page.locator('html')).toHaveAttribute('data-motion', effective('full'));

    // Restore automatic motion before finishing.
    await setMotionPreference(page, '自动（按性能）');
    await expect(page.locator('html')).toHaveAttribute('data-motion-preference', 'auto');
    await expect.poll(() => page.evaluate(() => localStorage.getItem('neuralframe.motionQuality'))).toBe('auto');
    assert.deepEqual(errors, []);
    console.log(forced ? 'PASS: renderer protection across all preferences' : 'PASS: 3-tier motion differentiation', {
      fullMs: Math.round(fullRun.elapsed),
      balancedMs: Math.round(balRun.elapsed),
      reducedSawMoving: reducedRun.sawMoving,
      reducedWallMs: reducedRun.wallMs,
      systemSawMoving: sysRun.sawMoving,
      residues,
    });
  } finally {
    await close();
  }
}

run().catch(err => {
  console.error(err);
  process.exitCode = 1;
});
