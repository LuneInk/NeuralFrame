'use strict';

const assert = require('node:assert/strict');
const path = require('node:path');
const { expect } = require('@playwright/test');
const { launchFixture } = require('../test/fixtures/launch-electron.cjs');

function observeMirrors(tier) {
  if (location.protocol === 'about:') return;
  localStorage.setItem('neuralframe.motionQuality', tier);
  localStorage.setItem('neuralframe.theme', 'dark');
  const state = window.mirrorQA = { draws: 0, deleted: 0, detached: 0, frames: [], uploads: [] };
  const gl = WebGL2RenderingContext.prototype;
  const mixes = new WeakSet();
  const textures = new WeakMap();
  const active = new WeakMap();
  const target = new WeakMap();
  let next = 1, stamp = 0;
  const request = window.requestAnimationFrame;
  window.requestAnimationFrame = callback => request.call(window, t => {
    stamp = t;
    callback(t);
  });
  function watch(method, record) {
    const original = gl[method];
    gl[method] = function(...args) {
      const result = original.apply(this, args);
      record(this, args, result);
      return result;
    };
  }
  if (tier === 'full') {
    // Simulate a slow first link, even when the driver has the shader cached.
    // Hold only the completion signal. The driver still does the real work.
    const links = new WeakMap();
    const completion = new WeakMap();
    state.cold = { held: true, polls: 0, blocking: 0, batch: 0 };
    watch('linkProgram', ctx => links.set(ctx, (links.get(ctx) || 0) + 1));
    watch('getExtension', (ctx, [name], extension) => {
      if (name !== 'KHR_parallel_shader_compile' || !extension || completion.has(ctx)) return;
      state.cold.batch = Math.max(state.cold.batch, links.get(ctx) || 0);
      completion.set(ctx, extension.COMPLETION_STATUS_KHR);
    });
    const parameter = gl.getProgramParameter;
    gl.getProgramParameter = function(program, key) {
      if (state.cold.held && completion.has(this)) {
        if (key === completion.get(this)) {
          state.cold.polls++;
          return false;
        }
        if (key === this.LINK_STATUS) state.cold.blocking++;
      }
      return parameter.call(this, program, key);
    };
  }
  watch('drawArrays', () => state.draws++);
  watch('framebufferTexture2D', (_, args) => { if (!args[3]) state.detached++; });
  watch('deleteTexture', (_, [texture]) => { if (texture) state.deleted++; });
  watch('getUniformLocation', (_, [, name], loc) => { if (loc && name === 'uMix') mixes.add(loc); });
  watch('activeTexture', (ctx, [unit]) => active.set(ctx, unit - ctx.TEXTURE0));
  watch('bindTexture', (ctx, [, texture]) => {
    if (active.get(ctx) !== 5 || !texture) return;
    if (!textures.has(texture)) textures.set(texture, next++);
    target.set(ctx, textures.get(texture));
  });
  watch('texSubImage2D', ctx => {
    if ([2, 5].includes(active.get(ctx))) state.uploads.push(stamp);
  });
  watch('uniform4f', (ctx, [loc, , , share]) => {
    if (mixes.has(loc)) state.frames.push({ id: target.get(ctx), stamp, share, time: performance.now() });
  });
}

async function stationary(page) {
  await page.mouse.move(1, 1);
  await expect.poll(async () => {
    const draws = await page.evaluate(() => window.mirrorQA.draws);
    await page.waitForTimeout(650);
    return page.evaluate(n => window.mirrorQA.draws === n, draws);
  }, { timeout: 10000, message: 'glass should stop drawing for a full 650 ms' }).toBe(true);
}

async function reset(page) {
  await page.evaluate(() => {
    window.mirrorQA.frames.length = window.mirrorQA.uploads.length = 0;
  });
}

function assertTransition(frames) {
  // Follow ONE texture from transparent to nearly opaque, not just the
  // combined duration of several interleaved short fades.
  const start = new Map();
  for (const { id, time, share } of frames) {
    if (share < 0.01 && !start.has(id)) start.set(id, time);
    if (share > 0.97 && time - start.get(id) > 480) return;
  }
  assert.fail('missing full-length WebGL mirror crossfade (' + frames.length + ' mix draws)');
}

