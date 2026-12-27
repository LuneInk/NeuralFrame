import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {createRequire} from 'node:module';
import {buildGraphicsApplyPayload, normalizeGraphicsDrafts, restorePresetDraft, serializePresetSettings}
  from '../ui/src/features/gameDrafts.ts';
import {pluginDescription, pluginPreset} from '../ui/src/features/pluginPreset.ts';

const require = createRequire(import.meta.url);
const settings = require('../src/shared/mfg-plugin-settings');
const config = require('../src/core/mfg-plugin-config');
const cfg = require('../src/core/mfg-config-paths');
const paired = require('../src/core/mfg-host');
const ini = require('../src/core/feeder-config');
const {createPreset,parsePreset,encodePreset} = require('../src/core/preset-contract');
const route = 'mfg-scene-feed';
const host = '[FrameGen]\r\nEnabled = TRUE\r\nFGInput=Plugin\r\nCustomFGInput=mfgunlocker\r\nFGOutput=xefg\r\n' +
  'FGNvngxReplacement=MyProvider\r\n[XeFG]\r\nInterpolationCount=3 ; choice\r\nDynamicMFG=1\r\n' +
  'FramerateTargetDMFG = 143.856000\r\nRoundingDMFG=1\r\n[Framerate]\r\nFramerateLimit=119.880000\r\n' +
  '[Menu]\r\nScale=1.50\r\n[Plugins]\r\nLoadAsiPlugins=True\r\n';
const menu = '[Overlay]\r\nLanguage=zh-CN\r\nHotkey=44\r\n[SceneFeed]\r\nDlss=on\r\nOptiDlssMode=UltraPerformance\r\nJitter=Off\r\n';
const create = (graphics, selected=route) => createPreset({route:selected,name:'Preset',gameName:'Game',settings:{graphics}});
const snapshot = (text,encoding='utf8',bom='') => ({text,encoding,bom,bytes:Buffer.from(bom+text,encoding)});
const installed = {route,useOptiScaler:true,filesPresent:true,providerVersion:'1.8.1',hostEntry:'dxgi.dll',
  mfgPackageId:'mfg-test',supplementFg:true,bilingualHost:true,...config.read(host,menu,'1.8.1')};

function temp(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(),'nf-plugin-settings-'));
  t.after(()=>fs.rmSync(dir,{force:true,recursive:true}));
  return dir;
}

test('plugin readback preserves decimal frame targets, normalizes enums and withholds local data',()=>{
  const {pluginSettings:values,pluginInput} = installed;
  assert.equal(pluginInput,'MFGUnlocker');
  assert.equal(values.enabled,'true');
  assert.equal(values.output,'XeFG');
  assert.equal(values.provider,'custom');
  assert.equal(values.xeCount,'3');
  assert.equal(values.xeTarget,'143.856');
  assert.equal(values.limit,'119.88');
  assert.equal(values.sceneMode,'ultra_performance');
  assert.equal(values.sceneJitter,'0');
  assert.deepEqual(settings.summary(values),{disabled:false,dynamic:true,count:4,target:'143.856'});
  assert.match(pluginDescription(values,s=>s),/143\.856 FPS/);
  assert.doesNotMatch(JSON.stringify(installed),/MyProvider|zh-CN|Hotkey|"Scale"/);
  assert.equal(config.read(host.replace('mfgunlocker','personal.asi'),menu,'1.8.0').pluginInput,'custom');
  assert.throws(()=>config.read(host+'[XeFG]\nInterpolationCount=4',menu,'1.8.0'),/重复/);
  assert.throws(()=>config.read(host,menu+'Jitter=1','1.8.1'),/重复/);
});

test('plugin readback uses the active menu for the verified version and never standalone JSON',t=>{
  const dir=temp(t);
  fs.writeFileSync(path.join(dir,cfg.CONTROL),'{"multiplier":6}');
  fs.writeFileSync(path.join(dir,cfg.UI_CONFIG),menu);
  const legacy=config.inspect(dir,host.replace('DynamicMFG=1','DynamicMFG=0'),{version:'1.7.3'},'winmm.dll');
  assert.equal(legacy.multiplier,4);
  assert.equal(legacy.pluginSettings.sceneMode,undefined);
  const mod = version => ({version,capabilities:{modFolder:true}});
  assert.throws(()=>config.inspect(dir,host,mod('1.8.0'),'winmm.dll'),/位置/);
  fs.mkdirSync(path.join(dir,cfg.MOD_FOLDER));
  fs.renameSync(path.join(dir,cfg.UI_CONFIG),path.join(dir,cfg.MOD_UI_CONFIG));
  for (const version of ['1.8.0','1.8.1']) {
    const result=config.inspect(dir,host,mod(version),'winmm.dll');
    assert.equal(result.hostEntry,'winmm.dll');
    assert.equal(result.dynamic,true);
    assert.equal(result.pluginSettings.sceneMode,'ultra_performance');
    assert.equal(result.multiplier,null);
  }
});

