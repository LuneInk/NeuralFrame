'use strict';
// Local WebView2 integration test with isolated settings and synthetic files.
const assert=require('node:assert/strict');
const fs=require('node:fs');
const os=require('node:os');
const path=require('node:path');
const net=require('node:net');
const {spawn,execFileSync}=require('node:child_process');
const {createHash}=require('node:crypto');
const {setTimeout:delay}=require('node:timers/promises');
const {chromium}=require('@playwright/test');
const {writePe}=require('../test/fixtures/pe');
const root=path.resolve(__dirname,'..');
fs.mkdirSync(path.join(root,'qa-output'),{recursive:true});
const exe=path.resolve(process.argv[2]||path.join(root,'src-tauri/target/debug/neuralframe.exe'));
const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'nf-desktop-'));
const game=path.join(tmp,'测试游戏 甲');
const profile=path.join(tmp,'profile');
const stateFile=path.join(profile,'library.json');
fs.mkdirSync(profile);
const posterKey=createHash('sha1').update(path.resolve(game).toLowerCase()).digest('hex').slice(0,16);
const cover=path.join(profile,'posters',posterKey+'.png');
fs.mkdirSync(path.dirname(cover));
fs.copyFileSync(path.join(root,'assets/neuralframe/mark-ui.png'),cover);
fs.writeFileSync(stateFile,JSON.stringify({closeToTray:false,lang:'zh',rememberWindow:true,posters:{[posterKey]:cover}}));
writePe(path.join(game,'Sample.exe'),{text:'D3D12CreateDevice'});
writePe(path.join(game,'nvngx_dlss.dll'),{text:'nvngx_dlss.pdb',version:[3,1,4,0]});
const originals=fs.readdirSync(game).map(f=>[f,fs.readFileSync(path.join(game,f))]);

