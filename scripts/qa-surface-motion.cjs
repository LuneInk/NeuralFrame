const assert = require('node:assert/strict');
const path = require('node:path');
const { expect } = require('@playwright/test');

async function checkGameTabSwitch(page) {
  const list = page.locator('.game-list');
  const {before, firstFrame} = await list.getByRole('button', {name:/Unconfigured game/}).evaluate(async row => {
    function readTabs() {
      const track = document.querySelector('.game-detail .tabs-capsule[data-glass-host]');
      const active = track.querySelector('[aria-selected="true"]');
      return {
        top: track.getBoundingClientRect().top,
        summaryHeight: document.querySelector('.game-overview .installed-strip').getBoundingClientRect().height,
        fill: getComputedStyle(active).backgroundColor,
        icons: [...track.querySelectorAll('button > svg')].map(icon => icon.getBoundingClientRect().x),
      };
    }
    // Switching away from a pending edit removes its dot. Inspect the very first paint.
    const before = readTabs();
    row.click();
    await new Promise(requestAnimationFrame);
    const firstFrame = readTabs();
    return {before, firstFrame};
  });
  await expect(page.locator('.game-detail h1')).toHaveText('Unconfigured game');
  assert.deepEqual(firstFrame, before, 'Switching games must not flash the selected fill or shift tab labels');
  await expect(page.locator('.game-tab-content')).toHaveAttribute('aria-busy','false');
  const finalY = await page.locator('.game-detail .tabs-capsule').evaluate(el=>el.getBoundingClientRect().top);
  assert.equal(finalY, firstFrame.top, 'Verification arriving after a cold read must not shift tabs');
  await list.getByRole('button', {name:/Workflow test/}).click();
  await expect(page.locator('.game-detail h1')).toHaveText('Workflow test');
}

async function checkPill(target, axis) {
  const track = target.locator('xpath=ancestor::*[@data-glass-host][1]');
  await expect(track).toBeInViewport();
  // Switching games can remount the track. Wait for its own observers and
  // the first paint, even if some other glass host was already ready.
  const webGL = await target.evaluate(() => !!document.querySelector('[data-glass-ready]'));
  // GlassNavTrack keeps the horizontal backing in reduced motion, but
  // deliberately omits the sidebar GlassLayer. Both must align on selection.
  const staticRail = axis === 'm42' && await target.evaluate(() => document.documentElement.dataset.motion === 'reduced');
  if (staticRail) await expect(track).not.toHaveAttribute('data-glass-ready');
  else if (webGL) {
    await expect(track).toHaveAttribute('data-glass-ready', '');
    await expect(track.locator(':scope > canvas').first()).toBeAttached();
  }
  await track.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await expect(track).not.toHaveAttribute('data-glass-moving', '');
  const sample = await target.evaluate(async (button, axis) => {
    const host = button.closest('[data-glass-host]');
    const beforeHl = host.querySelector('[data-glass-highlight]');
    if (!beforeHl) return null;
    const coord = el => {
      const r = el.getBoundingClientRect();
      return axis === 'm42' ? r.top + r.height / 2 : r.left + r.width / 2;
    };
    const from = coord(beforeHl);
    const to = coord(button);
    const expectSlide = !!document.querySelector('[data-glass-ready]') &&
      document.documentElement.dataset.motion !== 'reduced' && !matchMedia('(prefers-reduced-motion: reduce)').matches;
    let sawMoving = false;
    const mo = new MutationObserver(() => {
      if (host.hasAttribute('data-glass-moving')) sawMoving = true;
    });
    mo.observe(host, { attributes: true, attributeFilter: ['data-glass-moving'] });
    button.click();
    const deadline = performance.now() + 2500;
    while (performance.now() < deadline) {
      await new Promise(requestAnimationFrame);
      if (host.hasAttribute('data-glass-moving')) sawMoving = true;
      const hl = button.querySelector('[data-glass-highlight]');
      if (hl && (!expectSlide || sawMoving) && !host.hasAttribute('data-glass-moving') && getComputedStyle(hl).opacity === '1') {
        const a = button.getBoundingClientRect(), b = hl.getBoundingClientRect();
        const aligned = Math.abs(a.left - b.left) < 2 && Math.abs(a.right - b.right) < 2 &&
          Math.abs(a.top - b.top) < 2 && Math.abs(a.bottom - b.bottom) < 2;
        if (aligned) {
          mo.disconnect();
          return { from, to: coord(hl), expected: to, sawMoving, expectSlide, aligned };
        }
      }
    }
    mo.disconnect();
    return null;
  }, axis);
  assert.ok(sample, 'The active glass highlight must move and settle on the clicked option');
  assert.ok(Math.abs(sample.to - sample.from) > 8 && Math.abs(sample.to - sample.expected) < 2, JSON.stringify(sample));
  assert.equal(sample.sawMoving, sample.expectSlide, 'GlassLens must respect the effective motion tier: ' + JSON.stringify(sample));
}

