const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { expect } = require('@playwright/test');
const { dismissGlassToasts, launchFixture } = require('../test/fixtures/launch-electron.cjs');
const { qaOutput } = require('../test/fixtures/qa-output.cjs');
const { buttonContrast, captureSurface } = require('./qa-surface-motion.cjs');
const verifyNavigationDrag = require('./qa-navigation-drag.cjs');

// Optional local measurement from the same Windows per-engine counters used
// by Task Manager. Restrict the sample to this fixture's own GPU process.
async function measureWindowsGpu(app) {
  const pid = await app.evaluate(({app}) => app.getAppMetrics().find(p => p.type === 'GPU')?.pid);
  if (!Number.isSafeInteger(pid)) return null;
  const { execFile } = require('node:child_process');
  const { promisify } = require('node:util');
  const script = `$ErrorActionPreference='Stop'
    1..3 | ForEach-Object {
      $rows = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -Filter "Name LIKE 'pid_${pid}_%'" | Where-Object { $_.Name.StartsWith('pid_${pid}_') })
      if ($rows.Count) { ($rows | Measure-Object -Property UtilizationPercentage -Maximum).Maximum }
      Start-Sleep -Milliseconds 1050
    }`;
  const { stdout } = await promisify(execFile)('powershell.exe', ['-NoProfile','-NonInteractive','-Command',script], {windowsHide:true, timeout:20000});
  return stdout.trim() ? stdout.trim().split(/\s+/).map(Number) : null;
}

// Count WebGL2 requests and draws before application startup, including blocked ones.
function installProbe(block) {
  const stats = window.glassQA = { requests: 0, contexts: 0, draws: 0, frames: 0 };
  const context = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function(kind, ...args) {
    if (!['webgl2', 'webgl', 'experimental-webgl'].includes(kind)) return context.call(this, kind, ...args);
    stats.requests++;
    const gl = block ? null : context.call(this, kind, ...args);
    if (gl) {
      stats.contexts++;
      const draw = gl.drawArrays.bind(gl);
      gl.drawArrays = (...args) => { stats.draws++; return draw(...args); };
    }
    return gl;
  };
  const frame = window.requestAnimationFrame;
  window.requestAnimationFrame = cb => { stats.frames++; return frame.call(window, cb); };
}

async function checkButtonRelease(app, page, button) {
  await button.scrollIntoViewIfNeeded();
  await page.mouse.move(1, 1);
  await page.waitForTimeout(220);
  await expect(button).toHaveAttribute('data-glass-ready', '');
  const rest = await button.boundingBox();
  const reduced = await page.locator('html').getAttribute('data-motion') === 'reduced';
  await button.hover();
  if (reduced) assert.deepEqual(await button.boundingBox(), rest, 'Reduced hover must keep the button stationary');
  else await expect.poll(async () => (await button.boundingBox()).width).toBeGreaterThan(rest.width + 1);
  await page.mouse.down();
  if (reduced) assert.deepEqual(await button.boundingBox(), rest, 'Reduced press must keep the button stationary');
  else await expect.poll(async () => (await button.boundingBox()).width).toBeGreaterThan(rest.width + 3);
  // A canvas can extend beyond the toolbar without the actual button
  // being visible there. Hit-test the expanded end of the pressed face.
  await expect.poll(() => button.evaluate(el => {
    const r = el.getBoundingClientRect();
    return el.contains(document.elementFromPoint(r.right - 2, r.top + r.height / 2));
  }), { message: 'The expanded button edge must stay inside its clip' }).toBe(true);
  if (reduced) await expect(button).not.toHaveAttribute('data-press-light');
  else await expect(button).toHaveAttribute('data-press-light', '');
  // Let the SDK's press light reach full strength before reading it.
  await page.waitForTimeout(300);
  const contrast = await buttonContrast(app, button, true, true);
  assert.ok(contrast >= 4.5, (await button.innerText()) + ' held contrast ' + contrast);
  // Release outside the button to leave its dialog closed.
  await page.mouse.move(1, 1);
  await page.mouse.up();
  await expect(button).not.toHaveAttribute('data-press-light', '');
  await expect.poll(() => button.evaluate(el => [el.style.scale, el.style.translate]), {
    message: 'Release must clear press scale/translate back to resting glass',
  }).toEqual(['', '']);
  await expect.poll(async () => Math.abs((await button.boundingBox()).width - rest.width)).toBeLessThan(0.5);
  await expect(page.getByRole('dialog')).toHaveCount(0);
}

