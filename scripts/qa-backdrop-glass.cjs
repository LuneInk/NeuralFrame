'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { expect } = require('@playwright/test');
const { launchFixture } = require('../test/fixtures/launch-electron.cjs');
const { qaOutput } = require('../test/fixtures/qa-output.cjs');
const { buttonContrast } = require('./qa-surface-motion.cjs');

function instrument() {
  const stats = window.glassStats = { contexts: 0, requests: 0, draws: 0, uploads: 0, screenUploads: 0, frames: 0 };
  const raf = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = callback => { stats.frames++; return raf(callback); };
  const contexts = window.glassContexts = new Set();
  const get = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function(type, ...args) {
    const gl = get.call(this, type, ...args);
    if (type !== 'webgl2') return gl;
    stats.requests++;
    if (gl && !contexts.has(gl)) {
      contexts.add(gl);
      stats.contexts++;
      for (const method of ['texImage2D', 'texSubImage2D', 'drawArrays']) {
        const original = gl[method].bind(gl);
        gl[method] = (...params) => {
          if (method === 'drawArrays') stats.draws++;
          else {
            stats.uploads++;
            // New controls upload local strips as they enter the viewport.
            // Re-uploading a whole window texture on scroll would be a regression.
            const source = params.at(-1);
            const index = method === 'texImage2D' ? 3 : 4;
            const w = params.length >= 9 ? params[index] : source?.width;
            const h = params.length >= 9 ? params[index + 1] : source?.height;
            if (w >= innerWidth && h >= innerHeight) stats.screenUploads++;
          }
          return original(...params);
        };
      }
    }
    return gl;
  };
}

// Local artwork goes through the same loader, dominant-tint calculation and
// decode callbacks as a library entry. No game, network or profile is required.
async function testLibrary() {
  const [base] = await window.lab.library();
  const art = body => 'data:image/svg+xml,' + encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="960" height="540">' + body + '</svg>');
  const plain = color => art('<rect width="960" height="540" fill="' + color + '"/>');
  const busy = art('<rect width="960" height="540" fill="#ffed00"/><path fill="#ff003d" d="M220 0H960V540H450Z"/>' +
    '<path fill="#0016ed" d="M0 440L920 95L960 540H0Z"/>' +
    Array.from({ length: 55 }, (_, i) => '<path stroke="#00ffcb" stroke-width="4" d="M' + (i * 20) + ' 0l-150 540"/>').join('') +
    '<text x="33" y="300" fill="black" stroke="white" font-family="Arial" font-size="140" font-weight="bold">QA 2077</text>');
  const sunset = art('<defs><linearGradient id="a" x2="1" y2=".2"><stop stop-color="#006698"/><stop offset=".37" stop-color="#00061b"/>' +
    '<stop offset=".78" stop-color="#fa6b52"/><stop offset="1" stop-color="#45194e"/></linearGradient></defs>' +
    '<rect width="960" height="540" fill="url(#a)"/><circle cx="708" cy="102" r="60" fill="#ffcb92"/>' +
    '<path fill="#031125" d="M0 230L170 135L390 190L470 120L640 211L900 140L960 160V540H0Z"/>' +
    '<path fill="#0ca7bc" d="M0 465L230 238L360 340L530 275L800 540H0Z"/>' +
    '<path fill="#020326" d="M0 340L230 393L400 275L670 410L880 280L960 330V540H0Z"/>');
  const samples = { Sunset: sunset, White: plain('white'), Black: plain('black'), Neon: busy, Empty: null };
  window.qa.setLibraryGames(Object.entries(samples).map(([name, url], i) => ({
    ...base, name, key: 'backdrop-' + name, dir: i ? 'D:\\QA\\' + name : base.dir,
    poster: url ? { url, custom: true } : undefined, tile: url, hero: undefined,
  })));
  window.qa.setDiagnosticBudget({ estimatedTotalMB: 4096, vramTotalMB: 8192, usagePercent: 50, headroomMB: 4096, level: 'safe' });
  window.qa.setDiagnosticConflicts([{ severity: 'warning', code: 'QA_WARN', message: 'QA non-blocking' },
    { severity: 'error', code: 'DUPLICATE_HOOK', message: 'QA hook conflict' }]);
  window.qa.setRuntimeOverride({ processState: 'stopped', nr: { state: 'stopped', label: '游戏未运行' }, mfg: { state: 'stopped', label: '游戏未运行' } });
}