async function checkRenderer(tier) {
  const { app, close } = await launchFixture({ env: { NEURALFRAME_QA_MOTION: '1' } });
  const errors = [];
  try {
    const page = await app.firstWindow();
    page.setDefaultTimeout(16000);
    page.on('pageerror', err => errors.push(err.message));
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].show());
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.addInitScript(observeMirrors, tier);
    const { forced } = await require('./qa-renderer.cjs').reloadWithRenderer(page);
    await page.evaluate(() => window.qa.setRuntimeOverride({
      processState: 'stopped', nr: { state: 'stopped', label: '游戏未运行' },
      mfg: { state: 'stopped', label: '游戏未运行' },
    }));
    const root = page.locator('html');
    await expect(root).toHaveAttribute('data-motion-preference', tier);
    await expect(root).toHaveAttribute('data-motion', forced ? 'reduced' : tier);
    if (tier === 'full') {
      await page.waitForFunction(() => window.mirrorQA.cold.polls >= 2);
      const nav = page.getByRole('navigation');
      await nav.getByRole('tab', { name: '游戏', exact: true }).click();
      await expect(page.locator('.game-detail')).toBeVisible();
      const combo = page.getByRole('combobox', { name: '渲染 API', exact: true });
      const menu = page.locator('[data-glass-popup][data-open]').last();
      await combo.click();
      await expect(menu).toBeVisible();
      // The menu is interactive while the first glass frame is still pending.
      await expect.poll(() => menu.evaluate(el => {
        const ctx = document.createElement('canvas').getContext('2d');
        ctx.fillStyle = getComputedStyle(el).backgroundColor;
        ctx.fillRect(0, 0, 1, 1);
        return ctx.getImageData(0, 0, 1, 1).data[3];
      }), { message: 'a cold dark popup must have a readable backing' }).toBeGreaterThan(230);
      await expect(menu).not.toHaveAttribute('data-glass-panel-ready');
      await page.keyboard.press('Escape');
      await expect(combo).toHaveAttribute('aria-expanded', 'false');
      await nav.getByRole('tab', { name: '首页', exact: true }).click();
      await expect(page.locator('.home-tools')).toBeVisible();
      await expect(page.locator('[data-glass-ready]')).toHaveCount(0);
      const { batch, blocking } = await page.evaluate(() => window.mirrorQA.cold);
      assert.ok(batch >= 2, 'base and framed glass must begin linking before the first poll');
      assert.equal(blocking, 0, 'never request blocking status while the link is pending');
      await page.evaluate(() => { window.mirrorQA.cold.held = false; });
      console.log('[programs] navigation remained usable during pending links');
    }
    await page.waitForSelector('.home-tools [data-glass-ready]', { timeout: 90000 });
    await stationary(page);
    const goto = async name => {
      const tab = page.getByRole('navigation').getByRole('tab', { name, exact: true });
      await tab.click();
      await expect(tab).toHaveClass(/\bactive\b/);
      await stationary(page);
    };
    await goto('游戏');
    await goto('组件');
    await reset(page);
    await goto('游戏');
    const result = await page.evaluate(() => window.mirrorQA);
    assert.ok(result.uploads.length >= 4, 'return to games must refresh multiple mirror textures');
    assert.ok(new Set(result.uploads).size >= 2, 're-entry must spread mirror uploads across frames');
    if (tier === 'full' && !forced) assertTransition(result.frames);
    else assert.equal(result.frames.length, 0, 'lower tiers must keep the reflection without mixing');

    await reset(page);
    // No navigation or change of size. The very next visible theme change
    // must animate even after a lazy first/re-entry comparison baseline.
    await page.evaluate(() => { document.documentElement.dataset.theme = 'light'; });
    await stationary(page);
    const themed = await page.evaluate(() => window.mirrorQA);
    assert.ok(themed.uploads.length > 0, 'theme change must invalidate reflection pictures');
    if (tier === 'full' && !forced) assertTransition(themed.frames);
    else assert.equal(themed.frames.length, 0, 'lower tiers must not crossfade theme snapshots');
    if (tier === 'full') {
      await goto('组件');
      const before = await page.evaluate(() => ({ draws: window.mirrorQA.draws, deleted: window.mirrorQA.deleted, detached: window.mirrorQA.detached }));
      await expect.poll(() => page.evaluate(() => window.mirrorQA.deleted),
        { timeout: 30000, intervals: [1000], message: 'release long-hidden GL textures' }).toBeGreaterThan(before.deleted + 3);
      assert.equal(await page.evaluate(() => window.mirrorQA.draws), before.draws, 'cleanup must not restart painting');
      const detached = await page.evaluate(() => window.mirrorQA.detached);
      if (forced) assert.equal(detached, 0, 'The reduced renderer must not allocate a crossfade framebuffer');
      else assert.ok(detached > before.detached, 'detach final framebuffer target');
      await reset(page);
      await goto('游戏');
      assert.ok(await page.evaluate(() => window.mirrorQA.uploads.length >= 4), 'trimmed views must recover their mirrors');
      await expect(page.locator('.game-detail [data-glass-ready]:visible').first()).toBeVisible();
      const modes = page.locator('.module-modes').first();
      const rail = page.locator('nav.sidebar');
      await checkLensCorners(page, modes, modes.getByRole('radio', { checked: true }), forced);
      await checkLensCorners(page, rail, rail.getByRole('tab', { name: '游戏', exact: true }), forced);
      await checkPanelRetirement(page);
      await checkSources(page);
    }
    assert.deepEqual(errors, []);
    console.log('[mirrors]', tier, 'uploads', result.uploads.length, 'frames', new Set(result.uploads).size,
      'mix draws', result.frames.length, 'theme mixes', themed.frames.length);
  } finally {
    await close();
  }
}