async function checkDisclosure(details) {
  const samples = await details.evaluate(async el => {
    const samples = [];
    for (const open of [true, false]) {
      const before = el.offsetHeight;
      el.querySelector('summary').click();
      await new Promise(requestAnimationFrame);
      const motion = el.getAnimations({subtree:true}).find(a =>
        a.effect.getKeyframes().some(k => 'height' in k || 'blockSize' in k));
      if (document.documentElement.dataset.motion === 'reduced') {
        if (motion) throw Error('Reduced disclosure must not animate');
        samples.push({before, after:el.offsetHeight, open:el.open === open, reduced:true});
        continue;
      }
      // Chromium may omit the native ::details-content pseudo-element from
      // getAnimations(). In that case verify actual layout on painted frames.
      if (!motion && CSS.supports('selector(details::details-content)')) {
        const times = getComputedStyle(el, '::details-content').transitionDuration.split(',');
        const duration = Math.max(...times.map(value => parseFloat(value) * (value.endsWith('ms') ? 1 : 1000)));
        if (!duration || duration > 1000) throw Error('Invalid disclosure duration: ' + duration);
        const heights = [];
        const until = performance.now() + duration;
        do {
          heights.push(el.offsetHeight);
          await new Promise(requestAnimationFrame);
        } while (performance.now() < until);
        const after = el.offsetHeight;
        const during = heights.find(height => height > Math.min(before,after) && height < Math.max(before,after));
        samples.push({before, during, after, open:el.open === open});
        continue;
      }
      if (!motion) throw Error('Disclosure has no size animation');
      motion.pause();
      motion.currentTime = motion.effect.getTiming().duration / 5;
      const during = el.offsetHeight;
      motion.play();
      await motion.finished;
      samples.push({ before, during, after:el.offsetHeight, open:el.open === open });
    }
    return samples;
  });
  for (const {before, during, after, open, reduced} of samples) {
    if (reduced) assert.ok(open && after !== before, JSON.stringify(samples));
    else assert.ok(open && during > Math.min(before,after) && during < Math.max(before,after), JSON.stringify(samples));
  }
}

async function checkGlow(target, expected) {
  await target.hover();
  const writes = await target.evaluate(async el => {
    const box = el.getBoundingClientRect();
    let writes = 0;
    let lastX = el.style.getPropertyValue('--gx');
    let lastY = el.style.getPropertyValue('--gy');
    const observer = new MutationObserver(() => {
      const nextX = el.style.getPropertyValue('--gx');
      const nextY = el.style.getPropertyValue('--gy');
      if (nextX !== lastX || nextY !== lastY) {
        writes++;
        lastX = nextX;
        lastY = nextY;
      }
    });
    observer.observe(el, { attributes:true, attributeFilter:['style'] });
    for (let i = 0; i < 4; i++) {
      el.dispatchEvent(new PointerEvent('pointermove', {bubbles:true, pointerType:'mouse', clientX:box.left+5+i, clientY:box.top+5+i}));
      await new Promise(requestAnimationFrame);
    }
    observer.disconnect();
    return writes;
  });
  if (expected) assert.ok(writes > 0 && writes <= 8, 'Only the two glow coordinates change per frame');
  else assert.equal(writes, 0, 'A surface without a pointer glow receives no --gx/--gy inline writes');
}

