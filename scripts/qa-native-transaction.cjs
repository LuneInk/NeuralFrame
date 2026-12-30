'use strict';

// Drive the packaged UI with a synthetic executable and two inert DLL fixtures.
// The component is seeded before startup so the check needs no OS file dialog.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {expect} = require('@playwright/test');
const {writePe} = require('../test/fixtures/pe');
const {ComponentLibrary} = require('../src/core/component-library');

async function review(page,button,game) {
  const dialog=page.getByRole('dialog',{name:'应用前变更预览'});
  const confirm=dialog.getByRole('button',{name:'确认应用'});
  const cancel=dialog.getByRole('button',{name:'取消',exact:true});
  await button.click();
  await expect(dialog).toContainText(game,{timeout:20000});
  await expect(dialog).toContainText('nvngx_dlss.dll');
  await expect(confirm).toBeEnabled();
  return {dialog,confirm,cancel};
}

module.exports = async function checkTransaction(run, tmp, favoriteCard) {
  const profile = path.join(tmp,'组件测试 配置');
  const game = path.join(tmp,'组件测试 游戏');
  fs.mkdirSync(profile);
  fs.writeFileSync(path.join(profile,'library.json'), JSON.stringify({closeToTray:false,lang:'zh'}));
  const exe = writePe(path.join(game,'Sample.exe'),{text:'D3D12CreateDevice'});
  const target = writePe(path.join(game,'nvngx_dlss.dll'),{text:'nvngx_dlss.pdb',version:[2,3,0,0]});
  const incoming = writePe(path.join(tmp,'输入','nvngx_dlss.dll'),{text:'nvngx_dlss.pdb',version:[3,1,4,0]});
  const original=fs.readFileSync(target), next=fs.readFileSync(incoming), executable=fs.readFileSync(exe);
  assert.notDeepEqual(original,next);
  const library = new ComponentLibrary(profile);
  await library.importPackage({component:'dlss-sr',files:{'nvngx_dlss.dll':incoming}});
  await run(async page=>{
    page.setDefaultTimeout(20000);
    assert.equal(await page.evaluate(dir=>window.lab.addGameByPath(dir),game),game);
    assert.deepEqual(await page.evaluate(async()=> (await window.lab.library()).map(item=>item.dir)),[game]);
    await page.evaluate(dir=>window.lab.toggleFavorite(dir,true),game);
    // Exercise the minimum supported window even on a large desktop.
    await page.setViewportSize({width:960,height:640});
    await page.reload();
    const card=await favoriteCard(page);
    await card.click();
    await page.getByRole('tab',{name:'组件与版本'}).click();
    await page.locator('details.game-version-overrides > summary').click();
    const version=page.getByRole('combobox',{name:'DLSS 超分辨率'});
    await page.getByRole('button',{name:'DLSS 超分辨率版本列表',exact:true}).click();
    await version.fill('3.1.4');
    await page.getByRole('listbox').getByRole('option',{name:/3\.1\.4/}).click();
    console.log('Selected local DLSS 3.1.4 in game version controls.');
    const preview=page.locator('.apply-bar').getByRole('button',{name:'预览版本变更'});
    const {dialog,cancel}=await review(page,preview,game);
    await cancel.click();
    await dialog.waitFor({state:'hidden'});
    assert.deepEqual(fs.readFileSync(target),original);
    assert.ok(!fs.existsSync(path.join(game,'_DLSS5_Backup')));
    console.log('Cancelled component review without changes to the game.');
    const stale=await review(page,preview,game);
    const external=Buffer.from(original);
    external[external.length-1]^=1;
    fs.writeFileSync(target,external);
    await stale.confirm.click();
    await expect(page.locator('.toast-stack')).toContainText(/已变化|重新.*预览|预览已失效/,{timeout:20000});
    assert.deepEqual(fs.readFileSync(target),external);
    fs.writeFileSync(target,original);
    console.log('A change after preview rejected the stale confirmation and preserved the external edit.');
    const valid=await review(page,preview,game);
    await valid.confirm.click();
    const restore=page.locator('.restore-row').getByRole('button',{name:'恢复原始文件'});
    await expect(restore).toBeEnabled({timeout:20000});
    assert.deepEqual(fs.readFileSync(target),next);
    console.log('Applied the reviewed component and checked staged bytes.');
  },profile);
  // Restart before recovery so it has to use the persisted backup.
  await run(async page=>{
    page.setDefaultTimeout(20000);
    assert.deepEqual(await page.evaluate(async()=> (await window.lab.library()).map(item=>item.dir)),[game]);
    const card=await favoriteCard(page);
    await card.click();
    await page.getByRole('tab',{name:'组件与版本'}).click();
    const restore=page.locator('.restore-row').getByRole('button',{name:'恢复原始文件'});
    const {confirm}=await review(page,restore,game);
    assert.deepEqual(fs.readFileSync(target),next);
    await confirm.click();
    await expect.poll(()=>fs.readFileSync(target).equals(original),{timeout:20000}).toBe(true);
    await expect.poll(()=>page.evaluate(async dir=>(await window.lab.restoreStatus(dir)).canRestore,game),
      {timeout:20000}).toBe(false);
  },profile);
  assert.deepEqual(fs.readFileSync(target),original);
  assert.deepEqual(fs.readFileSync(incoming),next);
  assert.deepEqual(fs.readFileSync(exe),executable);
  console.log('WebView2 component selection, preview, cancel, apply and restore after restart passed.');
};
