'use strict';

const assert = require('node:assert/strict');
const { expect } = require('@playwright/test');
const { dismissGlassToasts, launchFixture } = require('../test/fixtures/launch-electron.cjs');

const button = (root, name) => root.getByRole('button', {name, exact:true});
const settle = node => node.evaluate(async el => {
  await Promise.allSettled(el.getAnimations().map(a => a.finished));
});

// Reverse in the next frame, without Playwright waiting for the first exit.
async function reversePanel(toggle, panel) {
  await toggle.click();
  await expect(panel).toBeVisible();
  await settle(panel);
  const closing = await toggle.evaluate(async el => {
    el.click();
    await new Promise(requestAnimationFrame);
    const body = document.getElementById(el.getAttribute('aria-controls'));
    const inert = body?.inert || !body || body.hidden;
    el.click();
    return inert;
  });
  assert.ok(closing, 'A closing panel must not accept focus');
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  await expect(panel).toBeVisible();
  await expect(panel).toHaveJSProperty('inert', false);
  await settle(panel);
  await toggle.click();
  await expect(panel).toBeHidden();
}

async function run() {
  const {app, close} = await launchFixture({env:{NEURALFRAME_QA_MOTION:'1', NEURALFRAME_QA_PAUSE_LIBRARY:'1'}});
  try {
    const page = await app.firstWindow();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await app.evaluate(({BrowserWindow}) => BrowserWindow.getAllWindows()[0].show());
    await page.emulateMedia({reducedMotion:'no-preference'});
    await page.getByRole('navigation').waitFor();
    await page.evaluate(() => {
      localStorage.setItem('neuralframe.motionQuality', 'full');
      localStorage.setItem('neuralframe.fontScale', '18');
    });
    const { forced } = await require('./qa-renderer.cjs').reloadWithRenderer(page);
    await expect(page.locator('html')).toHaveAttribute('data-motion', forced ? 'reduced' : 'full');
    await page.evaluate(() => {
      const dir = 'D:\\QA\\Game';
      const game = {key:'qa', dir, launcher:'Steam', name:'The Witcher 3: Wild Hunt - Complete Edition',
        searchAliases:['巫师3：狂猎 完全版'], cached:{ok:true, api:'DX12', dlss:'310.5.0'}};
      // A running-game snapshot intentionally suspends decorative effects.
      window.qa.setRuntimeOverride({processState:'stopped',
        nr:{state:'stopped',label:'游戏未运行'}, mfg:{state:'stopped',label:'游戏未运行'}});
      window.qa.setLibraryGames([game]);
      window.qa.setRecents([{dir, at:Date.now(), route:'feeder'}]);
      window.qa.setHistoryRows([{id:'test', dir, name:'示例', action:'install', date:new Date().toISOString(),
        exe:dir+'\\Game.exe', api:'D3D12', added:1, replaced:0}]);
      window.qa.finishLibrary();
    });
    const go = async name => {
      await page.getByRole('navigation').getByRole('tab', {name, exact:true}).click();
      await settle(page.locator('.page-slot:not([hidden])'));
    };
    const hero = page.locator('.home-continue');
    await expect(hero).toContainText('Feeder + ReShade');
    for (const width of [960, 1050, 1051, 1280]) {
      await page.setViewportSize({width, height:800});
      const overflow = await hero.locator('.home-route-pill, time').evaluateAll(items =>
        items.filter(el => !el.clientWidth || el.clientWidth + 1 < el.scrollWidth).map(el => el.textContent));
      assert.deepEqual(overflow, [], 'route and timestamp at ' + width);
    }
    const scan = button(page, '扫描游戏库');
    await expect(scan.locator('.action-confirmed')).toHaveCount(0);
    await page.locator('.home-tools').evaluate(tools => {
      window.countRolls = [];
      const observer = new MutationObserver(records => {
        for (const {target} of records) {
          if (!target.hasAttribute('data-previous')) continue;
          window.countRolls.push([target.dataset.previous, target.textContent, target.getAnimations().length]);
        }
      });
      observer.observe(tools, {subtree:true, attributes:true, attributeFilter:['data-previous']});
    });
    await page.evaluate(() => {
      const game = i => ({key:'qa'+i, name:'Fixture '+i, launcher:'Steam',
        dir:'D:\\QA\\Game'+(i || ''), cached:{ok:true,api:'DX12'}});
      window.qa.setLibraryGames([game(0),game(1)]);
    });
    await scan.click();
    await expect(scan.locator('.action-confirmed')).toHaveCount(1);
    await expect(button(page, '查看全部游戏（2）')).toBeVisible();
    await expect(page.locator('.motion-count [data-previous]')).toHaveCount(0);
    assert.deepEqual(await page.evaluate(() => window.countRolls), forced ? [] : [['1','2',1]],
      'The new count must be announced once, with a roll only when motion is enabled');
    await page.evaluate(() => {
      window.qa.setScanResult('D:\\QA\\Game', {ok:false});
      window.qa.setLibraryGames([{key:'qa', name:'Fixture', dir:'D:\\QA\\Game', launcher:'Steam'}]);
    });
    await scan.click();
    await expect(button(page,'查看全部游戏（1）')).toBeVisible();
    await expect(scan).toBeEnabled();
    await expect(scan.locator('.action-confirmed')).toHaveCount(0);
    await go('游戏');
    await reversePanel(button(page,'筛选游戏'), page.locator('#game-list-filters'));
    const favorite = page.locator('.game-detail .favorite-button');
    const pulse = await favorite.evaluate(async el => {
      el.click();
      const until = performance.now() + 2000;
      while (performance.now() < until) {
        await new Promise(requestAnimationFrame);
        if (el.getAttribute('aria-pressed') === 'true' &&
            el.querySelector('svg')?.getAnimations().some(a =>
              a.effect.getKeyframes().some(k => k.transform?.includes('rotate')))) return true;
      }
      return false;
    });
    await expect(favorite).toHaveAttribute('aria-pressed', 'true');
    assert.equal(pulse, !forced, 'Only a confirmed favorite change with motion enabled should pulse the star ' +
      JSON.stringify(await favorite.evaluate(el => ({pressed:el.getAttribute('aria-pressed'),
        root:{...document.documentElement.dataset}, svg:el.querySelector('svg')?.getAttribute('class')}))));
    await favorite.click();
    await expect(favorite).toHaveAttribute('aria-pressed', 'false');
    const copy = button(page,'复制游戏目录');
    await copy.click();
    await expect(copy.locator('.action-confirmed')).toHaveCount(1);
    await page.evaluate(() => window.qa.setClipboardUnavailable(true));
    await copy.click();
    await expect(copy.locator('.action-failed')).toHaveCount(1);
    await expect(copy.locator('.action-confirmed')).toHaveCount(0);
    await page.evaluate(() => window.qa.setClipboardUnavailable(false));
    await dismissGlassToasts(page);
    await go('历史');
    const history = page.locator('.history-entry').first();
    const summary = history.locator('summary');
    await summary.click();
    await expect(history.locator('.history-body')).toBeVisible();
    await summary.click();
    await expect(history.locator('.history-body')).toHaveCount(0);
    await summary.click();
    await expect(button(history,'复制完整记录')).toBeEnabled();
    await summary.click();
    await expect(history.locator('.history-body')).toHaveCount(0);

    await go('组件');
    await reversePanel(button(page,'筛选'), page.locator('.component-catalog > .filter-region'));
    const source = page.locator('.source-settings > summary');
    await source.click();
    await expect(page.locator('.source-settings input[type=url]')).toBeVisible();
    await source.click();
    await expect(page.locator('.source-settings [data-collapsing]')).toHaveCount(0);
    const check = button(page, '检查更新');
    await check.click();
    await expect(check.locator('.action-confirmed')).toHaveCount(1);
    await dismissGlassToasts(page);
    await page.evaluate(() => window.qa.setComponentStatusFixture({updates:{cancelled:true, errors:[], candidates:[]}}));
    await check.click();
    await expect(page.locator('[data-glass-toast]').filter({hasText:'已取消检查'})).toBeVisible();
    await expect(check.locator('.action-confirmed')).toHaveCount(0);
    await page.evaluate(() => window.qa.setComponentStatusFixture(null));
    await dismissGlassToasts(page);
    await go('叠加层');
    const open = button(page,'交互预览');
    const material = name => page.getByRole('radiogroup',{name,exact:true}).locator('[data-glass-highlight]').evaluate(el => {
      const s = getComputedStyle(el);
      return [s.backgroundColor, s.backgroundImage, s.border, s.boxShadow];
    });
    const primary = await material('主题配色');
    await open.click();
    const dialog = page.getByRole('dialog',{name:'外观预览'});
    await expect(dialog).toBeVisible();
    assert.deepEqual(await material('预览主题配色'), primary);
    await settle(dialog);
    const wasClosing = await button(dialog,'关闭预览').evaluate(async el => {
      const parent = el.closest('dialog');
      el.click();
      await Promise.resolve();
      return parent.inert || !parent.open;
    });
    assert.ok(wasClosing);
    await expect(dialog).toHaveCount(0);
    await expect(open).toBeFocused();
    await go('游戏');
    const filter = button(page,'筛选游戏');
    await filter.click();
    const body = page.locator('#game-list-filters');
    await settle(body);
    await filter.evaluate(el => el.click());
    await page.emulateMedia({reducedMotion:'reduce'});
    await expect(page.locator('html')).toHaveAttribute('data-motion','reduced');
    await expect(body).toHaveCount(0);
    await favorite.click();
    await expect(favorite).toHaveAttribute('aria-pressed','true');
    assert.equal(await favorite.locator('svg').first().evaluate(el => el.getAnimations().length), 0);
    await go('历史');
    await summary.click();
    await expect(history.locator('.history-body')).toBeVisible();
    await summary.click();
    await expect(history.locator('.history-body')).toHaveCount(0);
    await expect(page.locator('[data-collapsing],dialog[data-closing]')).toHaveCount(0);
    assert.deepEqual(errors, []);
    console.log('UI feedback passed: responsive header, scan, count animation, favorite, copy failure, filter reversals, history teardown, check cancellation, preview, focus and reduced motion.');
  } finally {
    await close();
  }
}

run().catch(error => { console.error(error); process.exitCode = 1; });