test('capture copies only active engine fields and validated host entries without personal preferences',()=>{
  const draft={pluginSettings:{xeTarget:'165.125'}};
  const graphics=serializePresetSettings({graphicsRoute:route,currentGraphics:installed,graphicsDraft:draft,
    graphicsValues:{...installed,...draft},editorDraft:{}}).graphics;
  const preset=create({...graphics,bilingualHost:true,language:'zh-CN',pluginInput:'personal',
    pluginSettings:{...graphics.pluginSettings,hotkey:'Insert',StreamlinePath:'local',provider:'custom'}});
  const encoded=encodePreset(preset);
  assert.doesNotMatch(encoded,/bilingual|zh-CN|Insert|StreamlinePath|personal|provider|dlssCount|xeOverride|pluginInput/i);
  assert.deepEqual(parsePreset(encoded),preset);
  assert.equal(preset.settings.graphics.pluginSettings.xeTarget,'165.125');
  assert.equal(preset.settings.graphics.pluginSettings.sceneMode,'ultra_performance');
  assert.equal(preset.settings.graphics.supplementFg,true);
  assert.equal(preset.settings.graphics.hostEntry,'dxgi.dll');
  assert.equal(preset.settings.graphics.multiplier,undefined);
  const fallback=pluginPreset({...installed,providerVersion:'1.7.3'},undefined,false);
  assert.equal(fallback.pluginSettings.sceneMode,undefined);
  assert.equal(pluginPreset({...installed,pluginSettings:{output:'DLSSG',provider:'custom'}},undefined,false).pluginSettings.provider,undefined);
});

test('legacy presets and standalone routes remain independent of plugin-only fields',()=>{
  const legacy=create({mfgPackageId:'mfg-test'},'xemfg-optiscaler');
  assert.deepEqual(parsePreset(encodePreset(legacy)).settings.graphics,{mfgPackageId:'mfg-test'});
  assert.deepEqual(create({multiplier:4,pluginSettings:{xeCount:'3'},hostEntry:'dxgi.dll'}).settings.graphics,{multiplier:4});
  assert.throws(()=>create({useOptiScaler:true,multiplier:4}),/插件模式/);
  assert.throws(()=>create({hostEntry:'../dxgi.dll'},'xemfg-optiscaler'),/hostEntry/);
  const attacked={...legacy,settings:{graphics:{pluginSettings:{language:'zh-CN'}}}};
  assert.throws(()=>parsePreset(encodePreset(attacked)),/无效/);
  assert.throws(()=>config.validated({sceneMode:'quality'},'1.7.3',true),/版本/);
  assert.throws(()=>config.validated({provider:'MFGUnlocker'},'1.7.3',false),/版本/);
  assert.throws(()=>config.validated({sceneEnabled:'1'},'1.8.1',false),/场景/);
  assert.throws(()=>config.validated({xeDynamic:'true'},'1.7.2',false),/版本/);
  for (const bad of [true, 144, '20.0000001', '5', '1e2', '1000.001','125\nBad=1','0x80'])
    assert.throws(()=>config.validated({xeTarget:bad},'1.8.0',true),/无效/);
});

test('import changes a draft only, keeping personal choices and omitting settings already present',()=>{
  const settings={graphics:{useOptiScaler:true,hostEntry:'winmm.dll',
    pluginSettings:{xeTarget:'119.88',xeCount:'3',sceneMode:'quality'}}};
  const {editorPatch}=restorePresetDraft({settings,editorDraft:{},graphicsRoute:route,currentGraphics:installed,
    graphicsKey:'game',graphicsDraft:{bilingualHost:false,upgradeHost:true}});
  const draft=editorPatch.graphics.game;
  assert.equal(draft.bilingualHost,false);
  assert.equal(draft.upgradeHost,true);
  assert.equal(draft.hostEntry,undefined);
  assert.deepEqual(draft.pluginSettings,{xeTarget:'119.88',sceneMode:'quality'});
  const payload=buildGraphicsApplyPayload({graphicsRoute:route,currentGraphics:installed,graphicsDraft:draft,
    graphicsValues:{...installed,...draft},exe:{path:'game.exe'}});
  assert.deepEqual(payload.graphics.pluginSettings,draft.pluginSettings);
  assert.equal(payload.graphics.useOptiScaler,true);
  assert.equal(payload.graphics.multiplier,undefined);
  const off=normalizeGraphicsDrafts({graphicsKey:'game',graphicsRoute:route,patch:{useOptiScaler:false},graphicsDraft:draft});
  assert.equal(off.game?.pluginSettings,undefined);
});

