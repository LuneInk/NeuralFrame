'use strict';
// Test the same preload calls as the React pages in the relocated WebView.
// All mutable paths are under the disposable QA profile and game directory.
const assert=require('node:assert/strict');
const fs=require('node:fs'),path=require('node:path');
const {writePe}=require('../test/fixtures/pe');
const {ComponentLibrary}=require('../src/core/component-library');

module.exports=async function nativeBackend(run,tmp){
  const dir=path.join(tmp,'批量更新 实验游戏'), profile=path.join(tmp,'离线 配置');
  const exe=writePe(path.join(dir,'Game.exe'),{text:'D3D12CreateDevice'});
  const name='nvngx_dlss.dll', original=writePe(path.join(dir,name),{version:[2,0,0,0],text:'nvngx_dlss.pdb'});
  const originalBytes=fs.readFileSync(original), originalExe=fs.readFileSync(exe);
  fs.mkdirSync(profile);
  fs.writeFileSync(path.join(profile,'library.json'),JSON.stringify({lang:'zh',closeToTray:false}));
  const lib=new ComponentLibrary(profile);
  async function stage(version){
    const file=writePe(path.join(tmp,'输入 '+version[0],name),{version,text:'nvngx_dlss.pdb'});
    const entry=await lib.importPackage({component:'dlss-sr',files:{[name]:file}});
    return {id:entry.id,bytes:fs.readFileSync(file)};
  }
  const first=await stage([3,1,4,0]), second=await stage([4,3,1,0]);
  fs.writeFileSync(path.join(lib.root,'updates.json'),JSON.stringify({
    sourcesVersion:9,checkedAt:new Date().toISOString(),nextCheckAt:Date.now()+600000,indexCheckedAt:Date.now(),
    errors:[],candidates:[],etags:{}
  }));
  const ok=(result,label)=>assert.equal(result?.ok,true,label+' '+JSON.stringify(result).slice(0,650));
  const checkBytes=bytes=>{assert.deepEqual(fs.readFileSync(original),bytes);assert.deepEqual(fs.readFileSync(exe),originalExe);};
  await run(async page=>{
    const call=(name,...args)=>page.evaluate(({name,args})=>window.lab[name](...args),{name,args});
    await assert.rejects(page.evaluate(()=>window.__TAURI__.core.invoke('lab_request',{channel:'host',args:[]})));
    const update=await call('checkUpdate',true);
    const {version,distribution}=require('../package.json');
    const preview=version.includes('-') || distribution.channel==='preview';
    assert.equal(update.status,'manual');
    assert.equal(update.channel,preview?'preview':distribution.channel);
    assert.equal(update.message.includes('预览版'),preview);
    assert.equal((await call('downloadUpdate')).ok,false);
    assert.equal(await call('cancelUpdateDownload'),null);
    assert.equal((await call('rollbackUpdate')).ok,false);
    assert.equal((await call('setBackgroundUpdates',false)).backgroundUpdates,false);
    await assert.rejects(call('setBackgroundUpdates',true));
    assert.equal((await call('applyUpdate')).ok,false);
    assert.equal(await call('addGameByPath',dir),dir);
    assert.deepEqual((await call('library')).map(g=>g.dir),[dir]);
    const checks=await Promise.all([call('libraryCheck'),call('libraryCheck',true)]);
    for(const result of checks)assert.ok(result.ok&&result.cached);
    assert.equal((await call('libraryGithubToken','invalid')).code,'invalid');
    assert.equal((await call('libraryCancel',{discard:true,discardToken:'stale'})).code,'transferChanged');
    assert.equal((await call('libraryDownload','unknown')).ok,false);
    assert.equal((await call('componentCancelPrepare')).code,'transferChanged');
    assert.equal((await call('componentPrepare',Array(25).fill('runtime:x'))).ok,false);
    assert.equal((await call('componentPrepare',['unknown'])).ok,false);
    if(process.env.NEURALFRAME_PORTABLE_QA||fs.existsSync(path.resolve(__dirname,'../dist/runtime-bootstrap'))){
      ok(await call('componentPrepare',['runtime:localization','runtime:localization']),'offline runtime');
      ok(await call('libraryCheckRuntime','localization'),'installed runtime');
    }
    const display=await call('libraryComponents',dir);
    ok(display,'catalog');
    assert.ok(display.packages.some(p=>p.id===first.id && p.present));
    ok(await call('libraryCacheInfo'),'cache');
    ok(await call('libraryRemovalVersions'),'versions');
    const diagnostic=await call('previewDiagnostics',dir,'share');
    ok(diagnostic,'redacted report');
    assert.ok(diagnostic.shareToken && !diagnostic.previewText.includes(profile));
    await call('discardDiagnosticsPreview',diagnostic.shareToken);
    const data=await call('saveDiagnostics',dir,'','share',diagnostic.shareToken);
    assert.equal(data.ok,false);
    console.log('Offline component preparation, catalog, cache, access and redacted diagnostics passed.');
    const apply=token=>page.evaluate(({dir,id,token})=>window.lab.libraryApply(dir,token,{'dlss-sr':id},'patch'),
      {dir,id:first.id,token});
    const plan=await apply();
    assert.ok(plan.preview?.token,JSON.stringify(plan).slice(0,250));
    checkBytes(originalBytes);
    ok(await apply(plan.preview.token),'component change');
    assert.equal((await apply(plan.preview.token)).code,'errPreviewExpired');
    checkBytes(first.bytes);
    ok(await call('librarySavePolicies',dir,{'dlss-sr':{mode:'recommended'}}),'policy');
    ok(await call('componentLock',dir,true),'lock');
    const locked=await call('previewManagedUpdates');
    ok(locked,'batch while locked');
    assert.equal(locked.games.find(g=>g.dir===dir)?.status,'skipped');
    ok(await call('componentLock',dir,false),'unlock');
    const batch=await call('previewManagedUpdates');
    ok(batch,'batch preview');
    const game=batch.games.find(g=>g.dir===dir);
    assert.equal(game?.status,'ready',JSON.stringify(game).slice(0,480));
    assert.ok(!Object.hasOwn(game,'signature') && !Object.hasOwn(game,'request'));
    checkBytes(first.bytes);
    const invalid=await call('applyManagedUpdates',batch.token,[tmp]);
    assert.equal(invalid.ok,false);
    const done=await call('applyManagedUpdates',batch.token,[dir]);
    ok(done,'batch apply');
    assert.equal(done.updatedCount,1);
    assert.equal((await call('applyManagedUpdates',batch.token,[dir])).ok,false);
    checkBytes(second.bytes);
    const snapshot=(await call('libraryComponents',dir)).rollback;
    assert.ok(snapshot?.id);
    const rollback=await call('libraryRollback',dir,snapshot.id);
    assert.ok(rollback.preview?.token,JSON.stringify(rollback).slice(0,350));
    const history=path.join(profile,'history.jsonl');
    const savedHistory=history+'.qa-copy';
    fs.renameSync(history,savedHistory);
    fs.mkdirSync(history);
    try {
      const restored=await call('libraryRollback',dir,snapshot.id,rollback.preview.token);
      ok(restored,'single revision rollback');
      assert.match(restored.recordWarning,/未能写入操作历史/);
      assert.ok(!Object.hasOwn(restored,'historyManifest'));
    } finally {
      fs.rmdirSync(history);
      fs.renameSync(savedHistory,history);
    }
    const retained=await call('history');
    assert.ok(JSON.stringify(retained).includes('component-rollback'),'history row retained for retry');
    checkBytes(first.bytes);
    console.log('Single-use preview, locking, managed upgrade and one-step rollback passed.');
    const reset=await call('previewResetDeployments');
    ok(reset,'reset preview');
    assert.ok(reset.games.some(row=>row.dir===dir),JSON.stringify(reset).slice(0,280));
    checkBytes(first.bytes);
    const result=await call('resetWithCache',reset.token);
    ok(result,'reset with cache');
    checkBytes(originalBytes);
    assert.equal((await call('restoreStatus',dir)).canRestore,false);
    console.log('Reset restored the original file before clearing cache and preferences.');
  },profile);
  checkBytes(originalBytes);
};
