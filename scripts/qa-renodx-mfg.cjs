'use strict';

const assert = require('node:assert/strict');
const path = require('node:path');
const {expect} = require('@playwright/test');
const {launchFixture,openGamePresets,selectGameOption} = require('../test/fixtures/launch-electron.cjs');
const {HARDWARE_PROFILES,MODEL_DATABASE,RUNTIME_STACKS} = require('../src/core/neural-models');
const {route} = require('../src/shared/renodx-mfg');
const {legacy:standalone} = require('../src/core/renodx-mfg-release');

const dir = 'D:\\QA\\Game';
const packageId = '4'.repeat(64);
const out = process.env.NEURALFRAME_QA_OUT;

async function run({vulkan=false,native=false}={}) {
  const {app,close} = await launchFixture();
  const errors = [];
  try {
    const page = await app.firstWindow();
    page.setDefaultTimeout(Number(process.env.NEURALFRAME_QA_TIMEOUT)||15000);
    page.on('pageerror',error=>errors.push(error.message));
    page.on('console',message=>{if (message.type()==='error') errors.push(message.text());});
    const resize = async (width,height) => {
      await app.evaluate(({BrowserWindow},[w,h])=>BrowserWindow.getAllWindows()[0].setContentSize(w,h),[width,height]);
      await page.setViewportSize({width,height});
    };
    await resize(vulkan ? 820 : 1280,840);
    await app.evaluate(({BrowserWindow})=>BrowserWindow.getAllWindows()[0].show());
    const capture = async (name,section) => {
      if (!out) return;
      await section.evaluate(el=>el.scrollIntoView({block:'center',behavior:'instant',container:'nearest'}));
      await page.evaluate(()=>document.fonts.ready.then(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve(true))))));
      await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve(true)))));
      await page.screenshot({path:path.join(out,'reno-'+name+'.png'),scale:'css'});
    };
    await page.evaluate(async({dir,route,packageId,catalog,vulkan,native,standalone})=>{
      window.qa.setRuntimeOverride({processState:'stopped',
        nr:{state:'stopped',label:'游戏未运行'},mfg:{state:'stopped',label:'游戏未运行'}});
      window.qa.setGraphicsEvidence(dir,{
        noNativeFiles:!native,
        api:vulkan?'vulkan':'dxgi',apiLabel:vulkan?'Vulkan':'DirectX 12',bitness:64,
        hasNativeDlss:native,hasNativeDlssFg:native,hasNativeFg:native,hasGameStreamlineFg:false,
        hasGameStreamline:false,hasOptiScalerConfig:false,hasXeMfgDx12Upscaler:false,
      });
      if (native) {
        const checks=[{id:'dlssg-hags-disabled',level:'block',feature:'DLSS-G',reason:'需要开启 HAGS'}];
        window.qa.setGraphicsPreflight(dir,{['0:'+route+':follow']:checks});
        window.qa.setReviewedPlan({token:'blocked',dir,kind:'enhanced',checks,conflicts:[],rows:[{rel:'dxgi.dll',action:'add'}]});
      }
      window.qa.setGraphicsCatalog(catalog);
      await window.lab.componentPrepare();
      const library = await window.lab.libraryComponents();
      const local = {id:packageId,component:route,version:standalone.version,source:'release',present:true,
        files:[{rel:standalone.fileName,size:standalone.size,sha256:standalone.sha256}],
        compatibility:{kind:'route',assessment:'route',gameSelectable:true,ready:false}};
      window.qa.setComponentStatusFixture({...library,packages:[...library.packages,local,
        {...local,id:'5'.repeat(64),source:'wrong-asset',compatibility:{assessment:'verify',gameSelectable:false}}]});
    },{dir,route,packageId,vulkan,native,standalone,catalog:{
      profiles:HARDWARE_PROFILES,models:MODEL_DATABASE,stacks:RUNTIME_STACKS,os:'Windows_NT 10.0.26100 (x64)',
      gpu:{name:'NVIDIA GeForce RTX 4070',nvidiaPresent:true,architecture:{sm:'sm_89'}},
    }});
    const button = (root,name)=>root.getByRole('button',{name,exact:true});
    const nav = name=>page.getByRole('navigation').getByRole('tab',{name,exact:true});
    const routes = page.getByRole('radiogroup',{name:'实现方案',exact:true});
    const panel = page.locator('.reno-mfg');
    const field = key=>panel.locator('[data-reno="'+key+'"]');
    const combo = key=>field(key).getByRole('combobox');
    const toggle = key=>field(key).getByRole('switch');
    const select = async(key,name)=>{
      await combo(key).click();
      await selectGameOption(page,page.getByRole('option',{name,exact:true}));
    };
    const preview = button(panel,'预览帧生成设置');
    const noOverflow = async()=>{
      const overflow = await panel.evaluate(root=>[...root.querySelectorAll('button, [role="switch"], [role="combobox"], .module-field')]
        .filter(element=>{
          const rect=element.getBoundingClientRect(), bounds=root.getBoundingClientRect();
          return rect.width && (rect.right>bounds.right+1 || rect.left<bounds.left-1);
        }).map(element=>element.innerText));
      assert.deepEqual(overflow,[]);
      await expect.poll(()=>panel.evaluate(el=>el.scrollWidth-el.clientWidth)).toBeLessThanOrEqual(1);
      const collisions = await panel.locator('.reno-fields').evaluateAll(groups=>groups.some(group=>{
        const boxes = [...group.children].map(c=>c.getBoundingClientRect());
        return boxes.some((a,i)=>boxes.slice(i+1).some(b=>a.right>b.left+1 && b.right>a.left+1 && a.bottom>b.top+1 && b.bottom>a.top+1));
      }));
      assert.equal(collisions,false);
    };
    await nav('游戏').click({timeout:150000});
    const option = routes.locator('[data-route="'+route+'"]');
    await expect(option).toBeEnabled();
    await expect(option).not.toHaveAttribute('aria-checked','true');
    await option.click();
    console.log('selected',vulkan?'Vulkan':'DX12',native?'native':'scene');
    await expect(panel).toBeVisible();
    await expect(page).toHaveTitle(/NeuralFrame/);
    await expect(page.locator('vite-error-overlay')).toHaveCount(0);
    if (!native) await expect(preview).toBeEnabled();
    await expect(toggle('dynamic')).toHaveCount(vulkan?0:1);
    await expect(panel.locator('[data-reno-plan]')).toContainText('无需额外配套运行库');
    if (native) {
      await expect(field('addFrameGeneration')).toHaveCount(0);
      await expect(panel).toContainText('请在游戏内开启 DLSS 帧生成');
      const blockers=page.locator('.graphics-blockers');
      await expect(blockers).toContainText('需要开启 HAGS');
      await preview.click();
      const dialog=page.getByRole('dialog',{name:'应用前变更预览'});
      await expect(dialog).toContainText('需要开启 HAGS');
      await expect(button(dialog,'确认应用')).toBeDisabled();
      await button(dialog,'取消').click();
      await page.evaluate(()=>window.qa.setReviewedPlan(null));
      await select('renoEngine','XeMFG CUDA');
      await expect(blockers).toHaveCount(0);
      await expect(preview).toBeEnabled();
      await noOverflow();
      assert.deepEqual(errors,[]);
      console.log('PASS native DLSS-G suppresses scene injection and CUDA clears the DLSS-G blocker');
      return;
    }
    await expect(toggle('addFrameGeneration')).not.toBeChecked();
    if (vulkan) {
      await combo('entry').click();
      await expect(page.getByRole('option',{name:'dxgi.dll',exact:true})).toHaveCount(0);
      await selectGameOption(page,page.getByRole('option',{name:'winmm.dll',exact:true}));
      await toggle('addFrameGeneration').click();
      await expect(field('dlssMode')).toBeVisible();
      await noOverflow();
      await capture('vulkan',field('dlssMode'));
      await preview.click();
      await expect(page.getByRole('heading',{name:'应用前变更预览'})).toBeVisible();
      const {patch} = await page.evaluate(()=>window.qa.audit().requests.at(-1));
      assert.equal(patch.graphics.entry,'winmm.dll');
      assert.equal(patch.graphics.addFrameGeneration,true);
      assert.deepEqual(errors,[]);
      console.log('PASS Vulkan loader constraints and scene input');
      return;
    }
    await capture('default',field('addFrameGeneration'));
    await expect(combo('renoPackageId')).toContainText('2.1.1');
    await toggle('addFrameGeneration').click();
    await expect(toggle('sceneFrameGeneration')).toBeChecked();
    await expect(toggle('sceneForce')).not.toBeChecked();
    await expect(toggle('sceneJitter')).toBeChecked();
    await toggle('sceneFrameGeneration').click();
    await expect(field('multiplier')).toHaveCount(0);
    await toggle('sceneFrameGeneration').click();
    await toggle('addFrameGeneration').click();
    await combo('renoPackageId').focus();
    await page.keyboard.press('Enter');
    await expect(page.getByRole('option',{name:'2.0.0 · release',exact:true})).toBeInViewport();
    await capture('package-picker',field('renoPackageId'));
    await page.keyboard.press('Escape');
    await expect(combo('renoPackageId')).toBeFocused();
    await combo('renoPackageId').click();
    await expect(page.getByRole('option',{name:/wrong-asset/})).toHaveCount(0);
    await selectGameOption(page,page.getByRole('option',{name:'2.0.0 · release',exact:true}));
    await select('entry','version.dll');
    await select('multiplier','6×');
    await select('fpsCap','165 FPS');
    await toggle('dynamic').click();
    await select('targetFps','144 FPS');
    await select('dynamicMax','5×');
    await expect(field('fpsCap')).toHaveCount(0);
    await toggle('addFrameGeneration').click();
    for (const key of ['sceneFrameGeneration','sceneForce','sceneJitter']) await expect(field(key)).toHaveCount(0);
    await select('dlssMode','DLAA');
    await toggle('neural').click();
    await select('neuralScale','75%');
    await select('srPreset','K');
    await select('rrPreset','E');
    await select('fgPreset','C');
    await select('runtimeSource','优先本地运行库');
    await select('hdrMode','界面合成');
    await toggle('perfOverlay').click();
    await select('language','English');
    await capture('dynamic',field('dynamic'));
    await select('renoEngine','XeMFG CUDA');
    for (const key of ['dynamic','multiplier','srPreset','rrPreset','fgPreset','sceneDlss','dlssMode','fpsCap','runtimeSource']) {
      await expect(field(key)).toHaveCount(0);
    }
    await select('xeMultiplier','3×');
    await expect(panel.locator('[data-reno-plan]')).toContainText('XeFG + XeLL');
    await expect(panel.locator('[data-reno-plan]')).not.toContainText('DLSS SR');
    await select('renoEngine','XeMFG DLSS-G');
    await expect(combo('multiplier')).toHaveText('6×');
    await expect(field('fgPreset')).toHaveCount(0);
    await expect(panel.locator('[data-reno-plan]')).toContainText('DLSS SR');
    await field('fpsCap').locator('.pending-field-reset').click();
    await expect(combo('fpsCap')).toHaveText('不限制');
    await select('renoEngine','NVIDIA DLSS-G');
    await expect(toggle('dynamic')).toBeChecked();
    await expect(combo('targetFps')).toHaveText('144 FPS');
    await noOverflow();
    await capture('options',field('rrPreset'));
    await openGamePresets(page);
    const presets = page.getByRole('dialog',{name:'本地配置预设'});
    await presets.getByRole('textbox',{name:'预设名称'}).fill('Reno QA');
    await button(presets,'保存当前配置').click();
    await button(presets,'导出预设 Reno QA').click();
    const preset = await page.evaluate(()=>window.qa.audit().presetExported);
    assert.equal(preset.route,route);
    assert.equal(preset.settings.graphics.renoPackageId,packageId);
    assert.equal(preset.settings.graphics.targetFps,144);
    assert.ok(preset.settings.neuralModelId);
    assert.ok(!JSON.stringify(preset).includes('game.exe'));
    await page.evaluate(p=>window.qa.setPresetImport({...p,name:'Reno import'}),preset);
    await button(presets,'导入预设').click();
    await button(page,'仅导入预设').click();
    await button(presets,'关闭').click();
    await select('renoEngine','XeMFG CUDA');
    await openGamePresets(page);
    await button(presets.locator('.preset-row').filter({hasText:'Reno import'}),'应用').click();
    await button(page,'载入草稿').click();
    await expect(combo('renoEngine')).toHaveText('NVIDIA DLSS-G');
    await preview.click();
    await expect(page.getByRole('heading',{name:'应用前变更预览'})).toBeVisible();
    const {patch,token} = await page.evaluate(()=>window.qa.audit().requests.at(-1));
    assert.equal(token,null);
    assert.equal(patch.route,route);
    assert.equal(patch.graphics.multiplier,0);
    assert.equal(patch.graphics.srPreset,11);
    assert.equal(patch.graphics.rrPreset,5);
    assert.equal(patch.graphics.fgPreset,3);
    assert.equal(patch.graphics.neuralScale,75);
    assert.equal(patch.graphics.targetFps,144);
    assert.equal(patch.graphics.language,'en');
    assert.equal(patch.neuralModelId,preset.settings.neuralModelId);
    await button(page,'确认应用').click();
    await expect(panel.locator('.module-facts')).toContainText('version.dll');
    await expect(panel.locator('.module-facts')).toContainText('最高 5×');
    await expect(panel.locator('.pending-field-bar')).toHaveCount(0);
    await nav('设置').click();
    for (const [label,name] of [['主题','浅色'],['语言','English']]) {
      await page.getByRole('combobox',{name:label,exact:true}).click();
      await selectGameOption(page,page.getByRole('option',{name,exact:true}));
    }
    await nav('Games').click();
    await resize(960,800);
    await expect(panel).toContainText('RenoDX MFG Unlock · Standalone');
    await expect(panel).not.toContainText(/[\u3400-\u9fff]/);
    if (out) await page.locator('[data-slot="toast-title"]').first().waitFor({state:'hidden'});
    await capture('light-en',field('renoPackageId'));
    await capture('light-actions',field('language'));
    await noOverflow();
    await nav('Settings').click();
    await page.getByRole('combobox',{name:'Language',exact:true}).click();
    await selectGameOption(page,page.getByRole('option',{name:/中文|Chinese/}).first());
    await nav('游戏').click();
    const footer = page.locator('.apply-bar');
    await button(footer,'更多操作').click();
    await page.getByRole('menuitem',{name:'一键卸载并恢复',exact:true}).click();
    await button(page,'确认应用').click();
    await expect.poll(()=>page.evaluate(()=>window.qa.audit().restored)).toBe(dir);
    await expect(panel.locator('.module-facts')).toHaveCount(0);
    assert.deepEqual(errors,[]);
    console.log('PASS',await page.title(),page.url(), 'RenoDX standalone controls, portable presets, preview, readback and restore');
  } catch (error) {
    const page = app.windows()[0];
    console.error('Failure',error.message.slice(0,500),errors.slice(-3));
    if (page && !page.isClosed()) console.error('UI state',page.url(),errors.slice(-5),(await page.locator("body").innerText({timeout:1200}).catch(()=>"")).slice(-1100),
      (await page.locator('body').ariaSnapshot({timeout:1200}).catch(()=>"")).slice(0,650));
    throw error;
  } finally { await close(); }
}

(async()=>{
  await run();
  await run({vulkan:true});
  await run({native:true});
})().catch(error=>{console.error(error);process.exitCode=1;});