async function checkSelectionFace(track, next, theme) {
  await expect(track).not.toHaveAttribute('data-glass-moving', '');
  const observer = await track.evaluateHandle(el => {
    let sawMoving = false;
    const mo = new MutationObserver(() => {
      if (el.hasAttribute('data-glass-moving')) sawMoving = true;
    });
    mo.observe(el, { attributes: true, attributeFilter: ['data-glass-moving'] });
    return {
      saw() { return sawMoving || el.hasAttribute('data-glass-moving'); },
      stop() { mo.disconnect(); },
    };
  });
  await next.click();
  if (await next.evaluate(() => document.documentElement.dataset.motion === 'reduced')) {
    await expect(next.locator('[data-glass-highlight]')).toBeVisible();
    assert.equal(await observer.evaluate(o => o.saw()), false, 'Reduced selection must snap');
  } else await expect.poll(() => observer.evaluate(o => o.saw()), { timeout: 3000 }).toBe(true);
  await expect(track).not.toHaveAttribute('data-glass-moving', '');
  await observer.evaluate(o => o.stop());
  await observer.dispose();

  const hl = next.locator('[data-glass-highlight]');
  await expect(hl).toHaveCount(1);
  const dark = theme === 'dark';
  await expect(hl).toHaveCSS('background-color', dark ? 'rgba(0, 0, 0, 0.34)' : 'rgba(0, 0, 0, 0.075)');
  await expect(hl).toHaveCSS('background-image', 'none');
  await expect(hl).toHaveCSS('box-shadow', 'none');
  await expect(hl).toHaveCSS('border-width', '0px');
  await expect(next).toHaveCSS('color', dark ? 'rgb(122, 192, 255)' : 'rgb(0, 85, 179)');
  const aligned = await next.evaluate(el => {
    const face = el.getBoundingClientRect();
    const highlight = el.querySelector('[data-glass-highlight]').getBoundingClientRect();
    return Math.abs(highlight.left - face.left) < 2 && Math.abs(highlight.right - face.right) < 2 &&
      Math.abs(highlight.top - face.top) < 2 && Math.abs(highlight.bottom - face.bottom) < 2 &&
      getComputedStyle(el.querySelector('[data-glass-highlight]')).opacity === '1';
  });
  assert.ok(aligned, 'The highlight lands on the same four edges as the selected option');
}

async function checkSearchRows(page, goto) {
  for (const [name, selector] of [['首页', '.home-tools'], ['游戏', '.game-search'], ['组件', '.component-toolbar'], ['历史', '.history-filters']]) {
    await goto(name);
    const row = page.locator(selector + ':visible').first();
    const field = row.locator('.library-search input');
    await expect(field).toBeVisible();
    await expect.poll(() => row.evaluate(el => {
      const search = el.querySelector('.library-search');
      const input = search.querySelector('input');
      const metrics = document.createElement('canvas').getContext('2d');
      metrics.font = getComputedStyle(input, '::placeholder').font;
      const buttons = [...el.querySelectorAll('button')].filter(b => b.offsetWidth);
      return {
        fits: !!input.placeholder && metrics.measureText(input.placeholder).width <= input.clientWidth,
        aligned: buttons.length > 1 && buttons.every(b => Math.abs(b.offsetHeight - search.offsetHeight) <= 1),
      };
    }), { message: name + ' search hint, clear button and toolbar height' }).toEqual({ fits: true, aligned: true });
    if (name === '游戏') {
      await field.hover();
      await expect(page.locator('#control-tooltip')).toContainText('EXE');
      await page.mouse.move(1, 1);
    }
  }
}