async function measureBackdrop(page, app, light, cover) {
  const result = await page.evaluate(expectCover => {
    const layer = document.querySelector(expectCover ? '.game-detail-backdrop canvas:last-child' : '.app-backdrop canvas:last-child');
    const pixels = layer.getContext('2d').getImageData(0, 0, layer.width, layer.height).data;
    const linear = Array.from({ length: 256 }, (_, i) => i <= 10 ? i / 3294.6 : ((i / 255 + .055) / 1.055) ** 2.4);
    let low = 1, high = 0, edge = 0;
    for (let i = 0; i < pixels.length; i += 4) {
      const l = .2126 * linear[pixels[i]] + .7152 * linear[pixels[i + 1]] + .0722 * linear[pixels[i + 2]];
      low = Math.min(low, l); high = Math.max(high, l);
      if ((i / 4) % layer.width) for (let j = 0; j < 3; j++) edge = Math.max(edge, Math.abs(pixels[i + j] - pixels[i + j - 4]));
    }
    const text = {
      title: '.game-identity h1',
      body: '.game-setup .setup-combo-item dd',
      note: '.game-setup .setup-pref-note',
    };
    const samples = Object.entries(text).map(([name, selector]) => {
      const node = document.querySelector(selector), r = node.getBoundingClientRect();
      const ink = getComputedStyle(node).color.match(/\d+/g).slice(0, 3).map(Number);
      const rect = { x: Math.floor(r.left + 2), y: Math.floor(r.top + r.height / 2),
        width: Math.max(1, Math.min(240, Math.floor(r.width) - 4)), height: 1 };
      return { name, rect, ink };
    });
    return { low, high, edge, samples, selector: Object.values(text).join(',') };
  }, cover);
  const { low, high, edge, samples, selector } = result;
  assert.ok(light ? low >= .68 && high <= .86 : low >= .02 && high <= .08, JSON.stringify(result));
  assert.ok(edge < 32, 'high-frequency artwork leaked into the background ' + edge);
  // Sample the real composited fill exactly under the text, without moving it.
  const hide = await page.addStyleTag({ content: selector + ' {visibility:hidden !important}' });
  let contrast;
  try {
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    contrast = await app.evaluate(async ({ BrowserWindow }, samples) => {
      const contents = BrowserWindow.getAllWindows()[0].webContents;
      const linear = i => i <= 10 ? i / 3294.6 : ((i / 255 + .055) / 1.055) ** 2.4;
      const l = (r, g, b) => .2126 * linear(r) + .7152 * linear(g) + .0722 * linear(b) + .05;
      const ratios = {};
      for (const { name, rect, ink } of samples) {
        const image = await contents.capturePage(rect);
        const pixels = image.toBitmap();
        const text = l(...ink);
        let minimum = Infinity;
        for (let i = 0; i < pixels.length; i += 4) {
          const bg = l(pixels[i + 2], pixels[i + 1], pixels[i]);
          minimum = Math.min(minimum, Math.max(bg / text, text / bg));
        }
        ratios[name] = minimum;
      }
      return ratios;
    }, samples);
  } finally { await hide.evaluate(el => el.remove()); }
  for (const [name, ratio] of Object.entries(contrast)) {
    assert.ok(Number.isFinite(ratio) && ratio >= 7, name + ' contrast ' + ratio);
    contrast[name] = +ratio.toFixed(2);
  }
  return { low: +low.toFixed(4), high: +high.toFixed(4), maxChannelStep: edge, contrast };
}

