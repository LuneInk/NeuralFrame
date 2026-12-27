const assert = require('node:assert/strict');
const { expect } = require('@playwright/test');

// The select and menu are top-layer popovers. Their content can stay mounted
// while closed. Check focus, hit testing and the trigger's actual ARIA target.
async function openPopup(page, trigger, role) {
  await trigger.click();
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  const list = page.getByRole(role);
  await expect(list).toHaveCount(1);
  await expect(list).toBeVisible();
  await expect(trigger).toHaveAttribute('aria-controls', await list.getAttribute('id'));
  const surface = page.locator('[data-glass-popup]:popover-open');
  await expect(surface).toHaveCount(1);
  await expect.poll(() => surface.evaluate(el => {
    const r = el.getBoundingClientRect();
    return el.contains(document.activeElement) && !el.inert &&
      el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  })).toBe(true);
  return surface;
}

async function expectClosed(page, trigger, role) {
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  await expect(page.getByRole(role)).toHaveCount(0);
  await expect(page.locator('[data-glass-popup]:popover-open')).toHaveCount(0);
}

async function checkDismissal(page, trigger, role, reopen = false) {
  const surface = await openPopup(page, trigger, role);
  const node = await surface.elementHandle();
  // Sample the first closing commit in the renderer. A Playwright round trip
  // may miss the whole transition, especially with reduced motion.
  const closing = await node.evaluateHandle(el => {
    const snapshot = {observed:false, inert:false, intercepted:false};
    const observer = new MutationObserver(() => {
      if (!el.hasAttribute('data-closed') && !el.hasAttribute('data-ending-style') && !el.hidden) return;
      observer.disconnect();
      const r = el.getBoundingClientRect();
      snapshot.observed = true;
      snapshot.inert = el.inert || !el.matches(':popover-open');
      snapshot.intercepted = el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    });
    observer.observe(el, {attributes:true, attributeFilter:['data-closed','data-ending-style','hidden']});
    return {observer, snapshot};
  });
  try {
    await page.keyboard.press('Escape');
    await expect(trigger).toBeFocused();
    await expect(trigger).toHaveAttribute('aria-expanded','false');
    const first = await closing.evaluate(state => state.snapshot);
    if (first.observed) {
      assert.ok(first.inert && !first.intercepted, role + ' releases pointer input before the fade ends');
    } else {
      assert.equal(await node.evaluate(el => el.isConnected), false, role + ' must close or unmount on Escape');
    }
    if (reopen) {
      await openPopup(page, trigger, role);
      await page.keyboard.press('Escape');
      await expect(trigger).toBeFocused();
    }
    await expectClosed(page, trigger, role);
    await expect.poll(() => node.evaluate(el => !el.isConnected ||
      (!el.matches(':popover-open') && !el.contains(document.activeElement) &&
        (!el.getClientRects().length || getComputedStyle(el).pointerEvents === 'none')))).toBe(true);
  } finally {
    await closing.evaluate(state => state.observer.disconnect());
    await closing.dispose();
    await node.dispose();
  }
}

// A live popover follows the trigger when the panel scrolls or the window
// resizes. The trigger may flip sides if the available space changes.
async function expectAttached(trigger) {
  await expect.poll(() => trigger.evaluate(button => {
    const list = document.getElementById(button.getAttribute('aria-controls'));
    const el = list?.closest('[data-glass-popup]:popover-open');
    if (!el) return false;
    const a = button.getBoundingClientRect(), b = el.getBoundingClientRect();
    const gap = Math.max(a.top - b.bottom, b.top - a.bottom);
    return a.left < b.right && b.left < a.right && Math.abs(gap - 12) < 2 &&
      b.left >= -1 && b.right <= innerWidth + 1 && b.top >= -1 && b.bottom <= innerHeight + 1;
  }), {message:'The visible list should follow its trigger'}).toBe(true);
}

