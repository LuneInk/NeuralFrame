const assert = require('node:assert/strict');
const { expect } = require('@playwright/test');

async function center(locator) {
  const box = await locator.boundingBox();
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

async function waitLensSettled(track) {
  // The lens hides the static highlight only after its first WebGL draw.
  // A single negative check can pass between a click and that first draw.
  await expect.poll(() => track.evaluate(async el => {
    const still = () => el.isConnected && !el.hasAttribute('data-glass-moving') &&
      !el.style.getPropertyValue('--nav-stretch') && !el.style.translate;
    if (!still()) return false;
    await new Promise(requestAnimationFrame);
    if (!still()) return false;
    await new Promise(requestAnimationFrame);
    return still();
  }), { message: 'The previous lens must settle before a new gesture' }).toBe(true);
}

async function drag(page, track, from, to, cancel) {
  await waitLensSettled(track);
  const start = await center(from), end = await center(to);
  // In a grid a pointer exactly halfway between cells can still be in
  // the gap. Move into the destination before inspecting the preview.
  const grid = await track.evaluate(el => el.hasAttribute('data-nav-grid'));
  const ratio = grid ? .75 : .5;
  const half = { x: start.x + (end.x - start.x) * ratio, y: start.y + (end.y - start.y) * ratio };
  const role = await from.evaluate(el => el.getAttribute('role') || el.type);
  const assertSelected = locator => role === 'radio'
    ? expect(locator).toHaveAttribute('aria-checked', 'true')
    : expect(locator).toHaveAttribute('aria-selected', 'true');
  await assertSelected(from);

  const probe = await to.evaluateHandle((el, trackEl) => {
    let clicks = 0;
    let pointerId = 1;
    let sawMoving = false;
    let pressed = false;
    let movingAtPress = false;
    const events = [], listeners = new AbortController();
    const record = event => {
      if (event.type === 'pointerdown') {
        pointerId = event.pointerId;
        pressed = true;
        movingAtPress = trackEl.hasAttribute('data-glass-moving');
      }
      events.push([event.type, Math.round(event.clientX), Math.round(event.clientY), event.buttons]);
    };
    for (const name of ['pointerdown', 'pointermove', 'pointercancel', 'pointerup']) {
      window.addEventListener(name, record, { signal: listeners.signal, capture: true });
    }
    el.addEventListener('click', () => clicks++, { signal: listeners.signal });
    const mo = new MutationObserver(() => {
      if (pressed && trackEl.hasAttribute('data-glass-moving')) sawMoving = true;
    });
    mo.observe(trackEl, { attributes: true, attributeFilter: ['data-glass-moving'] });
    return {
      events,
      getPointerId() { return pointerId; },
      movingAtPress() { return movingAtPress; },
      sawMoving() { return sawMoving; },
      finish() { listeners.abort(); mo.disconnect(); return clicks; },
    };
  }, await track.elementHandle());

  // The glass background can remain ready in the static compatibility tier.
  // Drag behaviour is the same there, but it must not start a moving lens.
  const expectsLens = await page.evaluate(() => document.documentElement.dataset.motion !== 'reduced' &&
    !!document.querySelector('[data-glass-ready]') && !matchMedia('(prefers-reduced-motion: reduce)').matches);
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  assert.equal(await probe.evaluate(p => p.movingAtPress()), false, 'Do not mistake a previous slide for this drag');
  await page.mouse.move(half.x, half.y, { steps: 6 });
  if (expectsLens) {
    try {
      await expect.poll(() => probe.evaluate(p => p.sawMoving()), { timeout: 3000 }).toBe(true);
    } catch (error) {
      console.error('GlassLens did not activate during drag', { start, half, events: await probe.evaluate(p => p.events.slice(-12)) });
      throw error;
    }
  }
  await assertSelected(from);
  await page.mouse.move(end.x, end.y, { steps: 5 });
  if (grid) {
    await expect(to.locator('[data-glass-highlight]')).toHaveCount(1);
    await assertSelected(from);
  } else if (Math.abs(start.y - end.y) < 2) {
    const stretch = () => track.evaluate(el => el.style.getPropertyValue('--nav-stretch'));
    if (expectsLens) await expect.poll(async () => parseFloat(await stretch())).toBeGreaterThan(1);
    else assert.equal(await stretch(), '', 'No base stretch for static tracks');
    const labelX = await to.evaluate(el => {
      const box = el.getBoundingClientRect();
      return box.x + box.width / 2 - (parseFloat(el.closest('[data-glass-host]').style.translate) || 0);
    });
    assert.ok(Math.abs(labelX - end.x) < 2,
      'The lens must keep the original label coordinates during a pull');
  }

  if (cancel === 'return') {
    await page.mouse.move(start.x, start.y, { steps: 5 });
    await page.mouse.up();
  } else if (cancel === 'pointercancel') {
    const pointerId = await probe.evaluate(p => p.getPointerId());
    await page.evaluate(id => {
      window.dispatchEvent(new PointerEvent('pointercancel', {
        pointerId: id, pointerType: 'mouse', isPrimary: true, bubbles: true,
      }));
    }, pointerId);
    await page.mouse.up();
  } else {
    await page.mouse.up();
  }

  await waitLensSettled(track);
  await assertSelected(cancel ? from : to);
  await expect((cancel ? from : to).locator('[data-glass-highlight]')).toHaveCount(1);
  assert.equal(await probe.evaluate(p => p.sawMoving()), expectsLens, 'Drag must respect the effective motion tier');
  assert.equal(await probe.evaluate(p => p.finish()), cancel ? 0 : 1);
  await probe.dispose();
}

async function settingsSwitch(app, page) {
  const toggle = page.getByRole('switch', { name: '关闭窗口时保留托盘' });
  await expect(toggle).toHaveAttribute('aria-checked', 'false');
  // Official Switch size="sm": height = 22px, width = 137 / 60 * 22 ≈ 50.23px.
  const box = await toggle.boundingBox();
  assert.ok(Math.abs(box.height - 22) < 0.5, 'Switch height: ' + box.height);
  assert.ok(Math.abs(box.width - (137 / 60 * 22)) < 0.5, 'Switch width: ' + box.width);

  const left = { x: box.x + 12, y: box.y + box.height / 2 };
  const right = { x: box.x + box.width - 10, y: box.y + box.height / 2 };
  const canvas = toggle.locator('canvas');

  await toggle.evaluate(el => el.addEventListener('pointerdown',
    e => { el.dataset.qaPointer = String(e.pointerId); }, { once: true }));
  await page.mouse.move(left.x, left.y);
  await page.mouse.down();
  if (await page.evaluate(() => (window.glassQA?.contexts ?? 0) >= 2)) {
    // Verify the held lens draws onto the switch canvas and settles to 0 idle draws while stationary.
    await expect.poll(() => canvas.evaluate(el => {
      if (el.width === 0 || el.height === 0) return 0;
      const data = el.getContext('2d').getImageData(0, 0, el.width, el.height).data;
      let opaque = 0;
      for (let i = 3; i < data.length; i += 4) if (data[i] >= 200) opaque++;
      return opaque;
    })).toBeGreaterThan(200);
    await expect.poll(() => page.evaluate(async () => {
      const before = window.glassQA.draws;
      await new Promise(resolve => setTimeout(resolve, 160));
      return window.glassQA.draws - before;
    }), { message: 'A stationary switch press settles' }).toBe(0);
  }

  // Interrupting a mid-track drag with pointercancel must not toggle the switch.
  await page.mouse.move(box.x + box.width * 0.65, left.y, { steps: 4 });
  await toggle.evaluate(el => {
    const pointerId = Number(el.dataset.qaPointer || 1);
    delete el.dataset.qaPointer;
    if (el.hasPointerCapture(pointerId)) el.releasePointerCapture(pointerId);
    el.dispatchEvent(new PointerEvent('pointercancel', {
      pointerId, pointerType: 'mouse', isPrimary: true, bubbles: true,
    }));
  });
  await page.mouse.move(1, 1);
  await page.mouse.up();
  await expect(toggle).toHaveAttribute('aria-checked', 'false');

  // Verify drag-to-toggle + optimistic UI & serialized IPC save + error rollback.
  await page.evaluate(() => window.qa.holdSettingsSave());
  await page.mouse.move(left.x, left.y);
  await page.mouse.down();
  await page.mouse.move(right.x, right.y, { steps: 6 });
  await page.mouse.up();
  await expect(toggle).toHaveAttribute('aria-checked', 'true');
  await expect(toggle).toBeFocused();
  await page.keyboard.press('Space');
  await expect(toggle).toHaveAttribute('aria-checked', 'false');
  assert.deepEqual(await page.evaluate(() => window.qa.audit().trayWrites), [true]);
  await page.evaluate(() => window.qa.finishSettingsSave());
  await expect.poll(() => page.evaluate(() => window.qa.audit().trayWrites)).toEqual([true, false]);
  await expect(toggle).toBeFocused();
  await page.evaluate(() => window.qa.holdSettingsSave());
  await page.keyboard.press('Space');
  await expect(toggle).toHaveAttribute('aria-checked', 'true');
  await expect.poll(() => page.evaluate(() => window.qa.audit().trayWrites)).toEqual([true, false, true]);
  await page.evaluate(() => window.qa.finishSettingsSave('Fixture preference save failed'));
  await expect(toggle).toHaveAttribute('aria-checked', 'false');
}

module.exports = async function verifyNavigationDrag(app, page) {
  const nav = page.getByRole('navigation');
  const item = name => nav.getByRole('tab', { name, exact: true });
  await expect(nav).toHaveAttribute('data-glass-host', '');
  const list = nav.getByRole('tablist');
  await expect(list).toHaveAttribute('aria-orientation', 'vertical');
  await expect(list.getByRole('tab')).toHaveCount(7);
  await item('首页').focus();
  for (const [key, name] of [['ArrowDown', '游戏'], ['ArrowUp', '首页'], ['ArrowUp', '设置'],
    ['ArrowDown', '首页'], ['End', '设置'], ['Home', '首页']]) {
    await page.keyboard.press(key);
    await expect(item(name)).toBeFocused();
    await expect(item(name)).toHaveAttribute('aria-selected', 'true');
    await expect(item(name)).toHaveAttribute('tabindex', '0');
    await expect(list.locator('[role="tab"][tabindex="0"]')).toHaveCount(1);
  }
  await item('首页').hover();
  await drag(page, nav, item('首页'), item('游戏'), 'return');
  await drag(page, nav, item('首页'), item('游戏'), 'pointercancel');
  await drag(page, nav, item('首页'), item('游戏'));

  const strip = page.locator('.tabs-capsule:visible');
  const tabs = strip.getByRole('tab');
  await drag(page, strip, tabs.first(), tabs.last(), 'return');
  await drag(page, strip, tabs.first(), tabs.last());
  await tabs.last().focus();
  await tabs.last().press('Home');
  await expect(tabs.first()).toBeFocused();
  await tabs.first().click();
  await waitLensSettled(strip);

  // Compact viewport keeps all game tabs reachable and draggable without clipping.
  await page.setViewportSize({ width: 580, height: 700 });
  await drag(page, strip, tabs.first(), tabs.last());
  await tabs.last().focus();
  await tabs.last().press('Home');
  await tabs.first().click();
  await waitLensSettled(strip);
  await page.setViewportSize({ width: 1360, height: 850 });

  await item('叠加层').click();
  await waitLensSettled(nav);
  const track = page.getByRole('radiogroup', { name: '监控显示模式', exact: true });
  const radio = name => track.getByRole('radio', { name, exact: true });
  await expect(track).toHaveAttribute('data-glass-host', '');
  const original = (await track.locator('[role="radio"][aria-checked="true"]').innerText()).trim();
  await radio('隐藏').click();
  await waitLensSettled(track);
  await drag(page, track, radio('隐藏'), radio('详细'), 'return');
  await drag(page, track, radio('隐藏'), radio('详细'));
  await drag(page, track, radio('详细'), radio('精简'));
  await radio('精简').focus();
  await radio('精简').press('Control+ArrowRight');
  await expect(radio('精简')).toHaveAttribute('aria-checked', 'true');
  await radio('精简').press('ArrowRight');
  await expect(radio('详细')).toHaveAttribute('aria-checked', 'true');
  await radio(original).click();
  await waitLensSettled(track);

  await drag(page, nav, item('叠加层'), item('设置'));
  const categories = page.getByRole('tablist', { name: '设置分类' });
  const tab = name => categories.getByRole('tab', { name, exact: true });
  await drag(page, categories, tab('界面外观'), tab('窗口与启动'));
  await settingsSwitch(app, page);

  await page.setViewportSize({ width: 780, height: 680 });
  assert.ok((await center(tab('软件更新'))).y > (await center(tab('窗口与启动'))).y + 12,
    'Settings tabs should wrap onto two rows at 780px');
  const notice = page.locator('[data-glass-toast][data-type="error"]').filter({ hasText: 'Fixture preference save failed' });
  await expect(notice).toBeVisible();
  assert.ok((await notice.boundingBox()).y >= (await categories.evaluate(el => el.getBoundingClientRect().bottom)),
    'The failed save message must leave both rows of settings tabs accessible');
  // A same-row drag and a direct click on another row still work.
  await drag(page, categories, tab('窗口与启动'), tab('游戏库与扫描'));
  await tab('软件更新').click();
  await waitLensSettled(categories);
  await expect(tab('软件更新')).toHaveAttribute('aria-selected', 'true');

  await tab('数据与缓存').click();
  await waitLensSettled(categories);
  await page.getByRole('button', { name: '查看重置选项', exact: true }).click();
  const reset = page.getByRole('dialog', { name: '清理缓存并恢复初始状态' });
  await expect(reset).toBeVisible();
  const dialogNotice = reset.locator('[data-glass-toast][data-type="error"]').filter({ hasText: 'Fixture preference save failed' });
  await expect(dialogNotice).toBeVisible();
  await reset.getByRole('button', { name: '取消', exact: true }).click();
  await expect(reset).toHaveCount(0);

  await notice.hover();
  await notice.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(notice).toHaveCount(0);
  await tab('数据与缓存').focus();
  await tab('数据与缓存').press('Home');
  await page.setViewportSize({ width: 960, height: 640 });
  await expect(categories).toHaveAttribute('data-nav-grid', '');
  await tab('界面外观').press('Alt+ArrowDown');
  await expect(tab('界面外观')).toBeFocused();
  await expect(tab('界面外观')).toHaveAttribute('aria-selected', 'true');
  for (const [key, name] of [['ArrowDown', '数据与缓存'], ['ArrowUp', '界面外观'],
    ['ArrowLeft', '软件更新'], ['ArrowUp', '窗口与启动'], ['ArrowRight', '游戏库与扫描'],
    ['ArrowDown', '软件更新'], ['Home', '界面外观']]) {
    await page.keyboard.press(key);
    await expect(tab(name)).toBeFocused();
    await expect(tab(name)).toHaveAttribute('aria-selected', 'true');
  }
  await drag(page, categories, tab('界面外观'), tab('数据与缓存'), 'return');
  await drag(page, categories, tab('界面外观'), tab('软件更新'), 'pointercancel');
  await drag(page, categories, tab('界面外观'), tab('数据与缓存'));
  await expect(tab('数据与缓存')).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(tab('软件更新')).toBeFocused();
  await expect(tab('软件更新')).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('ArrowLeft');
  await expect(tab('数据与缓存')).toBeFocused();
  await drag(page, categories, tab('数据与缓存'), tab('界面外观'));
  await drag(page, categories, tab('界面外观'), tab('软件更新'));
  await tab('软件更新').press('Home');
  await page.setViewportSize({ width: 1360, height: 850 });
  await expect(categories).not.toHaveAttribute('data-nav-grid', '');
  await expect(tab('界面外观')).toBeFocused();
};