// Verify official Liquid Glass UI v4 GlassButton hover/press swell, gel pull,
// stationary idle convergence, off-button cancel, and primary contrast.
async function checkCommands(app, page, theme) {
  // Software WebGL still paints real glass. Only the pointer springs are off.
  const reduced = await page.locator('html').getAttribute('data-motion') === 'reduced';
  async function checkSize(button, pos, min) {
    if (reduced) {
      await page.evaluate(() => new Promise(requestAnimationFrame));
      assert.deepEqual(await measure(button), pos, 'Reduced press must keep its original hit area');
    } else await expect.poll(async () => (await measure(button)).w / pos.w).toBeGreaterThan(min);
  }
  const icon = page.locator('.game-actions .favorite-button');
  const wide = page.locator('.game-detail .apply-bar button.primary');
  const measure = async button => {
    const box = await button.boundingBox();
    return { x: box.x + box.width / 2, y: box.y + box.height / 2, w: box.width, h: box.height };
  };
  const release = async button => {
    await page.mouse.move(1, 1);
    await page.mouse.up();
    await expect.poll(() => button.evaluate(b => [b.style.scale, b.style.translate])).toEqual(['', '']);
  };

  if (theme === 'dark') {
    await page.mouse.move(1, 1);
    await page.waitForTimeout(200);
    await expect(icon).toHaveAttribute('data-glass-ready', '');
    const pos = await measure(icon);
    const was = await icon.getAttribute('aria-pressed');
    await page.mouse.move(pos.x, pos.y);
    await checkSize(icon, pos, 1.02);
    await page.mouse.down();
    await checkSize(icon, pos, 1.05);
    await page.mouse.move(pos.x + 28, pos.y - 6, { steps: 8 });
    if (!reduced) await expect.poll(async () => (await measure(icon)).x - pos.x).toBeGreaterThan(2);
    await idle(page, 'Stationary pull');
    const pulled = await measure(icon);
    if (reduced) assert.deepEqual(pulled, pos, 'Reduced motion must not pull the icon');
    else assert.ok(pulled.x > pos.x && pulled.y < pos.y, 'Pulled icon follows pointer offset: ' + JSON.stringify({ pos, pulled }));
    await release(icon);
    assert.equal(await icon.getAttribute('aria-pressed'), was, 'dragging off the button must not activate it');
    await expect.poll(async () => Math.hypot((await measure(icon)).x - pos.x, (await measure(icon)).w - pos.w)).toBeLessThan(0.5);
  }

  await expect(wide).toBeEnabled();
  await expect(wide).toHaveAttribute('data-glass-ready', '');
  await page.mouse.move(1, 1);
  await page.waitForTimeout(220);
  const restContrast = await buttonContrast(app, wide);
  assert.ok(restContrast >= 4.5, theme + ' primary rest contrast ' + restContrast);
  const pos = await measure(wide);
  await page.mouse.move(pos.x, pos.y);
  await page.mouse.down();
  await page.waitForTimeout(180);
  const pressedContrast = await buttonContrast(app, wide, true, true);
  assert.ok(pressedContrast >= 4.5, theme + ' primary pressed contrast ' + pressedContrast);
  await page.mouse.move(pos.x + pos.w * .22, pos.y, { steps: 5 });
  await checkSize(wide, pos, 1.04);
  await page.mouse.move(pos.x - pos.w / 2 - 48, pos.y, { steps: 6 });
  if (reduced) assert.deepEqual(await measure(wide), pos, 'Reduced motion must not translate the action');
  else await expect.poll(async () => (await measure(wide)).x - pos.x).toBeLessThan(-2);
  await release(wide);
  await expect.poll(async () => Math.hypot((await measure(wide)).x - pos.x, (await measure(wide)).w - pos.w)).toBeLessThan(0.5);
  console.log('Liquid commands', theme, 'contrast', { rest: +restContrast.toFixed(2), pressed: +pressedContrast.toFixed(2) });
}