module.exports = async function checkMenuMotion(page) {
  const select = page.getByRole('combobox', { name:'渲染资源开销', exact:true });
  const more = page.locator('.game-detail .apply-bar').getByRole('button', { name:'更多操作' });
  const previousViewport = await page.evaluate(() => ({width:innerWidth, height:innerHeight}));
  await page.emulateMedia({ reducedMotion:'no-preference' });
  await checkDismissal(page, select, 'listbox', true);
  // Chromium can scroll overflow:hidden when a control is revealed. The
  // glass behind the other column must not add horizontal scroll range.
  const panelOffset = await select.evaluate(button => {
    const panel = button.closest('.detail-scroll');
    const tabs = panel.closest('.game-detail').querySelector('.tabs');
    const modules = panel.querySelector('.graphics-modules');
    const aligned = () => {
      const a = tabs.getBoundingClientRect(), b = modules.getBoundingClientRect();
      return Math.abs(a.left - b.left) < 1 && Math.abs(a.right - b.right) < 1;
    };
    const before = aligned();
    button.scrollIntoView({block:'center', inline:'center', behavior:'instant'});
    return [before, aligned(), panel.scrollLeft, panel.scrollWidth - panel.clientWidth];
  });
  assert.deepEqual(panelOffset, [true, true, 0, 0], 'Opening a select must leave the modules aligned with the tabs');
  // The filled footer overhangs its panel only by the decorative glass rim.
  // Bringing its action into view must leave both the title bar and page fixed.
  const offset = await more.evaluate(button => {
    const page = button.closest('.page-slot');
    const root = document.getElementById('root');
    button.scrollIntoView({block:'center', inline:'center', behavior:'instant'});
    return [root.scrollLeft, root.scrollTop, page.scrollLeft, page.scrollTop,
      document.querySelector('.titlebar').getBoundingClientRect().top];
  });
  assert.deepEqual(offset, [0, 0, 0, 0, 0], 'Revealing the footer must not scroll the desktop shell');
  await checkDismissal(page, more, 'menu');
  await openPopup(page, more, 'menu');
  await page.keyboard.press('Tab');
  await expectClosed(page, more, 'menu');
  assert.equal(await page.evaluate(() => !!document.activeElement.closest('[role="menu"]')), false);

  await page.getByRole('button', { name:'批量扫描', exact:true }).click();
  const dialog = page.getByRole('dialog', { name:'批量兼容性扫描' });
  await checkDismissal(page, dialog.getByRole('button', { name:'导出完整报告' }), 'menu');
  await expect(dialog).toBeVisible();
  assert.deepEqual(await dialog.evaluate(el => [el.scrollLeft, el.scrollTop]), [0, 0],
    'Focusing a modal action must not shift its header or footer');
  await dialog.getByRole('button', { name:'关闭报告', exact:true }).click();
  await expect(dialog).toBeHidden();

  await openPopup(page, select, 'listbox');
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expectClosed(page, select, 'listbox');
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await openPopup(page, select, 'listbox');
  await page.setViewportSize({width:previousViewport.width - 60, height:previousViewport.height - 30});
  await expectAttached(select);
  await page.setViewportSize(previousViewport);
  const moved = await select.evaluate(button => {
    const panel = button.closest('.detail-scroll');
    const before = button.getBoundingClientRect().top;
    panel.scrollTop += panel.scrollTop > 20 ? -16 : 16;
    return Math.abs(button.getBoundingClientRect().top - before);
  });
  assert.ok(moved > 1, 'the selector scrolled with its containing panel');
  await expectAttached(select);
  const nav = page.getByRole('navigation');
  // Cached pages remain mounted when navigated without an outside pointer press.
  await nav.getByRole('tab', { name:'首页', exact:true }).evaluate(button => button.click());
  await expect(page.getByRole('listbox')).toHaveCount(0);
  await expect(page.locator('[data-glass-popup]:popover-open')).toHaveCount(0);
  await nav.getByRole('tab', { name:'游戏', exact:true }).click();
  await expectClosed(page, select, 'listbox');
  await openPopup(page, more, 'menu');
  await nav.getByRole('tab', { name:'首页', exact:true }).evaluate(button => button.click());
  await expect(page.locator('[data-glass-popup]:popover-open')).toHaveCount(0);
  await nav.getByRole('tab', { name:'游戏', exact:true }).click();
  await expectClosed(page, more, 'menu');

  await page.emulateMedia({ reducedMotion:'reduce' });
  await checkDismissal(page, select, 'listbox');
  await page.emulateMedia({ reducedMotion:'no-preference' });
  const root = page.locator('html');
  const previous = await root.getAttribute('data-safe-graphics');
  try {
    await root.evaluate(el => el.dataset.safeGraphics = 'true');
    // The filled footer overhangs its panel only by the decorative glass rim.
  // Bringing its action into view must leave both the title bar and page fixed.
  const offset = await more.evaluate(button => {
    const page = button.closest('.page-slot');
    const root = document.getElementById('root');
    button.scrollIntoView({block:'center', inline:'center', behavior:'instant'});
    return [root.scrollLeft, root.scrollTop, page.scrollLeft, page.scrollTop,
      document.querySelector('.titlebar').getBoundingClientRect().top];
  });
  assert.deepEqual(offset, [0, 0, 0, 0, 0], 'Revealing the footer must not scroll the desktop shell');
  await checkDismissal(page, more, 'menu');
  } finally {
    await root.evaluate((el, value) => {
      if (value === null) delete el.dataset.safeGraphics;
      else el.dataset.safeGraphics = value;
    }, previous);
    await page.emulateMedia({ reducedMotion:null });
  }
};