test('explicit host patch preserves comments, local provider, unrelated keys and unchanged decimal formatting',()=>{
  const patch={output:'DLSSG',provider:'FFX',dlssCount:'4',xeCount:'2',xeTarget:'143.856'};
  const fields=paired.frameFields({version:'1.8.1',api:'dxgi',sceneFeed:true,vendor:'nvidia',provider:'MyProvider'});
  const changes=config.mergeHostFields(fields,{text:host,patch,version:'1.8.1',api:'dxgi',old:{},vendor:'nvidia'});
  const next=changes.reduce((text,args)=>ini.editIniField(text,...args),host);
  assert.match(next,/FGOutput=DLSSG/);
  assert.match(next,/FGNvngxReplacement=MyProvider/);
  assert.match(next,/InterpolationCount=2 ; choice/);
  assert.match(next,/FramerateTargetDMFG = 143\.856000/);
  assert.match(next,/Scale=1\.50/);
  assert.match(next,/Enabled = TRUE/);
  assert.equal(ini.getIni(next,'DLSSG','InterpolationCount'),'4');
  assert.throws(()=>config.mergeHostFields(fields,{text:host.replace('MyProvider','auto'),patch:{output:'XeFG'},version:'1.8.1',api:'vulkan',vendor:'xemfg'}),/Vulkan/);
});

test('UTF-16LE menu patches honor local language, retire only managed paths and roll back unchanged fields',()=>{
  const defaults=[['Overlay','Language','en'],['SceneFeed','StreamlinePath','managed'],['SceneFeed','DriverFiles','0']];
  const before=snapshot(menu,'utf16le','\uFEFF');
  const first=config.menuPatch(before,{sceneMode:'quality'},defaults);
  const text=first.bytes.toString('utf16le').slice(1);
  assert.match(text,/Language=zh-CN/);
  assert.match(text,/OptiDlssMode=quality/);
  assert.match(text,/Hotkey=44/);
  assert.deepEqual(config.revertMenu(snapshot(text,'utf16le','\uFEFF'),first),before.bytes);
  const changed=text.replace('Hotkey=44','Hotkey=45').replace('OptiDlssMode=quality','OptiDlssMode=balanced');
  const clear=[['SceneFeed','StreamlinePath',null]];
  const removed=config.menuPatch(snapshot(changed),{},clear,first);
  assert.doesNotMatch(removed.bytes.toString(),/StreamlinePath/);
  const personal=changed.replace('managed','player');
  assert.equal(config.menuPatch(snapshot(personal),{},clear,first).changed,false);
  const restored=config.revertMenu(snapshot(personal),first).toString();
  assert.match(restored,/Hotkey=45/);
  assert.match(restored,/OptiDlssMode=balanced/);
  assert.match(restored,/StreamlinePath=player/);
  assert.doesNotMatch(restored,/DriverFiles/);
});

const journal = require('../src/core/file-journal');
const apply = require('../src/core/apply');
function fixture(t,version='1.8.1') {
  const gameDir=temp(t);
  const local=rel=>journal.safePath(gameDir,rel);
  const exePath=local('game.exe');
  fs.writeFileSync(exePath,'fixture');
  const selected={version,capabilities:{modFolder:version!=='1.7.3'}};
  const active=local(cfg.uiConfigRelName(selected.capabilities.modFolder));
  async function install(patch,defaults=[]) {
    return journal.transaction(gameDir,async()=>{
      const manifest=apply.beginManifest(gameDir,exePath,'dxgi');
      manifest.route=version === '1.7.3' ? 'xemfg-optiscaler' : route;
      const old=manifest.graphicsRoute;
      const migration=cfg.planPluginMigration({gameDir,exePath,local,manifest,old,selected});
      const planned=config.planMenu({local,selected,migration,patch,defaults,old});
      manifest.graphicsRoute={files:{},useOptiScaler:version !== '1.7.3',providerVersion:version,...migration.record,...planned?.record};
      await migration.commit();
      await planned?.commit(manifest,gameDir);
      await apply.saveActiveManifest(gameDir,manifest);
    });
  }
  return {gameDir,local,active,install,restore:()=>apply.restore(gameDir)};
}