async function checkDarkEdges(page, accelerated) {
  const { fills, hasCardCanvas } = await page.evaluate(() => {
    const root = document.querySelector('.app-content');
    const fills = ['--panel-fill', '--glint'].map(key => getComputedStyle(root).getPropertyValue(key));
    const cardCanvas = document.querySelector('.game-overview > canvas');
    return { fills, hasCardCanvas: Boolean(cardCanvas && cardCanvas.width > 0 && cardCanvas.height > 0) };
  });
  for (const fill of fills) assert.doesNotMatch(fill, /radial-gradient|135deg/, 'no paired lights on dark glass');
  if (accelerated) assert.ok(hasCardCanvas, 'Game overview frosted GlassLayer canvas is painted');
  else await expect(page.locator('.game-overview')).not.toHaveAttribute('data-glass-ready', '');
}

async function checkScrolling(page) {
  const scroller = page.locator('.game-detail .detail-scroll:visible').first();
  await scroller.evaluate(el => { el.scrollTop = 0; });
  await page.mouse.move(1, 1);
  await page.waitForTimeout(500);
  const data = await scroller.evaluate(async el => {
    const distance = Math.min(el.scrollHeight - el.clientHeight, 240);
    // Lens canvases deliberately overhang their host to draw refraction. Their
    // relative position, including that padding, must stay fixed while scrolling.
    const offset = canvas => {
      const rect = canvas.getBoundingClientRect(), host = canvas.parentElement.getBoundingClientRect();
      return [rect.left - host.left, rect.top - host.top];
    };
    const anchors = [...el.querySelectorAll('[data-glass-ready] > canvas')]
      .filter(canvas => canvas.clientWidth)
      .map(canvas => ({canvas, origin: offset(canvas), left: canvas.offsetLeft, top: canvas.offsetTop}));
    let drift = 0, layoutDrift = 0;
    const start = { ...window.glassStats }, times = [];
    const tick = () => new Promise(done => requestAnimationFrame(t => { times.push(t); done(); }));
    for (let i = 1; i <= 24; i++) {
      el.scrollTop = distance * i / 24;
      await tick();
      for (const {canvas, origin, left, top} of anchors) {
        layoutDrift = Math.max(layoutDrift, Math.abs(canvas.offsetLeft - left), Math.abs(canvas.offsetTop - top));
        const [x, y] = offset(canvas);
        drift = Math.max(drift, Math.abs(x - origin[0]), Math.abs(y - origin[1]));
      }
    }
    await tick();
    const stats = window.glassStats;
    const deltas = times.slice(1).map((t, i) => t - times[i]).sort((a, b) => a - b);
    return {
      distance: el.scrollTop, anchors: anchors.length, layoutDrift, drift, dpr: devicePixelRatio,
      draws: stats.draws - start.draws, uploads: stats.uploads - start.uploads,
      screenUploads: stats.screenUploads - start.screenUploads,
      medianMs: +deltas[12].toFixed(2),
      p95Ms: +deltas[22].toFixed(2),
      glErrors: [...window.glassContexts].map(gl => gl.getError()),
    };
  });
  console.log('Scroll', JSON.stringify(data));
  assert.ok(data.distance > 0 && data.anchors > 0 && data.draws > 0, 'Expected glass controls to render during scrolling');
  assert.equal(data.layoutDrift, 0, 'Glass canvas layout moved inside its control');
  // On fractional Windows scale factors the compositor rounds positions to
  // the nearest device pixel (e.g. 0.4 CSS px at 125%). Keep the layout exact.
  const tolerance = Number.isInteger(data.dpr) ? .1 : .501 / data.dpr;
  assert.ok(data.drift < tolerance, 'Glass canvases drifted relative to their controls');
  assert.equal(data.screenUploads, 0, 'Unexpected full-window texture upload on scroll');
  assert.ok(data.glErrors.every(e => e === 0), 'WebGL contexts must stay error-free during scroll: ' + JSON.stringify(data.glErrors));
  await scroller.evaluate(el => { el.scrollTop = 0; });
  return data;
}

