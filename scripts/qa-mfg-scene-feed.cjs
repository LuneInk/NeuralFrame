'use strict';

const assert = require('node:assert/strict');
const path = require('node:path');
const { expect } = require('@playwright/test');
const { horizontalOverflow, launchFixture, selectGameOption } = require('../test/fixtures/launch-electron.cjs');
const { HARDWARE_PROFILES, MODEL_DATABASE, RUNTIME_STACKS } = require('../src/core/neural-models');

async function checkSceneFeed({gpu = 'RTX', localOnly = false, vulkan = false, native = false, upgrade = false} = {}) {
  const nvidia = gpu === 'RTX', arc = gpu === 'Arc';
  const needsStreamline = nvidia && !native;
  const { app, close } = await launchFixture();
  const errors = [];
  try {
    const page = await app.firstWindow();
    page.setDefaultTimeout(9000);
    page.on('pageerror', error => errors.push(error.message));
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].show());
    await page.setViewportSize({ width: 960, height: 800 });
    await page.evaluate(async ({ catalog, apiLabel, localOnly, vulkan, native, upgrade }) => {
      window.qa.setGraphicsEvidence('D:\\QA\\Game', {
        api: vulkan ? 'vulkan' : 'dxgi', apiLabel, bitness: 64,
        hasNativeDlss: native, hasOptiScalerConfig:upgrade, hasXeMfgDlssSrVk:native,
        ...(upgrade && {xeMfgOptiHost:'dx12', sceneFeedHost:true, xeMfgVulkanUpgrade:true, xeMfgHostVersion:'mfgunlocker-v1.8.0'}), hasNativeFg: false, hasNativeDlssFg: false, hasGameStreamlineFg: false,
        hasXeMfgDx12Upscaler: false, hasXeMfgDlssSrDx12: false, hasXeMfgDlssFgDx12: false,
      });
      window.qa.setGraphicsCatalog(catalog);
      window.qa.setEngineCatalog(true);
      await window.lab.componentPrepare();
      const library = await window.lab.libraryComponents();
      const dx = library.packages.find(p => p.id === 'qa-engine-mfg-180');
      const full = vulkan ? {
        ...dx, id:'qa-engine-mfg-181', version:'1.8.1',
        engine:{...dx.engine,version:'1.8.1',capabilities:{...dx.engine.capabilities,sceneFeedVulkan:true}},
      } : dx;
      const single = {
        ...full, id: 'qa-engine-mfg-single', source: 'local-DLL',
        engine: { ...full.engine, capabilities: { ...full.engine.capabilities, sceneFeedStreamline: false } },
      };
      const packages = library.packages.filter(p => !localOnly || p.id !== full.id);
      if (vulkan && !localOnly) packages.push(full);
      window.qa.setComponentStatusFixture({ ...library, packages: [...packages, single] });
    }, {
      localOnly, vulkan, native, upgrade,
      apiLabel: vulkan ? 'Vulkan' : nvidia ? 'DirectX 11' : 'DirectX 12',
      catalog: {
        profiles: HARDWARE_PROFILES, models: MODEL_DATABASE, stacks: RUNTIME_STACKS,
        neuralMode: 'latest_compatible', os: 'Windows_NT 10.0.26100 (x64)',
        gpu: { name: nvidia ? 'NVIDIA GeForce RTX 4070' : arc ? 'Intel Arc B580' : 'AMD Radeon RX 7800 XT',
          nvidiaPresent: nvidia, architecture: { sm: nvidia ? 'sm_89' : null } },
      },
    });
    const nav = page.getByRole('navigation');
    const combo = name => page.getByRole('combobox', { name, exact: true });
    await nav.getByRole('tab', { name: '游戏', exact: true }).click();
    const routes = page.getByRole('radiogroup', { name: '实现方案', exact: true });
    const scene = routes.locator('[data-route="mfg-scene-feed"]');
    await expect(scene).toBeVisible();
    await expect(scene).toBeEnabled();
    await expect(routes).not.toHaveAttribute('data-value', 'mfg-scene-feed');
    await scene.click();
    const panel = page.locator('.frame-generation-panel');
    const preview = panel.getByRole('button', { name: '预览帧生成设置', exact: true });
    await expect(panel).toBeVisible();
    if (vulkan) await expect(panel).toContainText('超分仍由游戏控制');
    await expect(panel).toContainText(upgrade ? '现有宿主 1.8.0' : native ? '使用游戏自带的 DLSS' : nvidia ? 'RTXMFG-Streamline' : 'RTXMFG-XeSS');
    await expect(preview).toBeDisabled();
    const engine = combo('MFG 场景输入引擎版本');
    await engine.click();
    await expect(page.getByRole('option', { name: /1\.7\./ })).toHaveCount(0);
    if (vulkan) await expect(page.getByRole('option',{name:/1\.8\.0/})).toHaveCount(0);
    const version = vulkan ? '1.8.1' : '1.8.0';
    const single = page.getByRole('option', { name: version+' · 已验证 · local-DLL', exact:true });
    const full = page.getByRole('option', { name: version+' · 已验证 · upstream/original', exact:true });
    await expect(single).toHaveCount(needsStreamline ? 0 : 1);
    await expect(full).toHaveCount(localOnly ? 0 : 1);
    if (needsStreamline && localOnly) {
      await page.keyboard.press('Escape');
      await expect(panel).toContainText('缺少 RTXMFG-Streamline 配套文件');
      await expect(panel).toContainText('完整的 MFG Unlocker 官方发布包');
      await expect(preview).toBeDisabled();
      assert.deepEqual(errors, []);
      console.log('PASS RTX scene feed rejects the single-DLL package');
      return;
    }
    const packageId = localOnly ? 'qa-engine-mfg-single' : vulkan ? 'qa-engine-mfg-181' : 'qa-engine-mfg-180';
    await selectGameOption(page,localOnly ? single : full);
    await expect(engine).toHaveText(version+' · 已验证 · '+(localOnly?'local-DLL':'upstream/original'));
    await expect(combo('Intel XeSS 帧生成与 XeLL')).toHaveCount(nvidia ? 0 : 1);
    if (!upgrade) {
      await combo('初始固定倍率（可选）').click();
      await selectGameOption(page,page.getByRole('option', { name: '3×', exact: true }));
    }
    const hosted = vulkan && !native;
    if (arc) {
      await expect(preview).toBeDisabled();
      await expect(panel).toContainText('Intel Arc 的 Vulkan 场景输入需要勾选');
    }
    if (upgrade) {
      const mode = panel.getByRole('checkbox',{name:/使用 OptiScaler 插件模式/});
      await expect(mode).toBeChecked();
      await expect(mode).toBeDisabled();
      await expect(preview).toBeDisabled();
      await expect(panel).toContainText('Vulkan 需要 1.8.1 配套宿主');
      await panel.getByRole('checkbox',{name:/同步更新已识别的 OptiScaler 宿主/}).check();
    } else if (hosted) {
      const toggle = panel.getByRole('checkbox',{name:/使用 OptiScaler 插件模式/});
      await toggle.check();
      await expect(panel).toContainText('winmm.dll');
      await expect(panel).toContainText('Plugin');
      if (!nvidia) await expect(panel).toContainText('XeMFG 生成帧');
      await expect(combo('初始固定倍率（可选）')).toHaveCount(0);
      await expect(combo('Intel XeSS 帧生成与 XeLL')).toHaveCount(0);
      await toggle.uncheck();
      await expect(combo('初始固定倍率（可选）')).toHaveText('保持默认 / 游戏内调节');
      await toggle.check();
    }
    const bilingual = panel.getByRole('checkbox',{name:/使用 RTXManager 双语宿主/});
    const supplement = panel.getByRole('checkbox',{name:/启用 MFG 帧生成补件/});
    const enableBoth = hosted && nvidia && !upgrade;
    if (hosted) {
      await expect(bilingual).toBeEnabled();
      await expect(bilingual).not.toBeChecked();
      if (nvidia) {
        await expect(supplement).toBeEnabled();
        await expect(supplement).not.toBeChecked();
      } else await expect(supplement).toHaveCount(0);
    } else {
      await expect(bilingual).toHaveCount(0);
      await expect(supplement).toHaveCount(0);
    }
    if (enableBoth) {
      await bilingual.check();
      await supplement.check();
      await expect(panel).toContainText('在插件独立目录补齐帧生成和 DLSS 超分运行库');
      await nav.getByRole('tab', {name:'历史',exact:true}).click();
      await nav.getByRole('tab', {name:'游戏',exact:true}).click();
      await expect(bilingual).toBeChecked();
      await expect(supplement).toBeChecked();
    }
    await expect(preview).toBeEnabled();
    await page.mouse.move(0, 0);
    await expect.poll(() => panel.evaluate(horizontalOverflow), 'Scene input controls fit in the panel').toEqual([]);
    // A scrolled glass control can be mounted before its first visible frame.
    // Check the actual pixels or the accessible fallback before recording it.
    if (hosted) {
      await bilingual.scrollIntoViewIfNeeded();
      await expect.poll(() => bilingual.evaluate(button => {
        const canvas = button.querySelector('canvas');
        if (!canvas || getComputedStyle(canvas).visibility === 'hidden')
          return !!button.querySelector('span[aria-hidden="true"]');
        if (!canvas.width || !canvas.height) return false;
        const probe = document.createElement('canvas');
        probe.width = canvas.width;
        probe.height = canvas.height;
        const context = probe.getContext('2d');
        context.drawImage(canvas,0,0);
        const rgba = context.getImageData(0,0,probe.width,probe.height).data;
        return rgba.some((value,i) => i % 4 === 3 && value > 64);
      }), 'The menu checkbox is painted after navigation').toBe(true);
    }
    if (process.env.NEURALFRAME_QA_OUT) {
      // Element-only screenshots omit the composited glass canvases on Electron.
      await panel.scrollIntoViewIfNeeded();
      await page.screenshot({ path: path.join(process.env.NEURALFRAME_QA_OUT, 'scene-'+(vulkan?'vk-':'')+(upgrade?'upgrade':native?'native':nvidia?'rtx':arc?'arc':'amd')+'.png'), animations: 'disabled' });
    }
    await preview.click();
    await expect(page.getByRole('heading', { name: '应用前变更预览' })).toBeVisible();
    const { patch, token } = await page.evaluate(() => window.qa.audit().requests.at(-1));
    assert.equal(token, null);
    assert.equal(patch.route, 'mfg-scene-feed');
    assert.equal(patch.exePath, 'D:\\QA\\Game\\game.exe');
    assert.deepEqual(patch.graphics, { mfgPackageId: packageId, ...(hosted ? {useOptiScaler:true} : {multiplier:3}), ...(upgrade && {upgradeHost:true}),
      ...(enableBoth && {bilingualHost:true,supplementFg:true}) });
    await page.getByRole('button', { name: '取消', exact: true }).click();
    await expect(engine).toHaveText(version+' · 已验证 · '+(localOnly?'local-DLL':'upstream/original'));
    if (nvidia) {
      await nav.getByRole('tab', { name: '设置', exact: true }).click();
      await combo('语言').click();
      await selectGameOption(page,page.getByRole('option', { name: 'English', exact: true }));
      await nav.getByRole('tab', { name: 'Games', exact: true }).click();
      await expect(panel).toContainText(hosted ? 'Insert' : 'Backspace');
      await expect(panel).not.toContainText(/[\u3400-\u9fff]/);
      await expect(page.locator('.engine-version').first()).not.toContainText(/[\u3400-\u9fff]/);
    }
    assert.deepEqual(errors, []);
    console.log('PASS', vulkan ? 'Vulkan' : 'DirectX', upgrade ? 'host upgrade' : native ? 'native DLSS' : gpu, hosted?'plugin':'standalone', 'scene feed selection and preview');
  } finally { await close(); }
}

(async () => {
  await checkSceneFeed();
  await checkSceneFeed({gpu:'Radeon',localOnly:true});
  await checkSceneFeed({localOnly:true});
  await checkSceneFeed({vulkan:true});
  await checkSceneFeed({vulkan:true,native:true,localOnly:true});
  await checkSceneFeed({vulkan:true,gpu:'Radeon',localOnly:true});
  await checkSceneFeed({vulkan:true,gpu:'Arc',localOnly:true});
  await checkSceneFeed({vulkan:true,upgrade:true});
})().catch(error => { console.error(error); process.exitCode = 1; });