async function checkLensCorners(page, root, selected, reduced) {
  await selected.hover();
  await page.mouse.down();
  try {
    if (reduced) {
      await expect(root).not.toHaveAttribute('data-glass-moving', '');
      const highlight = selected.locator('[data-glass-highlight]');
      await expect(highlight).toBeVisible();
      const fraction = await highlight.evaluate(el => {
        const box = el.getBoundingClientRect();
        return parseFloat(getComputedStyle(el).borderTopLeftRadius) / Math.min(box.width, box.height);
      });
      assert.ok(fraction > 0 && fraction < 0.5, 'Reduced highlight must retain its rounded rectangle: ' + fraction);
      return;
    }
    await expect(root).toHaveAttribute('data-glass-moving', '');
    // Sample the rendered lens, not the CSS placeholder hidden during motion.
    // A capsule loses ~17% of its height at each end of the 1/8-height row.
    await expect.poll(() => root.locator(':scope > canvas').last().evaluate(c => {
      const { width: w, height: h } = c;
      if (!w || !h) return null;
      const pixels = c.getContext('2d').getImageData(0, 0, w, h).data;
      const widths = [];
      for (let y = 0; y < h; y++) {
        let count = 0;
        for (let x = 0; x < w; x++) if (pixels[4 * (y * w + x) + 3] >= 225) count++;
        if (count) widths.push(count);
      }
      const size = widths.length;
      if (size < 16) return null;
      return (widths[size >> 1] - widths[size >> 3]) / size;
    }), { message: 'preserve the rounded rectangular highlight while pressed' }).toBeLessThan(0.2);
  } finally {
    await page.mouse.up();
    await page.mouse.move(1, 1);
  }
}

async function checkPanelRetirement(page) {
  const trigger = page.getByRole('combobox', { name: '渲染 API', exact: true });
  const opened = page.locator('[data-glass-popup][data-open]').last();
  await trigger.click();
  await expect(opened).toBeVisible();
  // Keep the same element across closes. Replacing the popup cannot satisfy
  // either the re-use check or the eventual release check.
  const canvas = await opened.locator('canvas').first().elementHandle();
  const size = () => canvas.evaluate(c => c.isConnected ? [c.width, c.height] : null);
  const painted = () => canvas.evaluate(c => {
    if (!c.isConnected || !c.width || !c.height) return false;
    const { data } = c.getContext('2d').getImageData(0, 0, c.width, c.height);
    for (let i = 3; i < data.length; i += 4) if (data[i] > 12) return true;
    return false;
  });
  await expect.poll(painted).toBe(true);
  await expect(opened).toHaveAttribute('data-glass-panel-ready', '');
  await expect(opened).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
  await page.keyboard.press('Escape');
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  await page.waitForTimeout(500);
  assert.ok((await size())?.every(n => n > 0), 'keep the surface for a quick reopen');
  await trigger.click();
  await expect(opened).toBeVisible();
  await page.waitForTimeout(2200);
  assert.ok(await painted(), 'a stale close must not erase a live panel');
  await page.keyboard.press('Escape');
  // The short timer runs after the exit springs settle, not at keydown.
  await expect.poll(size, { timeout: 10000, message: 'retire the closed panel before page expiry' }).toEqual([0, 0]);
  assert.equal(await canvas.evaluate(c => !!c.closest('[data-glass-panel-ready]')), false);
  await trigger.press('Enter');
  await expect(opened).toBeVisible();
  await expect.poll(painted, { message: 'restore the discarded panel bitmap' }).toBe(true);
  await expect(opened).toHaveAttribute('data-glass-panel-ready', '');
  await page.keyboard.press('Escape');
  await canvas.dispose();
  console.log('[panel] fast reopen, closed bitmap release and keyboard restoration passed');
}