async function idle(page, name) {
  const cdp = await page.context().newCDPSession(page);
  let paints = 0;
  try {
    await cdp.send('LayerTree.enable');
    cdp.on('LayerTree.layerPainted', () => { paints++; });
    const read = () => page.evaluate(() => ({ ...window.glassStats }));
    await expect.poll(async () => {
      const a = await read();
      const painted = paints;
      // Reflections (400 ms) can queue text coverage (500 ms) in turn.
      // Require silence past both deadlines before the independent 650 ms check.
      await page.waitForTimeout(1000);
      const b = await read();
      return paints === painted && b.frames === a.frames && b.draws === a.draws && b.uploads === a.uploads;
    }, { timeout: 6000, intervals: [100], message: name + ' did not reach idle within 6s' }).toBe(true);
    const before = await read();
    paints = 0;
    await page.waitForTimeout(650);
    const after = await read();
    assert.deepEqual(after, before, name + ' must have no rAF requests, draws or uploads');
    assert.equal(paints, 0, name + ' must have no page repaint');
    console.log(name, JSON.stringify({ frames: after.frames - before.frames, draws: after.draws - before.draws, paints }));
  } finally { await cdp.detach(); }
}

async function run() {
  const { glass } = qaOutput();
  const output = glass && path.join(glass, 'backdrops');
  if (output) fs.mkdirSync(output, { recursive: true });
  const { app, close } = await launchFixture({ env: { NEURALFRAME_QA_MOTION: '1' } });
  const errors = [], warnings = [];
  try {
    const page = await app.firstWindow();
    page.on('pageerror', e => errors.push(e.message));
    page.on('console', m => { if (m.type() === 'error') errors.push(m.text()); if (m.type() === 'warning') warnings.push(m.text()); });
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].show());
    const viewport = async (width, height) => {
      await app.evaluate(({ BrowserWindow }, [w, h]) => BrowserWindow.getAllWindows()[0].setContentSize(w, h), [width, height]);
      await page.setViewportSize({ width, height });
    };
    await viewport(1672, 941);
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.addInitScript(instrument);
    await page.reload({ timeout: 30000 });
    const root = page.locator('html'), nav = page.getByRole('navigation');
    const go = async name => {
      await nav.getByRole('tab', { name, exact: true }).click();
      await expect(nav).not.toHaveAttribute('data-glass-moving', '');
    };
    const choose = async (name, value) => {
      await page.getByRole('combobox', { name, exact: true }).click();
      await page.getByRole('option', { name: value, exact: true }).click();
      await expect(page.locator('[data-glass-popup][data-open]')).toHaveCount(0);
    };
    const snap = async name => {
      await page.mouse.move(1, 1);
      await page.waitForTimeout(420);
      if (!output) return;
      const png = await app.evaluate(async ({ BrowserWindow }, size) => {
        const wc = BrowserWindow.getAllWindows()[0].webContents;
        return (await wc.capturePage({ x: 0, y: 0, ...size })).toPNG().toString('base64');
      }, page.viewportSize());
      fs.writeFileSync(path.join(output, name + '.png'), Buffer.from(png, 'base64'));
    };
    const select = async name => {
      await page.locator('.game-list').getByRole('button', { name: new RegExp(name) }).click();
      await expect(page.locator('.game-identity h1')).toHaveText(name);
      await expect(page.locator('.game-detail-backdrop canvas')).toHaveCount(name === 'Empty' ? 0 : 1);
    };

    await expect(root).toHaveAttribute('data-motion-preference', 'auto');
    await expect(root).toHaveAttribute('data-backdrop', 'cover');
    assert.equal(await page.evaluate(() => localStorage.getItem('neuralframe.motionQuality')), null);
    const scan = page.getByRole('button', { name: '扫描游戏库', exact: true });
    await expect(scan).toBeEnabled();
    await page.evaluate(testLibrary);
    const homeCard = page.locator('.home-continue');
    await expect(homeCard).toBeVisible();
    await expect.poll(() => page.evaluate(() => window.glassStats.requests)).toBeGreaterThan(0);

    const device = await page.evaluate(() => {
      const gl = [...window.glassContexts][0], ext = gl?.getExtension('WEBGL_debug_renderer_info');
      return {
        title: document.title, url: location.href,
        renderer: !gl ? null : ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : '',
        dpr: devicePixelRatio, width: innerWidth, height: innerHeight,
        motion: document.documentElement.dataset.motion,
        contexts: window.glassStats.contexts,
      };
    });
    console.log('Device', JSON.stringify(device));
    const accelerated = device.contexts > 0;
    let scroll;
    if (accelerated) await expect(homeCard).toHaveAttribute('data-glass-ready', '');
    else {
      await expect(root).toHaveAttribute('data-motion', 'reduced');
      await expect(homeCard).not.toHaveAttribute('data-glass-ready', '');
    }

    await go('设置');
    await require('./qa-motion-budget.cjs')(page, device.renderer);
    await go('首页');
    await scan.click();
    await go('游戏');
    await select('Sunset');
    await expect(page.locator('.game-setup')).toBeVisible();

    if (accelerated) {
      const card = page.locator('.game-overview');
      await expect(card).toHaveAttribute('data-glass-ready', '');
      const rim = card.locator(':scope > canvas');
      await expect(rim).toBeVisible();
      await expect.poll(() => rim.evaluate(el => {
        if (el.width === 0 || el.height === 0) return false;
        const data = el.getContext('2d').getImageData(0, 0, el.width, el.height).data;
        let visible = 0;
        for (let i = 3; i < data.length; i += 4) if (data[i] > 0) { visible++; if (visible > 50) return true; }
        return false;
      })).toBe(true);
      await snap('full-setup');

      // Hidden pages remain mounted; toggling Home <-> Games keeps both glass cards ready.
      for (const view of ['首页', '游戏', '首页', '游戏']) {
        await go(view);
        await expect(view === '首页' ? page.locator('.home-continue[data-glass-ready]') : card).toBeVisible();
      }
      scroll = await checkScrolling(page);
      await idle(page, 'Full idle');

      await page.evaluate(() => window.dispatchEvent(new Event('blur')));
      await expect(root).toHaveAttribute('data-background', '');
      await idle(page, 'Unfocused');
      await page.evaluate(() => window.dispatchEvent(new Event('focus')));
      await expect(root).not.toHaveAttribute('data-background');

      await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].hide());
      await expect(root).toHaveAttribute('data-window-hidden', '');
      await idle(page, 'Hidden');
      await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].show());
      await expect(root).not.toHaveAttribute('data-window-hidden');

      await page.evaluate(() => window.qa.setRuntimeOverride(null));
      const gameTab = async name => {
        const tabs = page.locator('.game-detail .tabs-capsule');
        await tabs.getByRole('tab', { name, exact: true }).click();
        await expect(tabs).not.toHaveAttribute('data-glass-moving', '');
      };
      await gameTab('运行诊断');
      await expect(root).toHaveAttribute('data-game-running', '');
      await gameTab('画质与补帧');
      await idle(page, 'In game');
      await go('设置');
      await expect(page.getByText(/游戏运行中，界面动效已暂停/)).toBeVisible();
      await go('游戏');
      await page.evaluate(() => window.qa.setRuntimeOverride({ processState: 'stopped', nr: { state: 'stopped', label: '游戏未运行' }, mfg: { state: 'stopped', label: '游戏未运行' } }));
      await gameTab('运行诊断');
      await expect(root).not.toHaveAttribute('data-game-running');
      await gameTab('画质与补帧');
      assert.ok(await page.evaluate(() => window.glassStats.contexts <= 2),
        'Shared Liquid Glass WebGL2 contexts stay bounded (<= 2)');
    }

    const reports = {};
    for (const [theme, label] of [['dark', '深色'], ['light', '浅色']]) {
      if (theme === 'light') {
        await go('设置');
        await choose('主题', label);
        await expect(root).toHaveAttribute('data-theme', theme);
        await go('游戏');
      }
      for (const name of ['White', 'Black', 'Neon', 'Empty', 'Sunset']) {
        await select(name);
        await snap(theme + '-' + name.toLowerCase());
        reports[theme + '-' + name] = await measureBackdrop(page, app, theme === 'light', name !== 'Empty');
        console.log(theme, name, JSON.stringify(reports[theme + '-' + name]));
      }
      if (theme === 'dark') await checkDarkEdges(page, accelerated);
      if (accelerated) await checkCommands(app, page, theme);
      await page.getByRole('tab', { name: '兼容与显存', exact: true }).click();
      await page.getByRole('tabpanel').getByRole('button', { name: '重新检查', exact: true }).click();
      await expect(page.locator('.vram-bar')).toBeVisible();
      await page.locator('.game-detail .detail-scroll:visible').first().evaluate(el => { el.scrollTop = 0; });
      await snap(theme + '-diagnostics');
      await page.getByRole('tab', { name: '画质与补帧', exact: true }).click();
      await expect(page.locator('.game-detail .tabs-capsule')).not.toHaveAttribute('data-glass-moving', '');
    }

    await go('设置');
    await snap('light-appearance');
    await choose('主题', '深色');
    await expect(root).toHaveAttribute('data-theme', 'dark');
    await page.getByRole('combobox', { name: '背景风格', exact: true }).click();
    await snap('style-picker');
    await page.getByRole('option', { name: '柔和流光', exact: true }).click();
    await expect(page.locator('[data-glass-popup][data-open]')).toHaveCount(0);
    await expect(root).toHaveAttribute('data-backdrop', 'aurora');
    await go('游戏');
    await expect(page.locator('.game-detail-backdrop canvas')).toHaveCount(0);
    await expect(page.locator('.app-backdrop canvas')).toBeVisible();
    await snap('aurora');
    await checkDarkEdges(page, accelerated);

    await go('设置');
    await choose('背景风格', '极简纯色');
    await go('游戏');
    await expect(page.locator('.app-backdrop canvas, .game-detail-backdrop canvas')).toHaveCount(0);
    await snap('solid');
    await checkDarkEdges(page, accelerated);

    await go('设置');
    await choose('界面动效', '精简动效');
    await page.reload({ timeout: 30000 });
    await expect(root).toHaveAttribute('data-motion', 'reduced');
    await expect(root).toHaveAttribute('data-backdrop', 'solid');
    await go('设置');
    await choose('背景风格', '封面沉浸');
    await choose('界面动效', '自动（按性能）');
    await viewport(960, 680);
    await snap('appearance-compact');
    await page.reload({ timeout: 30000 });
    await expect(root).toHaveAttribute('data-motion-preference', 'auto');
    await expect(root).toHaveAttribute('data-backdrop', 'cover');
    await go('设置');
    await expect(page.getByRole('combobox', { name: '界面动效' })).toContainText('自动（按性能）');
    await expect(page.getByRole('combobox', { name: '背景风格' })).toContainText('封面沉浸');
    assert.deepEqual(errors, []);
    if (output) fs.writeFileSync(path.join(output, 'measurements.json'), JSON.stringify({ device, scroll, reports, warnings, errors }, null, 2));
    console.log('PASS: appearance settings, AA/AAA contrast targets, backdrop pixels, power, idle and scroll', { accelerated, warnings, errors });
  } finally { await close(); }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