async function buttonContrast(app, button, hover = false, pressed = false) {
  const sample = await button.evaluate(async el => {
    await new Promise(requestAnimationFrame);
    await new Promise(requestAnimationFrame);
    // Page entry moves the sampling coordinate and blends the button with the window.
    const slot = el.closest('.page-slot');
    await Promise.allSettled((slot?.getAnimations() || []).map(a => a.finished));
    await Promise.allSettled(el.getAnimations().map(a => a.finished));
    const box = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    const padLeft = parseFloat(style.paddingLeft) || 12;
    // Resolve the actual foreground (including CSS Color 4) to sRGB.
    const swatch = document.createElement('canvas');
    swatch.width = swatch.height = 1;
    const ctx = swatch.getContext('2d');
    ctx.fillStyle = style.color;
    ctx.fillRect(0, 0, 1, 1);
    const ink = [...ctx.getImageData(0, 0, 1, 1).data];
    // Sample the fill inside the left padding, clear of the curved rim and glyphs.
    const dx = Math.max(8, Math.min(Math.floor(padLeft - 3), Math.floor(box.width / 4)));
    return {x:Math.floor(box.left + dx), y:Math.floor(box.top + box.height / 2), hover:el.matches(':hover'), pressed:el.matches(':active'), ink};
  });
  assert.deepEqual([sample.hover,sample.pressed],[hover,pressed]);
  // Locator screenshots scroll their target and can clear :hover/:active in Electron.
  // Capture the painted fill directly without moving the pointer.
  return app.evaluate(async ({ BrowserWindow }, {x,y,ink}) => {
    const image = await BrowserWindow.getAllWindows()[0].webContents.capturePage({x,y,width:1,height:1});
    const [b,g,r] = image.toBitmap();
    const linear = x => x/255 <= 0.04045 ? x/255/12.92 : ((x/255+0.055)/1.055) ** 2.4;
    const luminance = ([r,g,b]) => 0.2126*linear(r) + 0.7152*linear(g) + 0.0722*linear(b);
    const fill = [r,g,b];
    const bg = luminance(fill);
    const fg = luminance(fill.map((channel, i) => channel + (ink[i] - channel) * ink[3] / 255));
    return (Math.max(bg, fg) + .05) / (Math.min(bg, fg) + .05);
  }, sample);
}