async function checkSources(page) {
  // Exercise the real snapshot painter on an isolated page. Intercept every
  // synthetic image in-process so Chromium still applies its canvas rules.
  const { build } = await import('vite');
  const bundle = await build({
    configFile: false, logLevel: 'error',
    build: { write: false, lib: { entry: path.resolve(__dirname, '../ui/src/components/liquid-glass/dom-snapshot.ts'),
      formats: ['iife'], name: 'snapshot' } },
  });
  await page.goto('about:blank');
  await page.addScriptTag({ content: bundle[0].output[0].code });
  const png = await page.evaluate(() => {
    const c = document.createElement('canvas');
    c.width = c.height = 16;
    const ctx = c.getContext('2d');
    ctx.fillStyle = '#ef3210';
    ctx.fillRect(0, 0, 16, 16);
    return c.toDataURL();
  });
  await page.route('https://fixture.invalid/**', route => route.fulfill({
    contentType: 'image/png', body: Buffer.from(png.split(',')[1], 'base64'),
    headers: route.request().url().endsWith('/allowed.png') ? { 'Access-Control-Allow-Origin': '*' } : {},
  }));
  const sampled = await page.evaluate(async png => {
    const host = document.createElement('div');
    host.style.cssText = 'display:block;width:16px;height:16px';
    document.body.append(host);
    async function load(src, cors = false) {
      const image = new Image();
      if (cors) image.crossOrigin = 'anonymous';
      image.src = src;
      await image.decode();
      return image;
    }
    function sample(element) {
      element.style.display = 'block';
      host.replaceChildren(element);
      const c = document.createElement('canvas');
      c.width = c.height = 16;
      const ctx = c.getContext('2d');
      window.snapshot.drawDom(ctx, host, { origin: host.getBoundingClientRect() });
      return Array.from(ctx.getImageData(8, 8, 1, 1).data);
    }
    const embedded = await load(png);
    const allowed = await load('https://fixture.invalid/allowed.png', true);
    const blocked = await load('https://fixture.invalid/blocked.png');
    const c = document.createElement('canvas');
    c.width = c.height = 16;
    const context = c.getContext('2d');
    context.drawImage(embedded, 0, 0);
    const clean = sample(c);
    context.drawImage(blocked, 0, 0);
    let tainted = false;
    try { context.getImageData(0, 0, 1, 1); } catch (e) { tainted = e.name === 'SecurityError'; }
    const cors = sample(allowed);
    // Reuse the exact element and URL with different request credentials.
    const loaded = new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('image did not reload')), 4000);
      allowed.addEventListener('load', () => { clearTimeout(timer); resolve(); }, { once: true });
    });
    allowed.removeAttribute('crossorigin');
    allowed.src = 'https://fixture.invalid/allowed.png';
    await loaded;
    return { clean, tainted, stale: sample(c), embedded: sample(embedded), cors, reloaded: sample(allowed), blocked: sample(blocked) };
  }, png);
  const visible = [239, 50, 16, 255], empty = [0, 0, 0, 0];
  assert.deepEqual(sampled, { clean: visible, tainted: true, stale: empty, embedded: visible, cors: visible, reloaded: empty, blocked: empty });
  console.log('[snapshot] embedded, CORS, blocked and re-tainted canvas passed');
}

(async () => {
  for (const tier of ['balanced', 'full']) await checkRenderer(tier);
})().catch(error => { console.error(error); process.exitCode = 1; });