test('managed plugin menu moves back on restore, preserving game edits and undoing only preset values',async t=>{
  const f=fixture(t);
  const root=f.local(cfg.UI_CONFIG);
  fs.writeFileSync(root,menu);
  await f.install({sceneMode:'quality'},(text,source)=>{
    assert.equal(source,root);
    assert.equal(text,menu);
    return [['Overlay','Language','en'],['SceneFeed','StreamlinePath','managed']];
  });
  assert.equal(fs.existsSync(root),false);
  const saved=fs.readFileSync(f.active,'utf8');
  assert.match(saved,/OptiDlssMode=quality/);
  fs.writeFileSync(f.active,saved.replace('Hotkey=44','Hotkey=89'));
  await f.install({sceneMode:'balanced'});
  await f.restore();
  assert.equal(fs.readFileSync(root,'utf8'),menu.replace('Hotkey=44','Hotkey=89'));
  assert.equal(fs.existsSync(f.active),false);
});

test('first-install defaults without an existing menu clean up on restore for each supported layout',async t=>{
  for (const version of ['1.7.3','1.8.0','1.8.1']) {
    const f=fixture(t,version);
    await f.install({},()=>[['Overlay','Language','en']]);
    assert.match(fs.readFileSync(f.active,'utf8'),/Language=en/);
    await f.restore();
    assert.equal(fs.existsSync(f.active),false);
  }
});

test('fresh menu edits survive an uninstall, without a stale managed runtime path',async t=>{
  const f=fixture(t);
  await f.install({},[['SceneFeed','StreamlinePath','managed'],['Overlay','Language','en']]);
  fs.appendFileSync(f.active,'\nCustomHotkey=99\n');
  await f.restore();
  const text=fs.readFileSync(f.active,'utf8');
  assert.match(text,/CustomHotkey=99/);
  assert.doesNotMatch(text,/managed/);
});

test('plugin readback follows the active input, honors scene disable and keeps foreign plugin names out of changes',()=>{
  const input=host.replace('CustomFGInput=mfgunlocker','CustomFGInput=OtherPlugin');
  const fields=paired.frameFields({version:'1.8.1',api:'dxgi',sceneFeed:true,vendor:'nvidia',provider:'MyProvider'});
  assert.throws(()=>config.mergeHostFields(fields,{text:input,patch:{xeCount:'2'},version:'1.8.1'}),/其他帧生成输入插件/);
  assert.equal(config.read(input,menu,'1.8.1').pluginSettings.sceneMode,undefined);
  const scene=config.read(host,menu+'Enabled=off\n','1.8.1').pluginSettings;
  assert.equal(settings.summary(scene).disabled,true);
  assert.equal(settings.summary(config.read(host.replace('FGInput=Plugin','FGInput=Upscaler'),menu+'Enabled=0\n','1.8.1').pluginSettings).disabled,false);
  const parsed=config.read(host.replace('FGOutput=xefg','FGOutput=DLSSG')+
    '[DLSSG]\nOverrideForceDMFG=true\nForceDMFG=1\nFramerateTargetDMFG=119.875000\n',menu,'1.8.1');
  assert.equal(settings.summary(parsed.pluginSettings).target,'119.875');
  assert.equal(settings.capture(parsed.pluginSettings,parsed.pluginInput,'1.8.1').xeTarget,undefined);
});

test('menu read conflicts abort before any overwrite, including unchanged local runtime selections',async t=>{
  const dir=temp(t);
  const local=rel=>journal.safePath(dir,rel);
  const active=local(cfg.UI_CONFIG);
  fs.writeFileSync(active,menu);
  const selected={version:'1.7.3',capabilities:{}};
  const migration={record:{},uiPlan:{action:'none'}};
  const planned=config.planMenu({local,selected,migration,patch:{},defaults:()=>[]});
  fs.writeFileSync(active,menu+'Player=1\n');
  await assert.rejects(planned.commit({},dir));
  assert.match(fs.readFileSync(active,'utf8'),/Player=1/);
  const blank=snapshot('[Overlay]\nLanguage=\n');
  const patched=config.menuPatch(blank,{},[['Overlay','Language','en']]);
  assert.match(patched.bytes.toString(),/Language=en/);
  assert.deepEqual(config.revertMenu(snapshot(patched.bytes.toString()),patched),blank.bytes);
});