async function checkFallbackPopups(page, goto) {
  const combo = name => page.getByRole('combobox', { name, exact: true });
  const button = name => page.getByRole('button', { name, exact: true });
  const popup = page.locator('[data-glass-popup][data-open]').last();
  const check = async (trigger, dark) => {
    await trigger.click();
    await expect(popup).toHaveAttribute('data-glass-off', '');
    const contrast = await popup.evaluate((el, dark) => {
      const context = document.createElement('canvas').getContext('2d');
      const rgb = color => {
        context.clearRect(0, 0, 1, 1);
        context.fillStyle = color;
        context.fillRect(0, 0, 1, 1);
        return [...context.getImageData(0, 0, 1, 1).data];
      };
      const luminance = rgb => {
        const [r, g, b] = rgb.map(x => x / 255).map(x => x <= .04045 ? x / 12.92 : ((x + .055) / 1.055) ** 2.4);
        return .2126 * r + .7152 * g + .0722 * b;
      };
      const bg = rgb(getComputedStyle(el).backgroundColor);
      // Composite on the worst-case page behind the translucent fallback.
      const base = luminance(bg.map(c => c * bg[3] / 255 + (dark ? 255 - bg[3] : 0)));
      const item = el.querySelector(':is([role="menuitem"],[role="option"]):not([data-disabled],[data-destructive])');
      const ink = luminance(rgb(getComputedStyle(item).color));
      return (Math.max(base, ink) + .05) / (Math.min(base, ink) + .05);
    }, dark);
    assert.ok(contrast >= 4.5, 'Fallback popup text contrast: ' + contrast);
    await page.keyboard.press('Escape');
    await expect(popup).toHaveCount(0);
  };
  for (const theme of ['浅色', '深色']) {
    const dark = theme === '深色';
    await goto('设置');
    await combo('主题').click();
    await page.getByRole('option', { name: theme, exact: true }).click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', dark ? 'dark' : 'light');
    await check(combo('界面动效'), dark);
    await goto('游戏');
    await check(button('更多操作').last(), dark);
    await goto('叠加层');
    await check(button('更多叠加层操作'), dark);
    await goto('组件');
    await button('缓存管理').click();
    await check(combo('闲置时间'), dark);
    await expect(page.getByRole('dialog')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(button('缓存管理')).toBeFocused();
  }
}

async function checkShortSelect(page, name) {
  const trigger = page.getByRole('combobox', { name, exact: true });
  await trigger.click();
  const popup = page.locator('[data-glass-popup][data-open]').last();
  await expect(popup).toBeVisible();
  await expect(popup).not.toHaveAttribute('data-glass-arriving', '');
  const list = popup.getByRole('listbox');
  await page.waitForTimeout(180);
  const size = () => list.evaluate(el => {
    const pop = el.closest('[data-glass-popup]');
    const box = pop.getBoundingClientRect();
    const option = el.querySelector('[role="option"]:last-child'), last = option.getBoundingClientRect();
    return {
      height: Math.round(el.offsetHeight),
      horizontalOverflow: el.scrollWidth - el.clientWidth,
      inside: box.left >= 0 && box.right <= innerWidth && box.top >= 0 && box.bottom <= innerHeight,
      hittable: option.contains(document.elementFromPoint(last.x + last.width / 2, last.y + last.height / 2)),
    };
  });
  const opening = await size();
  assert.ok(opening.inside && opening.hittable && opening.horizontalOverflow <= 1,
    name + ' has no horizontal overflow and stays hittable: ' + JSON.stringify(opening));
  await page.waitForTimeout(1800);
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  assert.deepEqual(await size(), opening, name + ' keeps the same bounds after the glass goes idle');
  await page.keyboard.press('Escape');
  await expect(popup).toHaveCount(0);
}

async function checkScrollableSelect(page) {
  const trigger = page.getByRole('combobox', { name: '渲染 API', exact: true });
  await trigger.click();
  const popup = page.locator('[data-glass-popup][data-open]').last();
  await expect(popup).toBeVisible();
  // GlassPopup holds overflow:hidden on the listbox while data-glass-arriving is active.
  await expect(popup).not.toHaveAttribute('data-glass-arriving', '');
  const viewport = popup.getByRole('listbox');
  await expect.poll(() => viewport.evaluate(el => getComputedStyle(el).overflowY)).toMatch(/auto|scroll/);
  const bar = await viewport.evaluate(el => {
    const box = el.getBoundingClientRect(), frame = el.closest('[data-glass-popup]').getBoundingClientRect();
    return {
      inset: Math.min(frame.bottom - box.bottom, frame.right - box.right, box.top - frame.top),
      overflowY: el.scrollHeight - el.clientHeight,
      overflowX: el.scrollWidth - el.clientWidth,
    };
  });
  assert.ok(bar.inset >= 4 && bar.overflowY > 0 && bar.overflowX <= 1,
    'The long list scrolls vertically inside its rounded frame: ' + JSON.stringify(bar));
  const vBox = await viewport.boundingBox();
  await page.mouse.move(vBox.x + vBox.width / 2, vBox.y + vBox.height / 2);
  await expect.poll(async () => {
    await page.mouse.wheel(0, 120);
    return viewport.evaluate(el => el.scrollTop);
  }, { timeout: 5000 }).toBeGreaterThan(0);
  await page.keyboard.press('End');
  const last = viewport.getByRole('option').last();
  await expect(last).toHaveAttribute('data-highlighted', '');
  assert.ok(await last.evaluate(el => {
    const box = el.getBoundingClientRect();
    return el.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
  }), 'The last scrolled option must be hittable');
  await page.keyboard.press('Home');
  await expect(viewport.getByRole('option').first()).toHaveAttribute('data-highlighted', '');
  await expect.poll(() => viewport.evaluate(el => el.scrollTop)).toBe(0);
  await page.keyboard.press('Escape');
  await expect(popup).toHaveCount(0);
}

async function checkSwitchFlicks(page, toggle) {
  await toggle.scrollIntoViewIfNeeded();
  const cdp = await page.context().newCDPSession(page);
  try {
    const gesture = async (distance, seconds) => {
      await expect(toggle).toBeEnabled();
      const box = await toggle.boundingBox();
      const x = box.x + box.width / 2, y = box.y + box.height / 2;
      await page.mouse.move(x, y);
      const start = Date.now() / 1000;
      const send = (type, offset, time, buttons) => cdp.send('Input.dispatchMouseEvent', {
        type, x: x + offset, y, timestamp: start + time, buttons,
        button: 'left', clickCount: type === 'mouseMoved' ? 0 : 1,
      });
      await send('mousePressed', 0, 0, 1);
      await send('mouseMoved', distance, seconds * 0.8, 1);
      await send('mouseReleased', distance, seconds, 0);
    };
    const original = await toggle.getAttribute('aria-checked') === 'true';
    const distance = original ? -7 : 7;
    // Short slow drag (< 50% travel, speed < 0.11 px/ms) snaps back without toggling.
    await gesture(distance, 0.24);
    await expect(toggle).toHaveAttribute('aria-checked', String(original));
    // Short fast flick (speed >= 0.11 px/ms) toggles in the flick direction.
    await gesture(distance, 0.025);
    await expect(toggle).toHaveAttribute('aria-checked', String(!original));
    await gesture(-distance, 0.025);
    await expect(toggle).toHaveAttribute('aria-checked', String(original));

    // pointercancel mid-drag leaves the switch unchanged.
    const box = await toggle.boundingBox();
    const x = box.x + (original ? box.width - 10 : 10), y = box.y + box.height / 2;
    await page.mouse.move(x, y);
    await toggle.evaluate(btn => btn.addEventListener('pointerdown',
      e => { btn.dataset.qaPointer = String(e.pointerId); }, { once: true }));
    await page.mouse.down();
    await page.mouse.move(x + (original ? -24 : 24), y, { steps: 5 });
    await toggle.evaluate(btn => {
      const pointerId = Number(btn.dataset.qaPointer || 1);
      delete btn.dataset.qaPointer;
      if (btn.hasPointerCapture(pointerId)) btn.releasePointerCapture(pointerId);
      btn.dispatchEvent(new PointerEvent('pointercancel', {
        pointerId, pointerType: 'mouse', isPrimary: true, bubbles: true,
      }));
    });
    await page.mouse.move(1, 1);
    await page.mouse.up();
    await expect(toggle).toHaveAttribute('aria-checked', String(original));
  } finally { await cdp.detach(); }
}

async function checkSliderInterruption(page, slider, track) {
  // Windows can cancel drag capture without pointerup. An unrelated pointerId
  // must not cancel the preview, while the active pointer's cancel/blur/release-outside discards it.
  const state = () => slider.evaluate(input => [
    input.value,
    input.closest('.font-scale-control').querySelector('output').textContent,
    document.documentElement.style.getPropertyValue('--user-font-size'),
    localStorage.getItem('neuralframe.fontScale'),
  ]);
  const initial = ['14', '14px', '14px', '14'];
  for (const type of ['pointercancel', 'blur', 'pointermove']) {
    const box = await track.boundingBox();
    const press = await track.evaluateHandle(el => {
      const gesture = { el };
      el.addEventListener('pointerdown', event => { gesture.id = event.pointerId; }, { once: true, capture: true });
      return gesture;
    });
    await page.mouse.move(box.x + box.width / 3, box.y + box.height / 2);
    await page.mouse.down();
    try {
      await page.mouse.move(box.x + box.width + 12, box.y + box.height / 2, { steps: 5 });
      await expect.poll(state).toEqual(['18', '18px', '14px', '14']);
      if (type !== 'blur') {
        // An unrelated pointerId must not discard the active drag preview.
        await press.evaluate(({ id }, eventType) => {
          if (id === undefined) throw Error('Missing slider press');
          window.dispatchEvent(new PointerEvent(eventType, {
            pointerId: id + 1, pointerType: 'mouse', buttons: 0, bubbles: true,
          }));
        }, type);
        await expect(slider).toHaveValue('18');
      }
      await press.evaluate(({ id }, eventType) => {
        if (eventType === 'blur') {
          window.dispatchEvent(new Event('blur'));
        } else {
          window.dispatchEvent(new PointerEvent(eventType, {
            pointerId: id, pointerType: 'mouse', buttons: 0, bubbles: true,
          }));
        }
      }, type);
      await expect.poll(state, { message: 'Discard the preview on ' + type }).toEqual(initial);
    } finally {
      if (type === 'blur') await page.evaluate(() => window.dispatchEvent(new Event('focus')));
      await press.dispose();
      await page.mouse.up();
    }
    await expect.poll(state, { message: 'Do not save after ' + type }).toEqual(initial);
  }
}

async function run(mode, output) {
  const { app, close } = await launchFixture({ env: { NEURALFRAME_QA_SAFE_GRAPHICS: mode === 'safe' ? '1' : '0' } });
  try {
    const p = await app.firstWindow();
    p.setDefaultTimeout(15000);
    const errors = [];
    p.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
    p.on('pageerror', error => errors.push(error.message));
    // This scenario asserts a moving lens. Auto can drop from balanced to
    // reduced during the page sweep. qa-motion-tiers covers that transition.
    if (mode === 'normal') await p.addInitScript(() => localStorage.setItem('neuralframe.motionQuality', 'full'));
    await p.addInitScript(installProbe, mode === 'unavailable');
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].show());
    const { forced } = await require('./qa-renderer.cjs').reloadWithRenderer(p);
    await p.emulateMedia({ reducedMotion: 'no-preference' });
    await p.setViewportSize({ width: 1360, height: 850 });
    if (mode !== 'unavailable') {
      await expect(p.locator('[data-glass-ready]').first()).toBeAttached();
    }
    await p.evaluate(() => window.qa.setRuntimeOverride({ processState: 'stopped',
      nr: { state: 'stopped', label: '游戏未运行' }, mfg: { state: 'stopped', label: '游戏未运行' } }));

    const nav = p.getByRole('navigation');
    const goto = async name => {
      await nav.getByRole('tab', { name, exact: true }).click();
      await expect(nav).not.toHaveAttribute('data-glass-moving', '');
    };
    const stats = () => p.evaluate(() => ({ ...window.glassQA }));
    const snap = async name => {
      if (!output) return;
      // A lingering navigation tooltip can cover the neighbouring tab in a capture.
      await p.mouse.move(1, 1);
      await expect(p.locator('#control-tooltip')).toBeHidden();
      await expect(nav).not.toHaveAttribute('data-glass-moving', '');
      await p.screenshot({ path: path.join(output, name + '.png') });
    };

    const gameSearch = p.getByRole('searchbox', { name: '搜索游戏' });
    await expect(gameSearch).toBeVisible();
    const addGame = p.locator('.home-tools').getByRole('button', { name: '添加游戏', exact: true });
    await expect(addGame).toBeEnabled();
    if (mode === 'unavailable') {
      assert.equal((await stats()).contexts, 0, 'Blocked WebGL2 creates zero contexts');
      await expect(addGame).not.toHaveAttribute('data-glass-ready', '');
    } else {
      await expect(addGame).toHaveAttribute('data-glass-ready', '', { timeout: 90000 });
      assert.equal((await stats()).contexts, 1, 'Glass engine shares a single WebGL2 context on startup');
    }

    await gameSearch.fill('中文');
    await gameSearch.dispatchEvent('keydown', { key: 'Escape', isComposing: true });
    await expect(gameSearch).toHaveValue('中文');
    await gameSearch.press('Escape');
    await expect(gameSearch).toHaveValue('');

    if (mode === 'normal') {
      const viewport = p.viewportSize();
      await p.setViewportSize({ width: 960, height: 680 });
      const segs = p.locator('.home-segments');
      const favorite = segs.getByRole('radio', { name: /收藏/ });
      await expect(favorite).toHaveAttribute('aria-checked', 'false');
      const firstSeg = segs.getByRole('radio').first();
      const fromBox = await firstSeg.boundingBox();
      const favBox = await favorite.boundingBox();
      // Drag toward Favorites then back onto Recent -> keeps Recent checked.
      await p.mouse.move(fromBox.x + fromBox.width / 2, fromBox.y + fromBox.height / 2);
      await p.mouse.down();
      await p.mouse.move(favBox.x + favBox.width / 2, favBox.y + favBox.height / 2, { steps: 5 });
      await p.mouse.move(fromBox.x + fromBox.width / 2, fromBox.y + fromBox.height / 2, { steps: 5 });
      await p.mouse.up();
      await expect(segs).not.toHaveAttribute('data-glass-moving', '');
      await expect(favorite).toHaveAttribute('aria-checked', 'false');
      await favorite.click();
      await expect(favorite).toHaveAttribute('aria-checked', 'true');
      await firstSeg.click();
      await expect(segs).not.toHaveAttribute('data-glass-moving', '');
      await p.setViewportSize(viewport || { width: 1360, height: 850 });
      await p.evaluate(async () => {
        const games = await window.lab.library();
        window.qa.setLibraryGames(games.map((game, i) => ({ ...game, favorite: i < 2 })));
        window.qa.setRecents(games.map((game, i) => ({ dir: game.dir, at: Date.now() - i * 60000, route: 'native' })));
      });
      await p.getByRole('button', { name: '扫描游戏库', exact: true }).click();
    }

    if (mode !== 'unavailable') await verifyNavigationDrag(app, p);
    else await checkFallbackPopups(p, goto);

    await goto('设置');
    if (mode !== 'normal') {
      await expect(p.locator('html')).toHaveAttribute('data-motion', 'reduced');
      const row = p.locator('.setting-row').filter({ has: p.getByRole('combobox', { name: '界面动效', exact: true }) });
      await expect(row).toContainText(mode === 'safe' ? '界面兼容模式已开启' : 'WebGL 不可用');
    }
    const slider = p.getByRole('slider', { name: '界面字体大小' });
    const sliderTrack = p.locator('.font-scale-control [data-slot="slider-track"]');
    await expect(sliderTrack).toBeVisible();
    await expect(p.locator('.page-slot:not([hidden])')).toHaveCSS('transform', 'none');
    await p.locator('.page-slot:not([hidden])').evaluate(el =>
      Promise.allSettled(el.getAnimations({ subtree: true }).map(a => a.finished)));
    if (mode === 'normal') await checkSliderInterruption(p, slider, sliderTrack);

    const box = await sliderTrack.boundingBox();
    await p.mouse.move(box.x + box.width / 3, box.y + box.height / 2);
    await p.mouse.down();
    await p.mouse.move(box.x + box.width + 12, box.y + box.height / 2, { steps: 6 });
    await expect(slider).toHaveValue('18');
    const previewBox = await sliderTrack.boundingBox();
    for (const key of ['x', 'y', 'width']) {
      assert.ok(Math.abs(previewBox[key] - box[key]) <= 1,
        'Font slider moved under the pointer: ' + JSON.stringify({ mode, key, box, previewBox }));
    }
    await expect(p.locator('.font-scale-control output')).toHaveText('18px');
    assert.equal(await p.evaluate(() => document.documentElement.style.getPropertyValue('--user-font-size')), '14px');
    if (mode === 'normal' && (await stats()).contexts) {
      const lens = await p.locator('.font-scale-control canvas').elementHandle();
      try {
        if (output) {
          const image = await captureSurface(app, { x: 0, y: 0, ...p.viewportSize() });
          fs.writeFileSync(path.join(output, 'slider-drag.png'), image);
        }
        const pixels = () => lens.evaluate(canvas => {
          if (!canvas.isConnected) throw Error('Slider canvas detached during the held drag');
          return canvas.toDataURL();
        });
        await p.waitForTimeout(300);
        const dark = await pixels();
        await p.evaluate(() => { document.documentElement.dataset.theme = 'light'; });
        await expect.poll(pixels).not.toBe(dark);
      } finally {
        await lens.dispose();
        await p.evaluate(() => { document.documentElement.dataset.theme = 'dark'; });
      }
    }
    await p.mouse.up();
    await expect.poll(() => p.evaluate(() => document.documentElement.style.getPropertyValue('--user-font-size'))).toBe('18px');
    if (mode === 'normal') {
      await p.setViewportSize({ width: 960, height: 640 });
      await p.getByRole('tab', { name: '游戏库与扫描', exact: true }).click();
      const addFolder = p.getByRole('button', { name: '添加文件夹', exact: true });
      await checkButtonRelease(app, p, addFolder);
      // Enter lights the SDK canvas even when Chromium never sets :active.
      // Suppress the native action so this probe cannot open a folder picker.
      await addFolder.focus();
      await addFolder.evaluate(el => el.addEventListener('keydown', e => e.preventDefault(), { once: true }));
      await p.keyboard.down('Enter');
      try {
        await p.waitForTimeout(300);
        const contrast = await buttonContrast(app, addFolder, false, false);
        assert.ok(contrast >= 4.5, 'Clear button keyboard contrast ' + contrast);
        if (forced) await expect(addFolder).not.toHaveAttribute('data-press-light');
        else await expect(addFolder).toHaveAttribute('data-press-light', '');
        // A pause can consume the keyup. Reset the press before it arrives.
        await p.emulateMedia({ reducedMotion: 'reduce' });
        await expect(addFolder).not.toHaveAttribute('data-press-light', '');
      } finally {
        await p.keyboard.up('Enter');
        await p.emulateMedia({ reducedMotion: 'no-preference' });
      }
      if (forced) await expect(p.locator('html')).toHaveAttribute('data-motion', 'reduced');
      else await expect(p.locator('html')).not.toHaveAttribute('data-motion', 'reduced');
      await expect(addFolder).not.toHaveAttribute('data-press-light', '');
      assert.equal(await addFolder.evaluate(el => {
        const panel = el.closest('.settings-panel');
        return panel.scrollWidth - panel.clientWidth;
      }), 0, 'Releasing at the right edge must not leave a horizontal scroll range');
      await p.getByRole('tab', { name: '数据与缓存', exact: true }).click();
      await checkButtonRelease(app, p, p.getByRole('button', { name: '查看重置选项', exact: true }));
      await p.getByRole('tab', { name: '界面外观', exact: true }).click();
      await checkSearchRows(p, goto);
      await p.setViewportSize({ width: 1360, height: 850 });
      await goto('设置');
    }
    await slider.focus();
    await slider.press('Home');
    await slider.press('ArrowRight');
    await slider.press('ArrowRight');
    await expect(slider).toHaveValue('14');
    if (mode === 'normal') await checkSearchRows(p, goto);

    await goto('叠加层');
    const toggle = p.locator('.overlay-install-toggle').getByRole('switch');
    const initial = await toggle.getAttribute('aria-checked');
    const swBox = await toggle.boundingBox();
    assert.ok(Math.abs(swBox.height - 22) < 0.5 && Math.abs(swBox.width - (137 / 60 * 22)) < 0.5,
      'Overlay switch uses compact sm geometry: ' + JSON.stringify(swBox));
    // A save can temporarily disable the switch on pointerup. The first Space
    // after that save must still work, in addition to repeated presses/clicks.
    for (const [step, input] of ['Space', 'Space', 'click', 'click', 'click', 'Space'].entries()) {
      if (input === 'click') await toggle.click();
      else await toggle.press(input);
      await expect(toggle).toHaveAttribute('aria-checked', step % 2 ? initial : String(initial !== 'true'));
      await expect(toggle).toBeEnabled();
    }
    await checkSwitchFlicks(p, toggle);
    const rect = await toggle.boundingBox();
    const y = rect.y + rect.height / 2;
    await p.mouse.move(rect.x + (initial === 'true' ? rect.width - 10 : 10), y);
    await p.mouse.down();
    await p.mouse.move(rect.x + (initial === 'true' ? 6 : rect.width - 6), y, { steps: 7 });
    await p.mouse.up();
    await expect(toggle).toHaveAttribute('aria-checked', String(initial !== 'true'));

    const contrasts = {};
    if (mode === 'normal') {
      const pages = [['首页', 'home'], ['游戏', 'games'], ['组件', 'library'], ['叠加层', 'overlay'], ['附加组件', 'addons'], ['历史', 'history'], ['设置', 'settings']];
      for (const [theme, label] of [['dark', '深色'], ['light', '浅色']]) {
        await goto('设置');
        await p.getByRole('tab', { name: '界面外观', exact: true }).click();
        await p.getByRole('combobox', { name: '主题', exact: true }).click();
        await p.getByRole('option', { name: label, exact: true }).click();
        await expect(p.locator('html')).toHaveAttribute('data-theme', theme);
        if (theme === 'light') {
          await p.setViewportSize({ width: 780, height: 650 });
          for (const name of ['主题', '语言']) await checkShortSelect(p, name);
          await p.setViewportSize({ width: 1360, height: 850 });
        }
        for (const [title, id] of pages) {
          await goto(title);
          const page = p.locator('.page-slot:not([hidden])');
          await expect(page).toBeVisible();
          await expect(page.locator('.skeleton').first()).toHaveCount(0);
          if (id === 'games' && theme === 'light') await checkScrollableSelect(p);
          if (id === 'home') {
            const primary = page.locator('.home-continue button.primary');
            await p.mouse.move(1, 1);
            await p.waitForTimeout(220);
            contrasts[theme] = await buttonContrast(app, primary);
            assert.ok(contrasts[theme] >= 4.5, theme + ' primary contrast ' + contrasts[theme]);
          }
          await snap(theme + '-' + id);
        }
        const libraryNav = nav.getByRole('tab', { name: '组件', exact: true });
        const hasOptics = (await stats()).contexts > 0;
        if (hasOptics) await checkSelectionFace(nav, libraryNav, theme);
        else await libraryNav.click();
        const manage = p.getByRole('button', { name: '缓存管理', exact: true });
        if (hasOptics) {
          const categories = p.getByRole('radiogroup', { name: '组件分类' });
          const nextIndex = await categories.getByRole('radio').evaluateAll(els => els.findIndex(el => el.getAttribute('aria-checked') === 'false'));
          const next = categories.getByRole('radio').nth(nextIndex);
          await checkSelectionFace(categories, next, theme);
          await checkButtonRelease(app, p, manage);
        }
        await manage.click();
        const modal = p.getByRole('dialog', { name: '组件缓存管理' });
        // The SDK's DOM snapshot needs an actual frosted element behind
        // this popup. A pseudo-element leaves sharp page text in its lens.
        await expect(modal.locator(':scope > .modal-glass')).toHaveCSS('backdrop-filter', /blur\(/);
        await expect(modal.locator(':scope > :is(header, .modal-body, footer)[data-glass-skip]')).toHaveCount(3);
        const select = modal.getByRole('combobox', { name: '闲置时间' });
        await select.click();
        const popup = p.locator('[data-glass-popup][data-open]').last();
        await expect(popup).toBeVisible();
        // Longer menus (e.g. import type) can extend below the dialog.
        // The SDK cannot see ::backdrop, so its blur must cover the viewport.
        await expect.poll(() => modal.evaluate(dialog => {
          const veil = dialog.querySelector('.modal-veil');
          const rect = veil.getBoundingClientRect();
          return getComputedStyle(veil).backdropFilter.includes('blur(') &&
            getComputedStyle(dialog, '::backdrop').backdropFilter === 'none' &&
            Math.abs(rect.top) < 1 && Math.abs(rect.left) < 1 &&
            Math.abs(rect.bottom - innerHeight) < 1 && Math.abs(rect.right - innerWidth) < 1;
        })).toBe(true);
        await pageWaitSettled(p);
        const hit = await select.evaluate(el => {
          const pop = [...document.querySelectorAll('[data-glass-popup][data-open]')].at(-1);
          if (!pop) return false;
          const a = el.getBoundingClientRect(), b = pop.getBoundingClientRect();
          const gap = Math.min(Math.abs(a.bottom - b.top), Math.abs(a.top - b.bottom));
          return gap <= 18 && pop.contains(document.elementFromPoint(b.x + b.width / 2, b.bottom - 12));
        });
        assert.ok(hit, 'The list opens in the top layer anchored to the trigger and accepts hits at its far edge');
        await snap(theme + '-dialog');
        await p.keyboard.press('Home');
        await p.keyboard.press('ArrowDown');
        await p.keyboard.press('Enter');
        await expect(select).toContainText('30 天未使用');
        await modal.getByRole('button', { name: '关闭', exact: true }).last().click();
        await expect(modal).toHaveCount(0);
      }
    }

    await goto('首页');
    await p.mouse.move(1, 1);
    // Dismiss any visible toast before starting the zero-cost idle measurement.
    await dismissGlassToasts(p);
    await expect(p.locator('[data-glass-moving]')).toHaveCount(0);

    const cdp = await p.context().newCDPSession(p);
    await cdp.send('LayerTree.enable');
    let paints = 0;
    cdp.on('LayerTree.layerPainted', () => { paints++; });
    await p.waitForTimeout(1100);
    const idleFrom = await stats();
    paints = 0;
    await p.waitForTimeout(1800);
    const idleTo = await stats();
    assert.equal(idleTo.frames - idleFrom.frames, 0, 'No animation frame requests while idle');
    assert.equal(idleTo.draws - idleFrom.draws, 0, 'No WebGL draws while idle');
    assert.equal(paints, 0, 'No page repaint while idle');
    await cdp.detach();

    assert.ok(idleTo.requests > 0 && idleTo.requests <= 2, 'Each shared glass engine should request WebGL2 at most once');
    if (mode === 'unavailable') {
      assert.equal(idleTo.contexts, 0, 'Blocked WebGL2 creates zero contexts');
      assert.equal(idleTo.draws, 0, 'Blocked WebGL2 performs zero draws');
    } else {
      assert.ok(idleTo.contexts >= 1 && idleTo.contexts <= 2,
        'Liquid Glass UI shares at most two WebGL2 contexts (engine + controls): ' + JSON.stringify(idleTo));
      assert.ok(idleTo.draws > 0, 'Active WebGL2 glass rendered draws');
      if (mode === 'normal' && output && process.platform === 'win32') {
        console.log('Idle GPU engine utilization (%)', await measureWindowsGpu(app).catch(() => null));
      }
    }

    for (const action of ['hide', 'minimize']) {
      await app.evaluate(({ BrowserWindow }, act) => BrowserWindow.getAllWindows()[0][act](), action);
      await expect(p.locator('html')).toHaveAttribute('data-window-hidden', '');
      await p.waitForTimeout(250);
      const hiddenFrom = await stats();
      await p.waitForTimeout(500);
      const hiddenTo = await stats();
      assert.equal(hiddenTo.frames, hiddenFrom.frames, 'No rAF requests while ' + action);
      assert.equal(hiddenTo.draws, hiddenFrom.draws, 'No WebGL draws while ' + action);
      await app.evaluate(({ BrowserWindow }) => {
        const w = BrowserWindow.getAllWindows()[0];
        if (w.isMinimized()) w.restore();
        w.show();
      });
      await expect(p.locator('html')).not.toHaveAttribute('data-window-hidden', '');
    }

    await goto('设置');
    await p.getByRole('tab', { name: '界面外观', exact: true }).click();
    const compatible = p.getByRole('switch', { name: '界面兼容模式' });
    if (mode === 'safe') {
      await compatible.click();
      await expect(compatible).toHaveAttribute('aria-checked', 'false');
      await expect(p.locator('html')).toHaveAttribute('data-safe-graphics', 'true');
    } else {
      await compatible.click();
      await expect(p.locator('html')).toHaveAttribute('data-safe-graphics', 'true');
      await compatible.click();
      await expect(p.locator('html')).toHaveAttribute('data-safe-graphics', 'false');
    }

    await dismissGlassToasts(p);
    await p.mouse.move(1, 1);
    await p.emulateMedia({ reducedMotion: 'reduce' });
    await expect(p.locator('html')).toHaveAttribute('data-motion', 'reduced');
    await slider.focus();
    await slider.press('ArrowRight');
    await expect(slider).toHaveValue('15');
    await expect.poll(() => p.evaluate(() => document.documentElement.style.getPropertyValue('--user-font-size'))).toBe('15px');
    // Font resizing invalidates the reflected surroundings. The engine can
    // defer that request for 400ms and its text cover for 500ms. Require a
    // continuous quiet window beyond both, then verify another 500ms below.
    await expect.poll(async () => {
      const a = await stats();
      await p.waitForTimeout(600);
      const b = await stats();
      return b.frames === a.frames && b.draws === a.draws;
    }, { timeout: 3500, intervals: [100], message: 'Reduced motion rAF did not settle after slider step' }).toBe(true);
    const rmFrom = await stats();
    await p.waitForTimeout(500);
    const rmTo = await stats();
    assert.equal(rmTo.frames - rmFrom.frames, 0, 'Reduced motion stops rAF after step');
    assert.equal(rmTo.draws - rmFrom.draws, 0, 'Reduced motion stops WebGL draws after step');
    assert.deepEqual(errors, []);
    console.log('Desktop glass', mode, { ...idleTo, contrasts, idleFrames: 0, idleDraws: 0, idlePaints: 0, hiddenFrames: 0 });
  } finally { await close(); }
}

async function pageWaitSettled(page) {
  await page.waitForTimeout(300);
}

(async () => {
  const { glass: output } = qaOutput();
  if (output) fs.mkdirSync(output, { recursive: true });
  for (const mode of ['normal', 'safe', 'unavailable']) await run(mode, output);
})().catch(error => { console.error(error); process.exitCode = 1; });