async function port(){
  const server=net.createServer();
  return new Promise((resolve,reject)=>{
    server.once('error',reject);
    server.listen(0,'127.0.0.1',()=>{const {port}=server.address();server.close(()=>resolve(port));});
  });
}
async function run(check,userData=profile){
  const debugPort=await port();
  const launchEnv={...process.env,NEURALFRAME_USER_DATA:userData,NEURALFRAME_MANUAL_ONLY:'1'};
  const portableRoot=path.join(tmp,'portable');
  if(process.env.NEURALFRAME_QA_PORTABLE_REFERENCE) {
    fs.mkdirSync(portableRoot,{recursive:true});
    launchEnv.TEMP=launchEnv.TMP=portableRoot;
  }
  const child=spawn(exe,[],{cwd:path.dirname(exe),windowsHide:true,stdio:['ignore','pipe','pipe'],
    env:{...launchEnv,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-address=127.0.0.1 --remote-debugging-port='+debugPort}});
  const exit=new Promise(resolve=>child.on('exit',resolve));
  const errors=[];
  let browser,page;
  child.stderr.on('data',chunk=>process.stderr.write(chunk));
  child.stdout.resume();
  try{
    for(let i=0;i<100&&!browser;i++){
      if(child.exitCode!==null)throw Error('Application exited early '+child.exitCode);
      try {browser=await chromium.connectOverCDP('http://127.0.0.1:'+debugPort,{timeout:1200});}
      catch {await delay(150);}
    }
    assert.ok(browser,'WebView2 debugger not reachable');
    for(let i=0;i<120&&!page;i++){
      page=browser.contexts().flatMap(c=>c.pages()).find(p=>process.argv.includes('--dev-ui')
        ? p.url().startsWith('http://127.0.0.1:5173/')
        : /^https?:\/\/tauri\.localhost(?:\/|$)/.test(p.url()));
      if(!page)await delay(120);
    }
    assert.ok(page,'No application window: '+browser.contexts().flatMap(c=>c.pages()).map(p=>p.url()));
    page.setDefaultTimeout(12000);
    page.on('pageerror',e=>errors.push(e.message));
    page.on('console',m=>{if(m.type()==='error') console.error('WebView:',m.text().slice(0,280));});
    await page.waitForFunction(()=>window.lab && document.querySelector('.app-shell'));
    if (process.env.NEURALFRAME_QA_FIXED) {
      // An installed Evergreen with the same version must not mask a broken ZIP.
      const expected=path.join(process.env.NEURALFRAME_QA_FIXED,'msedgewebview2.exe');
      const ps=path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe');
      const found=execFileSync(ps,['-NoLogo','-NoProfile','-NonInteractive','-Command',
        'if (Get-Process -Name msedgewebview2 -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $env:NF_TEST_BROWSER_PATH }) { "fixed" }'],
        {windowsHide:true,encoding:'utf8',env:{...process.env,NF_TEST_BROWSER_PATH:expected}});
      assert.equal(found.trim(),'fixed','The live browser must come from this relocated standalone folder');
    }
    if (process.env.NEURALFRAME_QA_PORTABLE_REFERENCE)
      require('./qa-native-windows.cjs').verifyRunningPortable(portableRoot,process.env.NEURALFRAME_QA_PORTABLE_REFERENCE);
    await check(page,launchEnv);
    assert.deepEqual(errors,[]);
    await page.evaluate(async()=>{await window.lab.setCloseToTray(false);void window.lab.window('close');}).catch(()=>{});
    const code=await Promise.race([exit,delay(7000,'timeout',{ref:false})]);
    assert.equal(code,0,'Orderly shutdown');
  }catch(e){
    if(page && !page.isClosed()) {
      console.error(await page.evaluate(()=>({url:location.href,host:window.__NEURALFRAME_DESKTOP__,api:typeof window.lab,tauri:typeof window.__TAURI__,ui:document.body.innerText.slice(0,440)})).catch(()=>null));
      console.error('Errors',errors);
      await page.screenshot({path:path.join(root,'qa-output','native-failure.png'),timeout:3000}).catch(()=>{});
    }
    throw e;
  }finally{
    if(child.exitCode===null) child.kill();
    await browser?.close().catch(()=>{});
    await Promise.race([exit,delay(2500,null,{ref:false})]);
  }
}

async function checkBatch(page,dir){
  const snapshot=await page.evaluate(async folder=>{
    const lab=window.lab;
    const rejected=await lab.gamesBatchScan([folder+'-missing']);
    const tooLarge=await lab.gamesBatchScan(Array(501).fill(folder));
    const events=[];
    const {promise,resolve,reject}=Promise.withResolvers();
    const leave=lab.onBatchScanProgress(event=>{
      events.push(event);
      if(event.task) resolve(event.task);
    });
    const timer=setTimeout(()=>reject(Error('Batch completion event not received')),20000);
    try {
      const started=await lab.gamesBatchScan([folder,folder.toUpperCase()+'/']);
      if(!started.ok)throw Error(JSON.stringify(started));
      const task=await promise;
      return {rejected,tooLarge,started,events,task,state:await lab.gamesBatchScanState(),
        late:await lab.gamesBatchScanStop(task.id)};
    } finally { leave();clearTimeout(timer); }
  },dir);
  const {task,events}=snapshot;
  assert.equal(snapshot.rejected.ok,false);
  assert.equal(snapshot.tooLarge.ok,false);
  assert.equal(snapshot.late.ok,false);
  assert.equal(task.id,snapshot.started.task.id);
  assert.equal(task.status,'done');
  assert.equal(task.total,1);
  assert.deepEqual(task.rowDirs,[dir]);
  assert.deepEqual(task,snapshot.state.task);
  assert.deepEqual(events.map(e=>e.status),['running','running','done']);
  assert.ok(events.every(event=>event.taskId===task.id));
  assert.deepEqual(events[1].row,task.report.rows[0]);
  assert.equal(events[1].dir,dir);
  assert.equal(task.report.rows[0].exe,'Sample.exe');
  assert.equal(task.report.rows[0].bitness,64);
  assert.equal(JSON.stringify(task.report).includes(JSON.stringify(dir).slice(1,-1)),false,
    'The exported scan must not include absolute source paths');
  return task;
}

async function toggleGraphics(page,on){
  await page.locator('.sidebar .nav-item').last().click();
  await page.getByRole('tab',{name:'界面外观',exact:true}).click();
  const toggle=page.getByRole('switch',{name:'界面兼容模式'});
  await toggle.waitFor();
  assert.equal(await toggle.getAttribute('aria-checked'),String(!on));
  await toggle.click();
  await page.waitForFunction(async expected=>(await window.lab.settings()).safeGraphics===expected,on,{polling:120});
  assert.equal(await toggle.getAttribute('aria-checked'),String(on));
  // Once activated, software rendering remains effective for this process.
  await page.locator('html[data-safe-graphics="true"]').waitFor({state:'attached'});
}

async function checkHardware(page) {
  const {full,compact,environment,reused,overlays,invalid}=await page.evaluate(async()=>{
    const [full,environment,overlays,invalid]=await Promise.all([
      window.lab.enhancedHardware(true,true),
      window.lab.getEnvironment({forceRefresh:true}),
      window.lab.checkBackgroundOverlays(),
      window.lab.openGraphicsSettings('not-a-settings-entry')
    ]);
    return {full,environment,overlays,invalid,
      compact:await window.lab.enhancedHardware(false,false),
      reused:await window.lab.getEnvironment()};
  });
  assert.equal(full.ok,true);
  assert.equal(compact.ok,true);
  assert.equal(compact.hardware.display,null);
  assert.deepEqual(compact.hardware,{...full.hardware,display:null});
  assert.match(full.hardware.display?.resolution||'',/^[1-9]\d*x[1-9]\d*$/);
  const rate=full.hardware.display.refreshRateHz;
  if (rate!=null) assert.ok(Number.isFinite(rate)&&rate>1);
  assert.equal(full.hardware.activeProfile, full.hardwareProfile);
  assert.deepEqual(full.hardware.activeProfileInfo,full.hardwareProfiles[full.hardwareProfile]);
  assert.deepEqual(reused,environment);
  assert.match(environment.webview2.version,/^\d+\.\d+\.\d+\.\d+/);
  assert.equal(environment.webview2.fixed,!!process.env.NEURALFRAME_QA_FIXED);
  if (environment.webview2.fixed)
    assert.equal(environment.webview2.version,require('../build/webview2.json').fixed.version);
  assert.equal(environment.hags.effective,'unknown');
  assert.doesNotMatch(JSON.stringify(environment),/pnpdeviceid|PCI\\\\VEN_/i);
  assert.ok(['ok','unreadable'].includes(overlays.status));
  assert.deepEqual(overlays.loaded,[]);
  assert.equal(invalid.ok,false);
  console.log('Hardware snapshot, selected display, environment cache and overlay evidence passed.');
}

async function checkDesktopReads(){
  const isolated=path.join(tmp,'大型配置');
  const hidden=Array.from({length:250},(_,n)=>path.join(isolated,'隐藏目录 '+n));
  fs.mkdirSync(isolated);
  fs.writeFileSync(path.join(isolated,'library.json'),JSON.stringify({
    hidden,lang:'en-US',theme:'light',closeToTray:false
  }));
  await run(async page=>{
    await page.waitForFunction(()=>performance.getEntriesByName('first-contentful-paint').length &&
      !document.documentElement.hasAttribute('data-nf-first-paint'));
    const results=await page.evaluate(async()=>{
      const lab=window.lab;
      const original=channel=>window.__TAURI__.core.invoke('lab_request',{channel,args:[],omitted:[]});
      const [boot,settings,referenceBoot,referenceSettings,art,bridge]=await Promise.all([
        lab.boot(),lab.settings(),original('boot'),original('settings'),lab.artStatus(),lab.overlayBridge()
      ]);
      await lab.setTheme('dark');
      return {boot,settings,referenceBoot,referenceSettings,art,bridge,updated:await lab.boot()};
    });
    assert.deepEqual(results.boot,results.referenceBoot);
    assert.deepEqual(results.settings,results.referenceSettings);
    assert.deepEqual(results.settings.hidden,hidden);
    assert.equal(results.boot.theme,'light');
    assert.equal(results.updated.theme,'dark');
    assert.equal(results.art.available,true);
    assert.equal(results.bridge.ok,true);
    assert.equal(results.settings.posterCount,0);
    const posters=path.join(isolated,'posters');
    fs.mkdirSync(posters,{recursive:true});
    fs.copyFileSync(cover,path.join(posters,'new.png'));
    assert.equal(await page.evaluate(async()=>(await window.lab.settings()).posterCount),1);
    console.log('Concurrent WebView2 reads, large settings, live preferences and poster counts passed.');
  },isolated);
}

// At compact widths the home page opens on Recent. Reveal Favorites before
// checking the lazy cover or interacting with a card, just as a user would.
async function favoriteCard(page){
  const panel=page.locator('#home-favorites');
  if(await panel.getAttribute('hidden')!==null){
    await page.locator('.home-segments').getByRole('radio',{name:/^收藏/}).click();
  }
  const card=panel.locator('.home-game-card .card-main').first();
  await card.waitFor({state:'visible'});
  return card;
}

function checkTransaction(){
  return require('./qa-native-transaction.cjs')(run,tmp,favoriteCard);
}

async function exercise(){
  await checkDesktopReads();
  await run(async page=>{
    const boot=await page.evaluate(()=>window.lab.boot());
    assert.equal(boot.version,require('../package.json').version);
    assert.equal(await page.evaluate(()=>window.__NEURALFRAME_DESKTOP__),'tauri');
    console.log('boot',boot.version,boot.lang);
    if (process.argv.includes('--dev-ui')) {
      await page.waitForFunction(()=>getComputedStyle(document.documentElement).getPropertyValue('--nf-dev-qa').trim()==='before');
      await page.evaluate(()=>{window.hmrProbe=window.lab;});
      process.send('refresh-css');
      await page.waitForFunction(()=>getComputedStyle(document.documentElement).getPropertyValue('--nf-dev-qa').trim()==='after');
      assert.equal(await page.evaluate(()=>window.hmrProbe===window.lab),true,'HMR must keep the same application document');
      console.log('Vite hot refresh preserved the Rust desktop session.');
    }
    await checkHardware(page);
    const scan=await page.evaluate(async dir=>{
      const api=window.lab;
      const added=await api.addGameByPath(dir);
      const games=await api.library();
      const result=await api.scan(dir);
      return {added,games:games.map(x=>x.dir),result};
    },game);
    assert.equal(scan.added,game);
    assert.ok(scan.games.includes(game));
    console.log('scan',JSON.stringify(scan.result).slice(0,420));
    assert.equal(scan.result.ok,true);
    assert.equal(scan.result.bitness,64);
    assert.equal(scan.result.exe,'Sample.exe');
    assert.equal(scan.result.api,'DirectX 12');
    assert.equal(scan.result.dlss,'3.1.4.0');
    assert.equal(scan.result.managed,false);
    const draft=await page.evaluate(async dir=>{
      const details=await window.lab.details(dir);
      const id=details.targetPreflightId;
      const status=await window.lab.enhancedStatus(dir,undefined,'selection');
      const runtime=await window.lab.componentRuntime(dir);
      return {
        enhanced:{ok:status.ok,id:status.diagnostics?.preflightId,exe:status.exePath,message:status.message},
        runtime:runtime.ok,
        hasId:typeof id==='string' && id.length>0 && !id.includes(dir),
        invalid:await window.lab.gamePreflight(id,{index:-1,route:'encore',mfgMode:'x2'}),
        unknown:await window.lab.gamePreflight(dir),
        checks:await window.lab.gamePreflight(id,{index:0,route:details.exes[0].routes[0],mfgMode:'x2'})
      };
    },game);
    assert.equal(draft.hasId,true);
    assert.equal(draft.enhanced.ok,true,JSON.stringify(draft.enhanced));
    assert.ok(draft.enhanced.id && !draft.enhanced.id.includes(game));
    assert.equal(draft.enhanced.exe,path.join(game,'Sample.exe'));
    assert.equal(draft.runtime,true);
    assert.deepEqual(draft.invalid,[]);
    assert.deepEqual(draft.unknown,[]);
    assert.ok(draft.checks.every(c=>c.level==='block'));
    const batch=await checkBatch(page,game);
    await page.evaluate(async dir=>{
      await window.lab.toggleFavorite(dir,true);
      await window.lab.setTheme('dark');
      await window.lab.setRememberWindow(true);
    },game);
    await page.reload();
    await page.locator('.app-shell').waitFor();
    const reattached=await page.evaluate(()=>window.lab.gamesBatchScanState());
    assert.deepEqual(reattached.task,batch);
    console.log('Batch scan deduplicated paths, delivered events and survived a renderer reload.');
    const items=page.locator('.sidebar .nav-item');
    const nav=await items.allTextContents();
    assert.deepEqual(nav.map(label=>label.trim()),['首页','游戏','组件','附加组件','叠加层','历史','设置']);
    console.log('navigation',nav);
    const card=await favoriteCard(page);
    await page.waitForFunction(()=>[...document.querySelectorAll('.home-game-card img')].some(image=>
      image.src.startsWith('http://nf-art.localhost/') && image.complete && image.naturalWidth>0));
    const search=page.locator('.home-tools input').first();
    await search.fill('测试游戏');
    await page.locator('.home-results .home-row').first().waitFor();
    assert.equal(await page.locator('.home-results .home-row').count(),1);
    await search.fill('no match 12345');
    await page.locator('.home-results .home-row').waitFor({state:'detached'});
    await search.fill('');
    await card.click();
    await page.waitForFunction(()=>document.querySelectorAll('.sidebar .nav-item')[1].classList.contains('active'));
    await page.waitForFunction(()=>document.querySelector('main .page-slot:not([hidden])')?.innerText.includes('测试游戏'));
    console.log('Cover protocol, search and game selection passed.');
    const gameSearch=page.locator('.page-slot:not([hidden]) input[aria-label="搜索游戏"]');
    await gameSearch.fill('no match 12345');
    await page.locator('.game-row').first().waitFor({state:'detached'});
    await items.first().click();
    await page.locator('.app-content[data-page=home]').waitFor();
    const folderError=page.locator('.toast-error .toast-text').filter({hasText:'请选择游戏文件夹'});
    await page.evaluate(file=>window.dispatchEvent(new CustomEvent('neuralframe-drop',{detail:file})),path.join(game,'Sample.exe'));
    await folderError.waitFor({state:'visible',timeout:3000});
    await page.evaluate(dir=>window.dispatchEvent(new CustomEvent('neuralframe-drop',{detail:dir})),game);
    await page.locator('.app-content[data-page=games] .game-row[aria-pressed="true"]').waitFor();
    await folderError.waitFor({state:'detached',timeout:1000});
    assert.equal(await gameSearch.inputValue(),'');
    console.log('Correcting a non-folder drop clears its warning and stale filters and reveals the selected row.');
    for(let i=0;i<nav.length;i++){
      await items.nth(i).click();
      await page.waitForFunction(i=>document.querySelectorAll('.sidebar .nav-item')[i].classList.contains('active'),i);
      await page.waitForFunction(()=>document.querySelector('main .page-slot:not([hidden])')?.innerText.trim().length>3);
    }
    await items.first().click();
    await favoriteCard(page);
    await page.screenshot({path:path.join(root,'qa-output','native-home.png'),animations:'disabled'});
    const denied=await page.evaluate(async()=>{
      try {await window.__TAURI__.core.invoke('lab_request',{channel:'quit',args:[]});return false;}
      catch {return true;}
    });
    assert.equal(denied,true);
    assert.equal(await page.evaluate(async()=>{
      try {await window.__TAURI__.core.invoke('panel_event',{name:'ready',value:null});return false;}
      catch {return true;}
    }),true);
    await require('./qa-native-panel.cjs')(page,profile);
    await toggleGraphics(page,true);
  });
  assert.equal(JSON.parse(fs.readFileSync(stateFile,'utf8')).theme,'dark');
  assert.ok(fs.existsSync(path.join(profile,'window-native.json')));
  assert.equal(fs.existsSync(path.join(profile,'overlay-bridge.endpoint')),false);
  await run(async (page,launchEnv)=>{
    const state=await page.evaluate(async()=>({boot:await window.lab.boot(),games:await window.lab.library()}));
    assert.equal(state.boot.theme,'dark');
    assert.equal(state.boot.safeGraphics,true);
    assert.equal(state.games.find(x=>x.dir===game)?.favorite,true);
    console.log('Persisted theme, game, favorite and geometry. No game started.');
    for (const expected of [!state.boot.maximized,state.boot.maximized]) {
      await page.evaluate(()=>window.lab.window('maximize'));
      await page.waitForFunction(async expected=>(await window.lab.boot()).maximized===expected,expected,{polling:120});
    }
    await page.evaluate(async()=>{
      window.visibilityEvents=[];
      window.lab.onWindowVisibility(value=>window.visibilityEvents.push(value));
      await window.lab.setCloseToTray(true);
      await window.lab.window('close');
    });
    // The hidden renderer's animation frames are suspended by WebView2.
    await page.waitForFunction(()=>window.visibilityEvents.at(-1)===false,undefined,{polling:100});
    const second=spawn(exe,[],{cwd:path.dirname(exe),windowsHide:true,stdio:'ignore',env:launchEnv});
    try {
      const code=await Promise.race([
        new Promise((resolve,reject)=>{second.once('exit',resolve);second.once('error',reject);}),
        delay(9000,'timeout',{ref:false})
      ]);
      assert.equal(code,0,'Second launch must activate the running instance and exit');
    } finally {if(second.exitCode===null)second.kill();}
    await page.waitForFunction(()=>window.visibilityEvents.at(-1)===true,undefined,{polling:100});
    console.log('Maximize, restore, close to tray and single-instance activation passed.');
    await toggleGraphics(page,false);
  });
  await run(async page=>{
    const boot=await page.evaluate(()=>window.lab.boot());
    assert.equal(boot.safeGraphics,false);
    assert.ok(fs.existsSync(path.join(profile,'window-native.json')));
    const settings=await page.evaluate(async()=>{
      const reset=await window.lab.reset();
      if(reset!==true) throw new Error("Reset failed "+JSON.stringify(reset));
      return window.lab.settings();
    });
    assert.equal(settings.closeToTray,true);
    assert.equal(settings.rememberWindow,false);
    assert.equal(fs.existsSync(path.join(profile,'window-native.json')),false);
    console.log('Graphics mode across restarts and live preference reset passed.');
  });
  assert.equal(fs.existsSync(path.join(profile,'window-native.json')),false);
  assert.deepEqual(fs.readdirSync(game),originals.map(([name])=>name));
  for (const [name,data] of originals) assert.deepEqual(fs.readFileSync(path.join(game,name)),data);
  await checkTransaction();
  await require('./qa-native-backend.cjs')(run,tmp);
  await require('./qa-native-compat.cjs')(run,tmp);
  await require('./qa-native-install.cjs')(run,tmp);
}
const check=process.argv.includes('--directx-only') ? require('./qa-native-directx.cjs')(run,tmp)
  : process.argv.includes('--install-only') ? require('./qa-native-install.cjs')(run,tmp)
  : process.argv.includes('--compat-only') ? require('./qa-native-compat.cjs')(run,tmp)
  : process.argv.includes('--backend-only') ? require('./qa-native-backend.cjs')(run,tmp) : process.argv.includes('--transaction-only') ? checkTransaction() : exercise();
check.then(()=>{
  console.log('Native WebView2 smoke passed.');
}).finally(()=>{
  if(process.env.NEURALFRAME_KEEP_QA_FILES==='1') return;
  if(path.dirname(tmp)===path.resolve(os.tmpdir()) && path.basename(tmp).startsWith('nf-desktop-')){
    fs.rmSync(tmp,{recursive:true,force:true,maxRetries:12,retryDelay:200});
  }
}).catch(err=>{
  console.error(err.stack||err.message);
  if (process.env.NEURALFRAME_KEEP_QA_FILES==='1') console.error(tmp);
  process.exitCode=1;
});
