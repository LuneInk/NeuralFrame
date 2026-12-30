'use strict';
// Send identical calls through the Electron preload and the live Rust WebView.
// Both see the same inert game, but write to separate, disposable profiles.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {execFileSync} = require('node:child_process');
const {writePe} = require('../test/fixtures/pe');

module.exports = async function compareDesktop(run,tmp){
  const game = path.join(tmp,'游戏与设置','示例 Game');
  const exe = writePe(path.join(game,'Game.exe'),{text:'D3D12CreateDevice',size:131072});
  const original = fs.readFileSync(exe);
  const addon = writePe(path.join(tmp,'附加组件','Example.addon64'),{version:[3,2,1,0]});
  const alternate = writePe(path.join(tmp,'同名组件','Example.addon64'),{version:[3,2,1,1]});
  const addonBytes = [addon,alternate].map(file=>fs.readFileSync(file));
  const other = path.join(tmp,'已移动的目录');
  const variant = game.replaceAll('\\','/')+'/';
  const folder = path.dirname(game);
  const profiles = ['reference settings','原生 设置'].map(name=>path.join(tmp,name));
  const seed = {lang:'zh', closeToTray:false, folders:[folder], manual:[],
    excludedRoots:[], hidden:[], presetMoves:[{from:other,to:game,notes:[]}],
    customData:{internal:false,items:[1,'保留']}, scans:{sample:{v:1}}, posters:{}};
  for(const profile of profiles){
    fs.mkdirSync(profile);
    fs.writeFileSync(path.join(profile,'library.json'),JSON.stringify(seed));
  }
  const calls = [
    ['boot'],['settings'],['setLang','en-US'],['setSkin','two'],['setRail','on'],
    ['setTheme','dark'],['setGroupGamesByStore',false],['setSafeGraphics',true],['boot'],
    ['setSafeGraphics',false],['setAutoScanDrives',false],['setRememberWindow',false],
    ['setTrayLabels',{show:'Show',quit:'Quit'}],['setCloseToTray',false],
    ['setLang','invalid locale'],['setLang','zh-CN'],['setSkin','bad'],['setRail','bad'],
    ['setTheme','light'],['setGroupGamesByStore',true],['boot'],['settings'],
    ['removeFolder',folder],['settings'],['restoreScanRoot',folder+'/'],['settings'],
    ['excludeRoot',folder],['restoreScanRoot',folder],['addGameByPath',other],
    ['addGameByPath',game],['hide',game],['settings'],['unhide',variant],['settings'],
    ['hide',variant],['addGameByPath',game],['settings'],
    ['toggleFavorite',game,true],['toggleFavorite',variant],['toggleFavorite',game],
    ['toggleFavorite','relative'],['acknowledgePresetMoves',[variant]],['acknowledgeDriver',''],
    ['acknowledgeDriver','QA-1'],['acknowledgeDriver','QA-1'],
    ['touch',other],['touch',game],['touch',variant],['recents'],
    ['setApiOverride',game,exe,'invalid'],['setApiOverride',game,exe,'d3d12'],
    ['setReshadeProxy',game,exe,'d3d11'],['setReshadeProxy',game,exe,'dxgi'],
    ['setApiOverride',game,exe,'auto'],['setReshadeProxy',game,other,'dxgi'],
    ['optiscalerBuilds',game],['setOptiscalerBuild',game,'invalid'],
    ['librarySelection',game,true],['librarySelection','relative'],['librarySelect',game,{}],
    ['setOptiscalerBuild',game,require('../src/core/optiscaler').RELEASE.version],
    ['optiscalerBuilds',game],['librarySelection',game],['librarySavePolicies',game,{optiscaler:{mode:'recommended'}}],
    ['componentLock',game,true],['componentLock',game,false],['componentLock',game,'invalid'],
    ['componentInventory',game],['componentRuntime',game],['bundledDlssVersion'],['scanCards',[game]],
    ['libraryComponents',null,'catalog'],['libraryComponents',null,'engines'],
    ['libraryComponents',game],['libraryComponents'],['libraryCacheInfo'],
    ['libraryComponents',game,'engines'],['libraryComponents',null,'unrecognized'],
    ['libraryRemovalVersions'],['libraryRemoveVersions',[]],['libraryRemoveVersions',['stale-id']],['libraryCleanCache',{}],['artStatus'],
    ['componentPrepare',['runtime:missing']],['componentPrepare',['unknown']],['componentPrepare',[]],
    ['libraryCheckRuntime','missing'],['librarySelect',game,{'dlss-nr':'missing-id'}],
    ['librarySavePolicies',game,{'unknown-type':{mode:'recommended'}}],
    ['enhancedModels','default'],['enhancedStatus',other],['componentInventory',other],
    ['componentRuntime',other],['scan',game],['gamesBatchScanState'],
    ['gamesBatchScan',[other]],['gamesBatchScan',[null]],['gamesBatchScan',Array(501).fill(other)],
    ['gamesBatchScanStop','old-task'],['gamesBatchScanState'],
    ['componentCancelPrepare'],['libraryCancel',{discard:true,transferId:'old'}],
    ['applyManagedUpdates','unknown',[game]],['discardDiagnosticsPreview','stale'],
    ['previewDiagnostics',game,'unknown'],['saveDiagnostics',game,'','share','stale'],
    ['overlayPreferences'],['saveOverlayPreferences',{enabled:false,theme:'green'}],
    ['saveOverlayPreferences',{theme:'custom'}],['saveOverlayPreferences',{unknown:1}],
    ['saveOverlayPreferences',{hotkey:{key:118,mods:0}}],
    ['saveOverlayPreferences',{theme:'custom',custom:{name:'  中文  ',accent:'#Ab39FF'},hotkey:{key:120,mods:3}}],
    ['overlayPreferences'],['overlays'],['overlayRemove','builtin'],['overlayRemove','missing'],
    ['overlayInstall','missing'],['saveMonitorAddon',16],
    ['addons'],['addonToggle',addon,true],
    ['addonSave',{path:addon,name:'  示例  ',description:'一\r\n 二 \n\n',tag:' 测试 '}],
    ['addonSave',{path:alternate}],['addonToggle',addon,true],['addons'],
    ['addonToggle',alternate,true],['addons'],['addonToggle',alternate,false],
    ['addonRemove',addon],['addonRemove',alternate],['addons'],
    ['addonRemove','not-installed.addon64'],['openProject','unknown'],
    ['open','relative'],['open',exe],['openComponentFolder',other,'file.txt','game'],
    ['openGraphicsSettings','unknown'],['copyText','  '],
    ['launchGame','relative'],['launchGameExe','relative','missing.exe'],
    ['history'],['clearHistory'],['history'],['restoreStatus',game],
    ['resetLibrary'],['settings'],['recents']
  ];
  const installed = process.env.NEURALFRAME_QA_PORTABLE_REFERENCE || path.dirname(path.resolve(
    process.argv[2]||path.join(__dirname,'../src-tauri/target/debug/neuralframe.exe')));
  const runtime = fs.existsSync(path.join(installed,'runtime')) ? path.join(installed,'runtime')
    : path.resolve(__dirname,'../dist/native-dev');
  const expected = JSON.parse(execFileSync(process.execPath,
    [path.join(__dirname,'../test/native/fixtures/profile-ipc.cjs')],{
      cwd:tmp, env:{...process.env,NEURALFRAME_USE_RUST:'0',NEURALFRAME_USER_DATA:profiles[0],
        NEURALFRAME_MANUAL_ONLY:'1',DLSS5_LIGHTWEIGHT:'1'},
      input:JSON.stringify({profile:profiles[0],calls,runtime}),encoding:'utf8',
      maxBuffer:4*1024*1024,timeout:60000,windowsHide:true
    }));
  const normalize = (row,profile)=>JSON.parse(JSON.stringify(row,(name,value)=>{
    if(typeof value==='string' && value.startsWith(profile))return '<profile>'+value.slice(profile.length);
    if(name==='at' && typeof value==='string'){
      assert.equal(new Date(value).toISOString(),value);
      return '<ISO date>';
    }
    if(['at','checkedAt','scannedAt'].includes(name) && typeof value==='number'){
      assert.ok(Number.isSafeInteger(value) && value>0);
      return '<time>';
    }
    return value;
  }));
  await run(async page=>{
    const results=await page.evaluate(async plan=>{
      await window.lab.library();
      const records=[];
      for(const [name,...args] of plan) {
        try { records.push({value:await window.lab[name](...args)}); }
        catch(error){ records.push({error:error.message}); }
      }
      return records;
    },calls);
    const mismatches=[];
    for(const [i,[name]] of calls.entries()){
      const actual=normalize(results[i],profiles[1]);
      const reference=normalize(expected[i],profiles[0]);
      try{
        if(name==='setOptiscalerBuild' && calls[i][2]==='invalid')assert.ok(reference.error);
        else assert.ok(!reference.error,reference.error);
        assert.deepEqual(actual,reference);
      }catch(err){ mismatches.push(name+' #'+(i+1)+' '+err.message.slice(0,1100)); }
    }
    assert.ok(!mismatches.length,mismatches.join('\n'));
    console.log(calls.length,'preload calls matched the Electron reference in WebView2.');
  },profiles[1]);
  const [old,current] = profiles.map(profile=>JSON.parse(fs.readFileSync(path.join(profile,'library.json'),'utf8')));
  for(const key of ['customData','manual','hidden','folders','excludedRoots','excludedFolders','recents',
    'lang','theme','skin','rail','safeGraphics','autoScanDrives','groupGamesByStore','favorites',
    'apiOverrides','reshadeProxy','driverAcknowledged','presetMoves','scans','posters','addonFiles','addons']){
    assert.deepEqual(current[key],old[key],key+' persisted identically');
  }
  assert.deepEqual(fs.readFileSync(exe),original);
  assert.deepEqual([addon,alternate].map(file=>fs.readFileSync(file)),addonBytes);
  const [oldPrefs,newPrefs]=profiles.map(dir=>JSON.parse(fs.readFileSync(path.join(dir,'overlay-preferences.json'),'utf8')));
  assert.deepEqual(newPrefs,oldPrefs,'F8 preferences persisted identically');
};