module.exports = async function verifySurfaceMotion(app, page, output) {
  const nav = page.getByRole('navigation');
  const graphics = page.getByRole('tab', {name:'Graphics & frame generation'});
  await page.emulateMedia({reducedMotion:'no-preference'});
  // The preceding verification checks use a running game. A matched game
  // deliberately suspends decorative motion.
  await page.evaluate(()=>window.qa.setRuntimeOverride({processState:'stopped',
    nr:{state:'stopped',label:'游戏未运行'},mfg:{state:'stopped',label:'游戏未运行'}}));
  await checkGameTabSwitch(page);
  await expect(page.locator('html')).not.toHaveAttribute('data-game-running');
  await checkPill(page.locator('.tabs [role="tab"]').nth(1), 'm41');
  await graphics.click();
  await expect(page.locator('.tabs-capsule')).not.toHaveAttribute('data-glass-moving', '');
  await checkPill(nav.getByRole('tab',{name:'Settings',exact:true}), 'm42');
  await page.getByRole('tab',{name:'Appearance',exact:true}).click();
  await page.getByRole('combobox',{name:'Theme',exact:true}).click();
  await page.getByRole('option',{name:'Light',exact:true}).click();
  await expect(page.locator('html')).toHaveAttribute('data-theme','light');
  await nav.getByRole('tab',{name:'Games',exact:true}).click();
  await expect(nav).not.toHaveAttribute('data-glass-moving', '');
  const details = page.locator('details.setup-unavailable-routes');
  await checkDisclosure(details);
  const overview = page.locator('.game-overview');
  await checkGlow(graphics, false);
  await checkGlow(nav.getByRole('tab',{name:'Games',exact:true}), false);
  await checkGlow(page.getByRole('combobox',{name:'Rendering API',exact:true}), false);
  await checkGlow(overview, await page.locator('html').getAttribute('data-motion') !== 'reduced');
  const apply = page.locator('.apply-bar button.primary:enabled');
  // GlassButton uses WebGL pointerLight instead of CSS --gx/--gy specular writes.
  await checkGlow(apply, false);
  await expect(apply).toHaveCSS('color','rgb(255, 255, 255)');
  const contrasts = {};
  for (const safe of [false,true]) {
    await page.evaluate(safe=>{document.documentElement.dataset.safeGraphics=String(safe);},safe);
    if (safe) {
      await checkGlow(overview, false);
      await details.locator('summary').press('Enter');
      assert.ok(await details.evaluate(el=>el.open && el.getAnimations({subtree:true}).length===0));
      await details.locator('summary').press('Enter');
    }
    const mode = safe ? 'solid' : 'glass';
    await page.mouse.move(1,1);
    await page.waitForTimeout(180);
    contrasts[mode] = await buttonContrast(app,apply);
    const height = await apply.evaluate(el=>el.offsetHeight);
    await apply.hover({position:{x:10,y:Math.floor(height/2)}});
    await page.waitForTimeout(180);
    contrasts[mode+'Hover'] = await buttonContrast(app,apply,true);
    await page.mouse.down();
    await page.waitForTimeout(180);
    contrasts[mode+'Pressed'] = await buttonContrast(app,apply,true,true);
    await page.mouse.move(1,1);
    await page.mouse.up();
    await page.waitForTimeout(600);
  }
  await page.evaluate(()=>{document.documentElement.dataset.safeGraphics="false";});
  await page.emulateMedia({reducedMotion:'reduce'});
  await checkGlow(overview, false);
  await details.locator('summary').press('Space');
  assert.ok(await details.evaluate(el=>el.open && el.getAnimations({subtree:true}).every(a=>a.effect.getTiming().duration<=1)));
  await details.locator('summary').press('Space');
  await page.emulateMedia({reducedMotion:null});
  for (const [state, ratio] of Object.entries(contrasts)) {
    assert.ok(ratio >= 4.5, state + ' contrast ' + ratio);
  }
  console.log('Light primary contrast',Object.fromEntries(Object.entries(contrasts).map(([key,value])=>[key,Number(value.toFixed(2))])));
  if (output) await page.screenshot({path:path.join(output,'game-light-primary-1440.png'),animations:'disabled'});
  await page.setViewportSize({width:960,height:640});
  await nav.getByRole('tab',{name:'Home',exact:true}).click();
  await page.emulateMedia({reducedMotion:'no-preference'});
  await checkPill(page.getByRole('radio',{name:/Favorites/}), 'm41');
  await page.setViewportSize({width:420,height:640});
  const home = page.getByRole('radiogroup',{name:'Home'});
  const fit = await home.getByRole('radio').evaluateAll(buttons => buttons.map(button => {
    const content = button.querySelector('span:not([data-glass-highlight])') || button;
    const label = document.createRange();
    label.selectNodeContents(content);
    const text = label.getBoundingClientRect(), box = button.getBoundingClientRect();
    return {
      text: content.textContent.trim(),
      fit: text.left >= box.left && text.right <= box.right && text.height <= box.height,
      tLeft: +text.left.toFixed(1), tRight: +text.right.toFixed(1), tH: +text.height.toFixed(1),
      bLeft: +box.left.toFixed(1), bRight: +box.right.toFixed(1), bH: +box.height.toFixed(1),
    };
  }));
  assert.ok(fit.every(item => item.fit), 'Compact home labels fit their segments at the largest English text size: ' + JSON.stringify(fit));
};
module.exports.buttonContrast = buttonContrast;

// Use device pixels without changing the active input surface. Playwright's
// clipped screenshot may resize it during a drag on a scaled desktop.
module.exports.captureSurface = async function captureSurface(app, bounds) {
  const { x, y, width, height } = bounds;
  const left = Math.floor(x), top = Math.floor(y);
  const png = await app.evaluate(async ({ BrowserWindow }, rect) => {
    const image = await BrowserWindow.getAllWindows()[0].webContents.capturePage(rect);
    if (image.isEmpty()) throw Error('Empty compositor capture');
    return image.toPNG().toString('base64');
  }, { x:left, y:top, width:Math.ceil(x + width) - left, height:Math.ceil(y + height) - top });
  return Buffer.from(png, 'base64');
};
