'use strict';
// Exercise the shipped Rust library against independent Electron behavior.
// Only the temporary drives and launcher records in this test are scanned.
process.env.NEURALFRAME_USE_RUST = '0';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const library = require('../../src/library');
const aliases = require('../../src/core/game-search-aliases');
const { writePe } = require('../fixtures/pe');
const native = require('../../src-tauri/neuralframe.node');

function temp(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nf-library-'));
  t.after(() => {
    library.setRegistryRunner();
    fs.rmSync(root, {recursive:true,force:true});
  });
  return root;
}

function write(file, bytes = 'fixture') {
  fs.mkdirSync(path.dirname(file), {recursive:true});
  fs.writeFileSync(file, bytes);
}

function discover(sources, options = {}) {
  return JSON.parse(native.discoverGames(JSON.stringify(options), JSON.stringify(sources)));
}

function reference(rows) {
  return JSON.parse(JSON.stringify(library.dedupe(rows)));
}

test('Steam library folders, localized covers, stubs, orphans and rejected identities match', t => {
  const root = temp(t), steamRoot = path.join(root,'启动器'), other = path.join(root,'其他 游戏');
  const apps = path.join(steamRoot,'steamapps');
  library.setRegistryRunner(([, , , name]) => '    ' + name + '    REG_SZ    ' +
    (name === 'SteamPath' ? steamRoot : 'schinese') + '\r\n');
  write(path.join(apps,'libraryfolders.vdf'), '"path" ' + JSON.stringify(other));
  function game(lib,id,name,folder,flags = 4,claimed = id) {
    write(path.join(lib,'steamapps','appmanifest_' + id + '.acf'),
      '"AppState" { "appid" "' + claimed + '" "installdir" "' + folder + '" "name" "' + name +
      '" "StateFlags" "' + flags + '" }');
    fs.mkdirSync(path.join(lib,'steamapps','common',folder), {recursive:true});
  }
  game(steamRoot,'1','Placeholder','One',64);
  game(steamRoot,'2','Chosen Game','One');
  game(steamRoot,'292030','The Witcher 3','Witcher 3');
  game(steamRoot,'00031','Bad Identity','Invalid ID');
  game(steamRoot,'99','Wrong File','Mismatched',4,'123');
  game(steamRoot,'1234','Soundtrack','OST');
  game(other,'2138330','Phantom Liberty','Cyberpunk 2077');
  write(path.join(other,'steamapps','common','Cyberpunk 2077','bin','x64','Cyberpunk2077.exe'));
  write(path.join(other,'steamapps','common','Loose','Demo.exe'));
  write(path.join(other,'steamapps','common','Backup','Hidden.exe'));
  write(path.join(other,'steamapps','common','Report','crs-video.exe'));
  const cache = path.join(steamRoot,'appcache','librarycache');
  write(path.join(cache,'292030','e'.repeat(40),'library_capsule_schinese.jpg'));
  write(path.join(cache,'292030','a'.repeat(40),'library_capsule_english.jpg'));
  write(path.join(cache,'292030','b'.repeat(40),'library_header_english.jpg'));
  write(path.join(cache,'292030_library_hero.jpg'));
  write(path.join(cache,'2','header.jpg'));
  write(path.join(cache,'2138330','header.jpg'));
  const data = discover({steamRoot,steamLanguage:'schinese'});
  assert.deepEqual(data.games,reference(library.steam()));
  assert.deepEqual(data.games.map(g=>g.name),['Chosen Game','The Witcher 3','Cyberpunk 2077','Loose']);
});

test('Epic distinguishes a base game from DLC, stale manifests and incomplete installs', t => {
  const root = temp(t), epicManifests = path.join(root,'Epic manifests');
  function item(id, name, extra = {}) {
    const dir = path.join(root,id);
    fs.mkdirSync(dir);
    write(path.join(epicManifests,id+'.item'),JSON.stringify({
      AppName:id, DisplayName:name, InstallLocation:dir, ProductSlug:'slug-'+id, ...extra,
    }));
  }
  item('A','Silver Palace');
  item('B','Silver Palace DLC');
  item('C','Asset',{MainGameAppName:'A'});
  item('D','Pending',{bIsIncompleteInstall:true});
  item('E','DirectX');
  item('F','Removed',{InstallLocation:path.join(root,'Gone')});
  write(path.join(epicManifests,'broken.item'),'{');
  const data = discover({epicManifests});
  assert.deepEqual(data.games,reference(library.epic(epicManifests)));
  assert.equal(data.games.length,4);
  assert.deepEqual(data.games.filter(g=>g.manifestTitle).map(g=>g.id),['A']);
});

test('Windows store registrations merge with an Xbox writable install and resolve forward slashes', t => {
  const root = temp(t), drive = path.join(root,'硬盘');
  const game = path.join(drive,'XboxGames','Install');
  const config = '<Game><Identity Name="Example.Store"/><ShellVisuals DefaultDisplayName="Store Game"/>' +
    '<!-- <StoreId>000000000000</StoreId> --><Related><StoreId>C3KN7PZXPP2M</StoreId></Related>' +
    '<StoreId>9NGCpxqg3nlz</StoreId></Game>';
  write(path.join(game,'Content','MicrosoftGame.config'),config);
  write(path.join(drive,'.GamingRoot'),Buffer.concat([Buffer.from('RGBX\x01\0\0\0','latin1'), Buffer.from('XboxGames\0','utf16le')]));
  const pack = path.join(root,'Example.Store_1.0.0.0_x64__abcd');
  fs.symlinkSync(path.join(game,'Content'),pack,'junction');
  const packagePath = '\\\\?\\' + pack + '\\';
  library.setRegistryRunner(() => '\r\n    Root    REG_SZ    ' + packagePath + '\r\n');
  const xbox = library.xbox({drives:[drive]});
  const gog = path.join(root,'GOG'), ubi = path.join(root,'Far Cry');
  fs.mkdirSync(gog);
  fs.mkdirSync(ubi);
  const sources = {
    drives:[drive],xboxPackages:[packagePath],
    gog:[{location:gog,title:'Example',name:'1'},{location:path.join(root,'Gone'),name:'3'}],
    ubisoft:[{location:ubi.replace(/\\/g,'/'),name:'2'}],
  };
  const data = discover(sources);
  assert.deepEqual(data.games,[
    {launcher:'GOG',id:'1',name:'Example',dir:gog,poster:null},
    {launcher:'Ubisoft',id:'2',name:'Far Cry',dir:ubi,poster:null},
    ...xbox,
  ]);
  assert.equal(data.games[2].productId,'9ngcpxqg3nlz');
});

test('standalone clients, launcher records, exclusions, drive roots and manual discovery match', t => {
  const drive = temp(t);
  const games = path.join(drive,'Games'), chosen = path.join(drive,'One');
  const rail = path.join(drive,'Program Files','Starward','Game','client');
  write(path.join(rail,'StarRail.exe'));
  write(path.join(rail,'UnityPlayer.dll'));
  const kuro = path.join(games,'鸣潮');
  write(path.join(kuro,'Wuthering Waves Game','Client','Binaries','Win64','Client-Win64-Shipping.exe'));
  const other = path.join(drive,'Other');
  const silver = path.join(other,'SilverPalace');
  writePe(path.join(silver,'Binaries','Win64','SilverPalaceClient-Win64-Shipping.exe'));
  const azur = path.join(other,'渠道服');
  writePe(path.join(azur,'AzurPromilia.exe'));
  fs.mkdirSync(path.join(azur,'AzurPromilia_Data'));
  const wrong = path.join(other,'unverified');
  writePe(path.join(wrong,'AzurPromilia.exe'),{bitness:32});
  fs.mkdirSync(path.join(wrong,'AzurPromilia_Data'));
  const netease = path.join(drive,'Once Human Global');
  const client = writePe(path.join(netease,'client.exe'));
  const launcher = writePe(path.join(netease,'Launcher.exe'));
  const owner = {title:'Once Human Global',publisher:'NetEase Games',url:'https://www.oncehuman.game/'};
  const standalone = [
    {name:'SilverPalaceLauncherGlobal',icon:'"'+path.join(silver,'launcher.exe')+'",0'},
    {name:'Azur Promilia',location:azur},
    {name:'Azur Promilia',location:wrong},
    {...owner,icon:launcher}, {...owner,icon:client},
  ];
  const excluded = path.join(games,'Skip');
  write(path.join(excluded,'hidden.exe'));
  write(path.join(games,'Skip Extra','visible.exe'));
  write(path.join(games,'_DLSS5_Backup','Game.exe'));
  write(path.join(chosen,'Binaries','Win64','Game.exe'));
  const sources = {drives:[drive],standalone};
  const known = library.standalone({platform:'win32',drives:[drive],registrations:standalone});
  assert.deepEqual(discover(sources).games,reference(known));
  assert.equal(known.length,5);
  const options = {folders:[chosen],excludedRoots:[excluded.toUpperCase(),other],scanDrives:true};
  const all = discover(sources,options);
  assert.deepEqual(all.roots,[games]);
  const manual = library.folder(chosen,'My folders',true,true);
  assert.deepEqual(all.games,reference(library.filterExcluded([
    ...known,...library.folder(games,'My folders',true),...manual
  ],options.excludedRoots)));
  assert.deepEqual(discover(sources,{...options,manualOnly:true}),{games:manual,roots:[]});
});

test('native aliases match all store keys and exact titles in the shipped catalog', () => {
  const stores = {steam:'Steam',gog:'GOG',xbox:'Xbox',epic:'Epic Games'};
  for (const {keys,names} of require('../../src/core/game-search-names.json').entries) {
    for (const key of keys) {
      const [store, id] = key.split(':');
      if (!stores[store]) continue;
      const game = {launcher:stores[store],id,productId:id,epicSlug:id};
      assert.deepEqual(native.searchAliases(game.launcher,id,'',id,false),aliases.searchAliases(game),key);
    }
    for (const title of names) {
      assert.deepEqual(native.verifiedTitle(title),aliases.verifiedTitle(title),title);
    }
  }
});

// Both readers inspect the same inert fixtures. Exercise the actual adapter so
// optional fields and object identity remain compatible with the installer.
async function compareScans(t, requests) {
  const {scanGame} = require('../../src/core/scan');
  const reference = await Promise.all(requests.map(([root, preferred]) => scanGame(root,preferred)));
  t.mock.method(require('../../src/core/native-engine'),'physical',file =>
    typeof file === 'string' && !require('../../src/core/preview-fs').active() ? native : null);
  for (const [index,[root,preferred]] of requests.entries()) {
    const scan = await scanGame(root,preferred);
    assert.deepEqual(scan,reference[index],path.basename(root));
    const direct = JSON.parse(native.scanGame(root,preferred));
    assert.deepEqual(direct,JSON.parse(JSON.stringify(reference[index])),path.basename(root)+' direct');
    if (scan.chosen) assert.ok(scan.exeCandidates.includes(scan.chosen));
    if (scan.primaryDlss) assert.ok(scan.dlssFiles.includes(scan.primaryDlss));
  }
  return reference;
}

function withImport(exe, library) {
  const bytes = fs.readFileSync(exe);
  // writePe's inert 64-bit resource section also has room for one import.
  const table = 0x80 + 24 + 112;
  bytes.writeUInt32LE(0x1300,table+8);
  bytes.writeUInt32LE(40,table+12);
  bytes.writeUInt32LE(0x1340,0x500+12);
  bytes.write(library+'\0',0x540,'ascii');
  fs.writeFileSync(exe,bytes);
}

test('physical scans match the reference for renderer evidence, wrappers, Xbox, emulators and PBZ',async t=>{
  const base = temp(t);
  const game = name => path.join(base,name);
  const pe = (name,rel,text='',extra={})=>writePe(path.join(game(name),rel),{text,...extra});
  const requests = [];
  for (const [name,marker] of Object.entries({
    legacy:'DirectDrawCreate', eight:'Direct3DCreate8', nine:'Direct3DCreate9', ten:'D3D10CreateDevice',
    eleven:'D3D11CreateDevice', twelve:'D3D12CreateDevice', dxgi:'CreateDXGIFactory',
    vk:'vkCreateInstance', ogl:'wglCreateContext',
  })) {
    pe(name,'Game.exe',marker);
    requests.push([game(name)]);
  }
  pe('wrapper','Game.exe','D3D12CreateDevice');
  pe('wrapper','D3D12.dll','vkd3d vkGetInstanceProcAddr');
  const asi = pe('wrapper','Plugin.aSi','Searching for add-ons',{version:'6.8.0.0'});
  const bytes = fs.readFileSync(asi);
  bytes.write('ReShade',0x320,'utf16le');
  fs.writeFileSync(asi,bytes);
  pe('emulator','Dolphin.exe');
  pe('emulator','Game.exe','D3D12CreateDevice');
  pe('emulator','Play.exe','Direct3DCreate9');
  pe('ambiguous','First.exe');
  pe('ambiguous','game64.exe','',{size:120000});
  pe('ambiguous','game64_engine.dll','D3D11CreateDevice');
  pe('ambiguous','Other.exe','',{bitness:32});
  pe('ambiguous','renderer.dll','Direct3DCreate8',{bitness:32});
  pe('source2','Dota2.exe');
  pe('source2','rendersystemdx11.dll','D3D11CreateDevice');
  pe('source','hl2.exe');
  pe('source','bin/shaderapidx9.dll','Direct3DCreate9');
  const unity = pe('unity','游戏.exe','',{version:'1.2.3.4'});
  withImport(unity,'UnityPlayer.dll');
  pe('unity','UnityPlayer.dll','D3D11CreateDevice D3D12CreateDevice');
  const direct = pe('imports','game.exe','Direct3DCreate9',{version:'1.0.0.0'});
  withImport(direct,'D3D12.DLL');
  pe('pbz','Steam/PBZ.exe','D3D11CreateDevice');
  pe('pbz','Platform/Steam/PBZ.exe');
  fs.mkdirSync(path.join(game('pbz'),'Engine'));
  write(path.join(game('Xbox'),'Content','MicrosoftGame.config'),
    '<Game><Executable Name="Client/Game.exe" Architecture="x86" Id="Game"/><Executable Name="Arm.exe" Architecture="arm64"/></Game>');
  write(path.join(game('Xbox'),'Content','Client','Game.exe'));
  pe('Xbox','Content/Arm.exe','D3D12CreateDevice',{bitness:32});
  write(path.join(game('installer'),'setup.exe'));
  write(path.join(game('installer'),'data.part12'));
  write(path.join(game('WindowsApps'),'stub.txt'));
  for(const name of ['wrapper','emulator','ambiguous','source2','source','unity','imports','pbz','Xbox','installer','WindowsApps','empty'])
    requests.push([game(name)]);
  const scans = await compareScans(t, requests);
  assert.equal(scans.find(scan=>scan.gameName==='imports').chosen.via,'imports');
  assert.equal(scans.find(scan=>scan.gameName==='unity').chosen.apiLabel,'DirectX 11/12');
});

test('scoped runtimes, companion backends, hidden copies and restored targets match the same manifests',async t=>{
  const root = temp(t);
  const {writeProvider} = require('../fixtures/pe');
  const target = rel => path.join(root,rel);
  const pe = (rel,text='',extra={})=>writePe(target(rel),{text,...extra});
  const first = pe('First/Binaries/Win64/Game.exe','D3D12CreateDevice');
  const copy = pe('Duplicate/Binaries/Win64/Game.exe','D3D12CreateDevice');
  const second = pe('Second/Binaries/Win64/Game.exe','D3D11CreateDevice');
  pe('Second/Binaries/Win64/Game_editor.exe','D3D11CreateDevice');
  pe('Second/Binaries/Win64/Game_orig.exe','D3D11CreateDevice');
  pe('First/Engine/Binaries/Win64/HelperGame.exe','D3D10CreateDevice');
  pe('First/Engine/Plugins/DLSS/nvngx_dlss.dll','',{version:'310.2.1.4'});
  pe('Second/Plugins/DLSS/nvngx_dlss.dll','',{version:'2.1.0.0'});
  pe('First/Binaries/Win64/sl.common.dll','',{version:'2.1.0.0'});
  pe('First/Binaries/Win64/sl.dlss_g.dll','',{version:'2.1.0.0'});
  pe('First/Binaries/Win64/nvngx_dlssg.dll');
  pe('First/Binaries/Win64/nvngx_dlssd.dll');
  pe('First/Binaries/Win64/libxess_fg.dll');
  pe('Second/Binaries/Win64/nvngx_dlss.dll','',{bitness:32});
  const folder = 'First/Binaries/Win64/';
  writeProvider(target(folder+'ffx_fsr3upscaler_x64.dll'),['Create','Dispatch','Destroy'].map(name=>'ffxFsr3UpscalerContext'+name));
  writeProvider(target(folder+'ffx_backend_dx12_x64.dll'),['ffxGetInterfaceDX12','ffxReplaceSwapchainForFrameinterpolationDX12','ffxSetFrameGenerationConfigToSwapchainDX12']);
  writeProvider(target(folder+'ffx_frameinterpolation_x64.dll'),['ffxFrameInterpolationContextCreate','ffxFrameInterpolationDispatch','ffxFrameInterpolationContextDestroy']);
  writeProvider(target(folder+'libxess.dll'),['xessD3D12Execute','xessGetVersion','xessVKExecute']);
  writeProvider(target(folder+'amd_fidelityfx_upscaler_dx12.dll'),['ffxCreateContext','ffxDestroyContext','ffxConfigure','ffxDispatch']);
  write(target(folder+'First.addon64'));
  write(target('Second/Plugins/Second.addon'));
  write(target('First/Binaries/Win64/OptiScaler.ini'),'[Plugins]\nLoadAsiPlugins = true\n');
  write(target('_DLSS5_Backup/manifest.json'),JSON.stringify({
    version:1,game:{exe:path.relative(root,first),bitness:64,api:'dxgi'},
    added:[folder+'sl.dlss_g.dll',folder+'libxess.dll'],replaced:[{rel:folder+'libxess.dll'}],
    vulkanLayer:{manifest:first},
  }));
  const scans = await compareScans(t, [[root],[root,second],[root,copy]]);
  assert.equal(scans[0].chosen.path,first);
  assert.equal(scans[0].primaryDlss.version,'310.2.1.4');
  assert.equal(scans[1].primaryDlss.version,'2.1.0.0');
  assert.equal(scans[2].chosen.path,copy);
});

test('native browsing cache uses the current file identity and drops stale markers',async t=>{
  const root = temp(t);
  const file = writePe(path.join(root,'Game.exe'), {text:'D3D12CreateDevice'});
  const scan = async cache=>JSON.parse(await native.scanInventory(root,undefined,JSON.stringify(cache)));
  const first = await scan([]);
  assert.equal(first.exeCandidates[0].apiLabel,'DirectX 12');
  assert.ok(first.cacheEntries.length);
  const second = await scan(first.cacheEntries);
  assert.deepEqual(second.exeCandidates,first.exeCandidates);
  assert.deepEqual(second.cacheEntries,[]);
  fs.renameSync(file,file+'.old');
  writePe(file, {text:'Direct3DCreate9'});
  const changed = await scan(first.cacheEntries);
  assert.equal(changed.exeCandidates[0].apiLabel,'DirectX 9');
  assert.ok(changed.cacheEntries.length);
});

test('available installation routes and automatic recommendation agree across renderer and target features',()=>{
  const rules = require('../../src/shared/install-routes');
  const targets = [];
  for (const {api,label:apiLabel} of [...require('../../src/shared/rendering-api').choices,{api:null,label:null},{api:'dxgi',label:'DirectX 11/12'}])
    for (const bitness of [32,64]) for(const flags of [
      {},{emulator:{name:'Test'}},{launcherProtected:true},{antiCheatWarning:true},
      {hasNativeDlss:true,hasNativeDlssFg:true,hasNativeFg:true,hasAnrAddonHost:true,steamMiles:true},
      {hasNativeUpscaler:true,hasXeMfgDx12Upscaler:true,hasXeMfgDlssSrVk:true},
      {hasNativeDlss:true,hasXeMfgDlssSrDx12:true,hasXeMfgDlssSrVk:true,xeMfgOptiHost:'dx12-vulkan'},
      {hasOptiFgDx12Upscaler:true,optiFgHost:true},{hasXeMfgDlssFgDx12:true,hasNativeFg:true,antiCheatWarning:true},
    ]) targets.push({api,apiLabel,bitness,hasNativeFg:false,hasNativeDlssFg:false,hasNativeDlss:false,hasGameStreamlineFg:false,...flags});
  const policy=JSON.parse(native.targetPolicy(JSON.stringify(targets)));
  targets.forEach((t,i)=>assert.deepEqual(policy[i],{
    routes:rules.routesFor(t), components:rules.componentRoutesFor(t),
    recommendation:rules.routeRecommendation({},t),monitor:rules.supportsPerformanceMonitor(t),
  },JSON.stringify(t)));
});

test('runtime source checks exclude the multipass consumer and agree on release verification',t=>{
  const root=temp(t);
  const ref = require('../../src/core/scan');
  const compare = dir=>{
    assert.deepEqual(JSON.parse(native.scanSource(dir)),ref.scanSource(dir));
    assert.equal(native.findSourceAddon(dir) ?? null,ref.findSourceAddon(dir));
  };
  compare(path.join(root,'Missing'));
  compare(root);
  write(path.join(root,'renodx-dlss.addon64'));
  write(path.join(root,'feeder/host64/renodx-dlss5.addon64'));
  writePe(path.join(root,'streamline/NVNGX_DLSS.dll'),{version:'310.8.2.1'});
  writePe(path.join(root,'streamline/NVNGX_DLSSNR.dll'));
  writePe(path.join(root,'streamline/sl.common.dll'));
  compare(root);
  assert.equal(native.bundledDlssVersion(root),'310.8.2.1');
  write(path.join(root,'a.addon64'));
  write(path.join(root,'renodx-dlss5.addon64'));
  compare(root);
  if (process.env.NEURALFRAME_TEST_PAYLOAD_DIR) compare(process.env.NEURALFRAME_TEST_PAYLOAD_DIR);
});

test('replacement and engine selection agree on pinned identity, stable builds, files, GPU, and matched updates',()=>{
  const policy=require('../../src/shared/game-version-policy');
  const digest=c=>c.repeat(64), file='nvngx_dlss.dll';
  const compatibility={ready:true,gameSelectable:true,assessment:'supported'};
  const row={name:file,rel:file,selectionTarget:true,present:true,bitness:64,version:'1.9.0',sha256:digest('1')};
  const support={compatible:true,verified:true,capabilities:{sceneFeed:true,sceneFeedStreamline:true}};
  const modelRequirements={architectures:['86'],source:'binary'};
  function check(input,engine=false){
    const old=engine?policy.resolveEngineVersion(input):policy.resolveReplaceableVersion(input);
    assert.deepEqual(JSON.parse(native.resolveGameVersion(JSON.stringify(input),engine)),JSON.parse(JSON.stringify(old)));
  }
  for(const component of ['dlss-sr','dlss-nr','mfg-universal','encore']){
    const engine=['encore','mfg-universal'].includes(component);
    const pkg=(id,version,rest={})=>({
      id:digest(id),version,component,present:true,compatibility,modelRequirements,
      engine:{...support,version,sha256:digest(id)},files:[{rel:file,bitness:64,sha256:digest(id)}],...rest
    });
    const candidate=(id,version,rest={})=>({
      id:digest(id),sha256:digest(id),name:file,size:8192,version,component,downloadable:true,
      modelRequirements,compatibility,engine:{...support,version},...rest
    });
    const runtime={id:'runtime-64',component,version:'1.10.0',compatibility,engine:{...support,recommended:true},
      modelRequirements,files:[{path:'plugin/'+file,bitness:64,sha256:digest('8')}],packageIds:[digest('9')],size:500};
    const packages=[pkg('1','1.9.0',{trustedAdapter:true}),pkg('2','1.7.0'),pkg('3','1.13.0-rc2'),
      pkg('4','1.12.0'),pkg('5','1.8.0',{compatibility:{...compatibility,nativeOnly:true},engine:{...support,capabilities:{xeMfgStreamline:true}}})];
    const candidates=[candidate('6','1.11.0'),candidate('7','1.12.0',{cachedPackageId:digest('4'),stale:true}),
      candidate('8','1.10.0',{pairedPackId:'runtime-64'}),candidate('a','1.15.0',{prerelease:true}),
      candidate('b','1.14.0',{modelRequirements:{...modelRequirements,architectures:['89']},engine:{...support,verified:false}}),
      candidate('c','1.17.0',{compatibility:{...compatibility,assessment:'verify'}})];
    const library={definitions:{[component]:{files:[file],name:'component'}},packages,runtimePacks:[runtime],updates:{
      candidates,withdrawn:[{component,packageId:digest('2')}]
    }};
    const rows=[row,{...row,bitness:32,version:'5'},{...row,externalOwner:true,version:'8'},
      {...row,nativeRuntimeTarget:true,version:'1.11',sha256:digest('6')},{...row,present:false}];
    for (const choice of [undefined,{mode:'recommended'},{mode:'latest'},...[
      {packageId:digest('2')},{packageId:digest('5')},{packageId:digest('4')},
      {candidateId:digest('6')},{candidateId:digest('7')},{candidateId:digest('8')},{packId:'runtime-64'}
    ].map(pin=>({mode:'pinned',...pin}))]){
      const input={component,library,policy:choice,rows,gpuSm:'86'};
      for(const variant of engine ? [{},{current:{version:'1.7.0'}},{sceneFeed:true,requireStreamline:true},{xeMfg:true},
        {current:{version:'1.9.0',sha256:digest('1'),recommended:true}}] : [{},{rows:[]},{gpuSm:null},{nvidiaPresent:false},{rows:[{...row,version:null}]}])
        check({...input,...variant},engine);
      check({...input,library:{...library,packages:[...packages,pkg('9','1.10.0')] }},engine);
    }
  }
});

test('read-only compatibility scan preserves hardware filters, recommendations, and partial report exports',t=>{
  const dir=temp(t),pathExe=path.join(dir,'Game.exe');
  const ref=require('../../src/core/compatibility-report');
  const entries=[];
  const hardwareCases=[
    null,{name:'AMD Radeon RX 6800 XT',nvidiaPresent:false},{name:'AMD Radeon(TM) RX 7900XTX',nvidiaPresent:false},
    {name:'Intel(R) Arc(TM) B580',nvidiaPresent:false},{name:'Intel UHD Graphics',nvidiaPresent:false},
    {name:'NVIDIA GeForce RTX 4080',nvidiaPresent:true},{name:'NVIDIA RTX 6000 Ada',nvidiaPresent:true},
    {name:'NVIDIA RTX 3080Ti',nvidiaPresent:null},{name:'NVIDIA GeForce GTX 1080',nvidiaPresent:true},
    {name:'Radeon RX 580',nvidiaPresent:false},{name:'NVIDIA RTX 4060 / AMD Radeon',nvidiaPresent:true}
  ];
  for(const gpu of hardwareCases)for(const [api,apiLabel] of [['dxgi','DirectX 11/12'],['dxgi','DirectX 12'],['vulkan','Vulkan'],['opengl','OpenGL']])
    for(const flags of [{},{hasNativeDlssFg:true,hasNativeFg:true},{antiCheatWarning:true},{hasNativeDlss:true,hasXeMfgDlssSrDx12:true}]){
      const target={api,apiLabel,bitness:64,path:pathExe,rel:'Game.exe',hasNativeFg:false,hasNativeDlss:false,hasNativeDlssFg:false,hasGameStreamlineFg:false,...flags};
      entries.push({name:'=Example',dir,scan:{exeCandidates:[target]},hardware:{gpu,os:'Windows_NT 10.0.22631'},target,antiCheat:!!flags.antiCheatWarning});
    }
  for(const emptyReason of ['installer','xbox-protected','no-exe','renderer-in-dll','no-graphics-exe'])
    entries.push({name:'empty',dir,scan:{emptyReason,exeCandidates:[]},target:null,antiCheat:false});
  const expected=ref.createReport(entries.map(ref.assess),'2026-10-12');
  const actual=JSON.parse(native.assessGames(JSON.stringify(entries)));
  entries.forEach((entry,i)=>assert.deepEqual(actual[i],expected.rows[i],JSON.stringify(entry)));
  for(const input of [
    expected,{...expected,complete:false,scanStatus:'stopped',total:499}, {...expected,complete:false,rows:[],scanStatus:'error'},
    {...expected,complete:undefined,total:undefined,rows:[{name:'  @name ',exe:'../escape.exe',api:' -cmd',message:'\tentry "x"',routes:['bad/name','mfg-scene-feed']}]},
  ]){
    const json=JSON.stringify(input);
    const report=ref.parseReport(input);
    assert.deepEqual(JSON.parse(native.compatibilityReport(json,false)),report);
    assert.equal(native.compatibilityReport(json,true),ref.csv(report));
  }
  for(const invalid of [{}, {...expected,total:-1},{...expected,complete:0},{...expected,scanStatus:'running'},{...expected,rows:Array(501).fill({})}])
    assert.throws(()=>native.compatibilityReport(JSON.stringify(invalid),false),/扫描/);
});

test('details return the same executable policies, protected games, monitor settings and scoped file evidence',async t=>{
  const root=temp(t);
  const game=path.join(root,'Game');
  fs.mkdirSync(game);
  const main=path.resolve(__dirname,'../../main.js');
  const source=fs.readFileSync(main,'utf8');
  const snippet=(start,end)=>source.slice(source.indexOf(start),source.indexOf(end,source.indexOf(start)));
  const state={apiOverrides:{},reshadeProxy:{}};
  const api=require('../../src/core/game-api');
  const payload=path.join(root,'payload');
  writePe(path.join(payload,'streamline/nvngx_dlss.dll'),{version:'310.6.0.0'});
  let handle;
  const context={
    process,fs,path,require:require('node:module').createRequire(main),
    ipcMain:{handle(name,fn){if(name==='details')handle=fn;}},
    loadState:()=>state,gamePreflight:{bindTargets(){}},
    resolvedOptiVersionForGame:()=>'0.10.17',
    compatibility:require('../../src/core/compatibility'),pe:require('../../src/core/pe'),
    installRoutes:require('../../src/shared/install-routes'),renderingApi:require('../../src/shared/rendering-api'),
    journal:require('../../src/core/file-journal'),...api,
    inspectForUi:async dir=>{
      const scan=await require('../../src/core/scan').scanGame(dir);
      for(const exe of scan.exeCandidates){
        const target=api.setupTarget(dir,scan,exe,api.readGamePreference(state.apiOverrides,dir,exe.path)||'auto');
        exe.performanceMonitor=require('../../src/core/optional-graphics').inspectPerformanceMonitor(dir,target,scan.install);
      }
      return {scan,newDlss:'310.6.0.0'};
    }
  };
  const handler=snippet("ipcMain.handle('details'",'let mutationBusy');
  require('node:vm').runInNewContext([
    snippet('function apiPreference(', 'function gameProtonContext('),
    snippet('function reshadeProxyPreference(', '// Renderer can only load'),
    snippet('function feederHostRuntime(', 'function cardTitles('),handler
  ].join('\n'),context);
  const compare=async()=>{
    const expected=JSON.parse(JSON.stringify(await handle({},game)));
    const actual=JSON.parse(native.gameDetails(game,payload,JSON.stringify(state),'0.10.17'));
    assert.deepEqual(actual,expected);
    return actual;
  };
  await compare();
  const exe=writePe(path.join(game,'Game.exe'),{text:'D3D12CreateDevice'});
  writePe(path.join(game,'Legacy/Legacy.exe'),{bitness:32,text:'Direct3DCreate9'});
  writePe(path.join(game,'nvngx_dlss.dll'),{version:'3.7.1.0'});
  write(path.join(game,'ReShade.ini'),'[DLSS5Swapper.HUD]\nMode=2\nCorner=3\n');
  const first=await compare();
  assert.deepEqual(first.exes.find(row=>row.path===exe).performanceMonitor,{installed:false,mode:2,corner:3});
  api.writeGamePreference(state.apiOverrides,game,exe,'d3d11','auto');
  api.writeGamePreference(state.reshadeProxy,game,exe,'d3d11','dxgi');
  write(path.join(game,'BattlEye/launcher.txt'));
  const changed=await compare();
  assert.equal(changed.antiCheatWarning,true);
  write(path.join(game,'_DLSS5_Backup/manifest.json'),JSON.stringify({
    version:1,route:'feeder',game:{exe:'Game.exe',api:'dxgi',apiLabel:'DirectX 11',bitness:64},added:['nvngx_dlss.dll'],replaced:[]
  }));
  await compare();
});

test('offline artwork naming, Unicode title scoring, ownership, and official fallback URLs match the legacy picker',()=>{
  const steam=require('../../src/steamart'),cache=require('../../src/art-cache');
  const rows=[
    {name:'Star Control',id:3},{name:'Control',id:4},{name:'Control',type:'dlc',id:900},
    {name:'鸣潮',id:3513350},{name:'Honkai: Star Rail',id:8},{name:'Control Deluxe',id:5}
  ];
  for(const name of ['Control','CONTROL [2024] (Dodi) Repack','Ｃｏｎｔｒｏｌ','鸣潮','鳴潮','Wuthering_Waves',
    '崩壞：星穹鐵道','hkrpg_bilibili','starRail','Honkai: Star Rail','X Multi12 [test] - CODEX','???',''])
    for(const id of [null,3513350,'292030','1623730','526870','1245620','2277560','2622380',100]){
      assert.deepEqual(JSON.parse(native.artworkSources(name,JSON.stringify(id),JSON.stringify(rows))),{
        clean:steam.cleanName(name),identity:cache.sourceIdentity(name,id),choice:steam.pick(rows,name),tiles:steam.tileUrls(name,id)
      },name+' / '+id);
    }
});

test('diagnostic summaries and flattened environment facts match legacy formatting without disclosing arbitrary names',()=>{
  const diagnostics=require('../../src/core/diagnostics');
  const now=new Date('2026-01-02T03:04:05.006Z'),secret='C:\\Users\\Private\\Machine\\VEN_3300\\Name.exe';
  for(const name of ['NVIDIA GeForce RTX 4080 SUPER '+secret,'AMD Radeon RX 7900 XTX','Intel Arc(TM) B580',
    'Intel UHD Graphics 770','RTX PRO 6000','Iris Xe Graphics','Intel Iris Xe','GeForce GTX 1060 Ti','NVIDIA',
    'Radeon RX6600M',secret,'设备 RTX A6000 工作站',''])for(const route of ['feeder','unknown','sm86-delta']){
    const input={
      version:'1.2.3-beta.7',platform:'win32',activity:'frame one\nframe two',electron:'unknown',
      snapshot:{build:26100,ubr:14,wddm:'3.2',hags:{preference:'enabled',effective:'disabled',source:'dxgi'},
        hybridGraphics:false,vcRuntime:{x64:'available',x86:'missing'},adapters:[{name,driver:'31.0.1.1',kind:'discrete'}]},
      failure:{code:'errNoWriteAccess',api:secret,route,outcome:'rolledBack',phase:'beforeCommit',
        issues:[{rel:'bin\\nvngx_dlss.dll',kind:'changed',phase:'beforeCommit'},
          {rel:'.',kind:'notWritable',phase:'preflight'},{rel:'private/another.dll',kind:'changed',phase:'beforeCommit'}]},
      manifest:{route:'native',game:{api:'dxgi',apiLabel:'DirectX 12',exe:secret}},recoveryPending:false
    };
    const facts={...diagnostics.formatEnvironmentFacts(input.snapshot,input.failure),activity:input.activity};
    const actual=JSON.parse(native.diagnosticText(JSON.stringify(input),now.toISOString()));
    assert.deepEqual(actual,{summary:diagnostics.shareReport({...input,now}),facts,report:diagnostics.report({facts,now}).text});
    assert.ok(!actual.summary.includes('Private'));
  }
});

test('companion add-ons match the original path handling, build identities and switch rules',t=>{
  const root=temp(t),folder=path.join(root,'addons'),payload=path.join(root,'payload');
  const base=path.join(payload,'renodx-dlss5.addon64'),other=path.join(root,'extra','renodx-dlss5.addon64');
  const a=path.join(folder,'test.addon64'),b=path.join(folder,'other.addon64');
  const internal=path.join(folder,'dlss5-lab-overlay.addon64'),missing=path.join(root,'missing.addon');
  for(const f of [base,other,a,b,internal])write(f,f===a||f===b?'same bytes':f);
  const state={addonFiles:[{path:other,name:'My build',tag:'tag',notes:['one']},{path:missing},{path:internal}],
    addons:[other,a,b,internal,missing]};
  const main=path.resolve(__dirname,'../../main.js'),source=fs.readFileSync(main,'utf8');
  const section=(start,end)=>source.slice(source.indexOf(start),source.indexOf(end,source.indexOf(start)));
  const scope={process,fs,path,crypto:require('node:crypto'),require:require('node:module').createRequire(main),
    pe:require('../../src/core/pe'),...require('../../src/core/addon-policy'),...require('../../src/core/path-key'),
    ...require('../../src/core/scan'),addonFolders:()=>[folder],resolvePayloadRoot:()=>payload,loadState:()=>state,
    keyFor:file=>path.resolve(file).toLowerCase()};
  require('node:vm').runInNewContext([section('const KNOWN =','function payload()'),
    section('function storedAddons(', 'ipcMain.handle(')].join('\n'),scope);
  const check=()=>assert.deepEqual(JSON.parse(native.addonCatalog(JSON.stringify(state),payload,folder,base)),JSON.parse(JSON.stringify({
    rows:scope.addonLibrary(),replacement:scope.replacementAddon(base),companions:scope.companionAddons(base)
  })));
  check();
  fs.unlinkSync(other);
  check();
  write(other,'different build');
  check();
});

test('F8 add-on import validates exactly the same COFF headers and digest as Electron',t=>{
  const dir=temp(t),{readNative}=require('../../src/overlays');
  for(const bits of [32,64])for(const ext of ['addon32','addon64','dll'])for(const dll of [false,true]){
    const file=path.join(dir,'panel.'+ext),data=Buffer.alloc(128);
    data.write('MZ');data.writeUInt32LE(64,60);data.write('PE',64);
    data.writeUInt16LE(bits===64?0x8664:0x14c,68);data.writeUInt16LE(dll?0x2000:0,86);
    write(file,data);
    if(dll&&ext==='addon'+bits){
      const {architecture,sha256}=readNative(file);
      assert.deepEqual(JSON.parse(native.overlayFile(file)),{architecture,sha256});
    }else{
      assert.throws(()=>readNative(file),/matching architecture/);
      assert.throws(()=>native.overlayFile(file),/matching architecture/);
    }
  }
});

test('offline public indices match v2 legacy pointers and v3 strict / isolated repository decisions',()=>{
  const v2=require('../../src/core/component-index'), v3=require('../../src/core/component-index-v3');
  const {PROVIDERS}=require('../../src/core/component-sources');
  const generatedAt='2026-03-04T05:06:07.008Z', now=Date.parse(generatedAt);
  const stale=new Date(now-v2.MAX_AGE-1).toISOString(),future=new Date(now+300001).toISOString();
  const row=(repo,keys)=>{
    const first=PROVIDERS[keys[0]];
    if(first.versionTag)return {name:'v6.7.1'};
    const names={
      mfg:'renodx-mfgunlock.addon64','smartergamers-nr':'nvngx_dlssnr.dll',universal:'RTXMFG-test.zip',
      encore:'RTX-Encore-v1.2.3.zip',renodx:'renodx-dlss5_v8.zip',multipass:'renodx-dlss_SF_v5.zip',
      'rhi-nr':'nvngx_dlssnr_v1.zip','rhi-sr':'nvngx_dlss_v1.zip','rhi-fg':'nvngx_dlssg_v1.zip',
      'rhi-rr':'nvngx_dlssd_1.2.zip','rhi-streamline':'streamline_2.4.1.zip',feeder:'DLSS5-Feeder-v1.zip',
      optiscaler:'OptiScaler 1.0+中文.zip','shyvortex-presr':'OptiScaler-NR-v1.2.3.zip',
      'feeder-presr':'OptiScaler-NR-v1.2.3.zip',anr:'anr-fg-V.B1-full.zip','anr-addon':'anr-fg-V.B2-addon.zip',
      'intel-xefg':'XeSS_SDK_3.2.1.zip',sm86:'dlssg-release-1.2.3-x64.zip',
      'optiscaler-presr':'optiscaler-nr-1.2.3-base-123a.zip','sm86-complete':'dlssg-1.2.3-complete-123a.zip',
      'sm86-delta':'rtxfg-1.2.3-dx12-vulkan-complete-123a.zip'
    };
    const assets=keys.map((key,i)=>({id:i+100,name:names[key],size:128,digest:i===0?null:'sha256:'+'ab'.repeat(32),
      created_at:generatedAt,browser_download_url:'https://untrusted.invalid/ignored'}));
    return {id:10,tag_name:first.releaseTag||(repo===v2.modelRepo?'old/v1':'test/1.2+中文'),prerelease:false,
      published_at:generatedAt,hasAssets:!!assets.length,assets};
  };
  const legacy={schema:2,generatedAt,pointers:{'old/v1':'version https://git-lfs.github.com/spec/v1\noid sha256:'+'f'.repeat(64)+'\nsize 128'},
    repos:Object.fromEntries(Array.from(v2.repositories,([repo,keys])=>[repo,[row(repo,keys)]]))};
  const modern={schema:3,generatedAt,repos:Object.fromEntries(Array.from(v3.activeRepositories,([repo,keys])=>[repo,{
    status:'ok',checkedAt:generatedAt,lastAttemptAt:generatedAt,rows:[row(repo,keys)]
  }]))};
  const compare=(input,strict=false)=>{
    let expected;
    try{
      const index=(input.schema===2?v2.validateIndex:strict?v3.validateIndexV3:v3.parseIndexV3)(input,now);
      const value=JSON.parse(JSON.stringify(index,(_,v)=>v instanceof Map?Object.fromEntries(v):v));
      expected={ok:true,value};
    }catch(e){expected={ok:false,expired:e.code==='INDEX_EXPIRED'};}
    const actual=JSON.parse(native.publishedComponentIndex(JSON.stringify(input),now,strict));
    assert.deepEqual(actual,expected);
    return expected;
  };
  assert.equal(compare(legacy).ok,true);
  assert.equal(compare(modern,true).ok,true);
  assert.equal(compare(modern).ok,true);
  const mfg=PROVIDERS.mfg.repo;
  for(const edit of [
    data=>{data.generatedAt=stale;},data=>{data.generatedAt=future;},data=>{data.generatedAt='not a date';},
    data=>{data.repos[mfg].status='offline';},data=>{delete data.repos[mfg];},
    data=>{data.repos[mfg].checkedAt=stale;},data=>{data.repos[mfg].checkedAt=future;},
    data=>{data.repos[mfg].error='invalid code';},
    data=>{data.repos[mfg]={status:'missing',rows:[],error:'absent'};},
    data=>{data.repos[mfg]={...data.repos[mfg],status:'stale',checkedAt:stale,error:'http_503'};},
    data=>{for(const repo of Object.values(data.repos)){repo.checkedAt=stale;repo.status='stale';}},
    data=>{data.repos['unknown/extra']=data.repos[mfg];},data=>{data.pointers={};},
    data=>{data.repos[v2.optionalRepository].rows=legacy.repos[v2.optionalRepository];},
    data=>{data.repos[mfg].rows.push(data.repos[mfg].rows[0]);}
  ]){
    const copy=structuredClone(modern);edit(copy);compare(copy);compare(copy,true);
  }
  for(const edit of [
    r=>{r.tag_name='../bad';},r=>{r.tag_name='bad//tag';},r=>{r.id=0;},r=>{r.hasAssets=false;},
    r=>{r.assets[0].size=0;},r=>{r.assets[0].size=Number.MAX_SAFE_INTEGER+1;},
    r=>{r.assets[0].digest='invalid';},r=>{delete r.assets[0].digest;},
    r=>{r.assets[0].name='malformed.zip';},r=>{r.assets.push(r.assets[0]);},
    r=>{r.assets[0].created_at='bad';},r=>{r.published_at='2024-01-01';}
  ]){
    const a=structuredClone(legacy),b=structuredClone(modern);
    edit(a.repos[mfg][0]);edit(b.repos[mfg].rows[0]);compare(a);compare(b);compare(b,true);
  }
  for(const edit of [
    data=>{data.unavailable=v2.optionalRepository;delete data.repos[data.unavailable];},
    data=>{data.unavailable=mfg;delete data.repos[mfg];},
    data=>{data.pointers.unknown=data.pointers['old/v1'];},data=>{data.pointers['old/v1']+=' invalid';},
    data=>{data.generatedAt=stale;},data=>{data.generatedAt=future;}
  ]){const copy=structuredClone(legacy);edit(copy);compare(copy);}
});

test('release history preserves withdrawals, local variants, stale pagination, hotfix backfills, and latest-only baselines',()=>{
  const file=path.resolve(__dirname,'../../src/core/component-updates.js');
  const source=fs.readFileSync(file,'utf8');
  const snippet=(start,end)=>source.slice(source.indexOf(start),source.indexOf(end,source.indexOf(start)));
  const {PROVIDERS,DEFINITIONS}=require('../../src/core/component-definitions');
  const {modelRepo,optionalRepository}=require('../../src/core/component-index');
  const scope={PROVIDERS,DEFINITIONS,modelRepo,optionalRepository,MODEL_NAME:'nvngx_dlssnr.dll',
    SOURCES_VERSION:9,pinnedModels:[],retired:new Set(['smartergamers-nr','sm86-complete']),
    ...require('../../src/shared/component-addition')};
  require('node:vm').runInNewContext([
    snippet('function stable(', 'function validReleaseTag('),
    snippet('function pinnedModelFor(', 'class ComponentUpdates')
  ].join('\n'),scope);
  const checkedAt='2026-03-30T12:00:00.000Z',before='2026-03-28T12:00:00.000Z',sha='a'.repeat(64);
  const make=(provider,tag,name,extra={})=>({provider,tag,name,component:scope.componentFor(provider),
    repo:PROVIDERS[provider].repo,url:'https://example.invalid/'+name,sha256:sha,...extra});
  const original=make('mfg','v1.0','renodx-mfgunlock.addon64');
  const missing=make('mfg','v0.9',original.name);
  const incoming=[make('mfg','v1.10',original.name),{...original,sha256:'b'.repeat(64)},missing,
    make('sm86','v1.0.1-bugfix2','dlssg.zip',{version:'1.0.1-bugfix2',publishedAt:before}),
    make('rhi-nr','v310.2','first.zip'),make('rhi-nr','v310.2','second.zip'),
    make('rhi-nr','v310.1','older.zip',{stale:true}),make('mfg','v1.11-rc1',original.name,{prerelease:true}),
    make('optiscaler-presr','payloads','fixed.zip',{version:'1.5.3'})];
  const providers=['mfg','sm86','rhi-nr','optiscaler-presr'];
  const packages=[{id:'package-1',component:original.component,files:[{rel:original.name,sha256:sha}]},
    {id:'package-2',component:'dlss-nr',archiveSha256:sha,files:[{rel:'nvngx_dlssnr.dll'}]}];
  const trackedReleases=[{provider:'mfg',component:original.component,tag:'v1.10',packageId:'package-1',assetName:'previous',withdrawn:true},
    {provider:'sm86-complete',packageId:'retired',assetName:'ignore'}];
  const compare=input=>{
    const old=scope.activeMetadata(input.old);
    const index={};
    const result=scope.recordAdditions(old,index,input.observations,input.checkedAt);
    const tracked=new Map(old.trackedReleases.map(r=>[JSON.stringify([r.provider,r.tag,r.packageId]),r]));
    scope.trackLocalReleases(tracked,input.incoming,scope.packageLookup(input.packages,input.incoming.length));
    const partial=scope.partialCandidates(input.incoming,old.candidates,old.additionHistory,input.providers,input.stale);
    const expected=JSON.parse(JSON.stringify({old,index,result,tracked:[...tracked.values()],partial}));
    assert.deepEqual(JSON.parse(native.releaseObservations(JSON.stringify(input))),expected);
  };
  for(const sourcesVersion of [0,6,7,8,9])for(const coverage of ['partial','latest','full'])for(const stale of [false,true]){
    const old={sourcesVersion,checkedAt:sourcesVersion?before:null,candidates:[original,{...missing,provider:'sm86-complete'}],
      trackedReleases,errors:[{provider:'reshade'},{provider:'smartergamers-nr'}],
      etags:{[modelRepo]:'retired'},repositoryChecks:{[modelRepo]:{}},
      recentAdditions:{checkedAt:before,items:[{repo:optionalRepository,component:'sm86'},{repo:modelRepo,component:'dlss-nr'}]}};
    const observations=[{providers,items:incoming,coverage,tag:'v1.10'}];
    compare({old,checkedAt,observations,providers,incoming,stale,packages});
    old.additionHistory={mfg:{full:false,latest:true,latestTag:'v1.0',seen:[scope.additionFor(missing).key]},'sm86-complete':{seen:[]}};
    compare({old,checkedAt,observations,providers,incoming,stale,packages});
    old.additionHistory.mfg.latestTag='v1.9';
    compare({old,checkedAt,observations,providers,incoming,stale,packages});
  }
});

test('a deployed Electron profile remains readable across native settings, receipts, locks and JS restore',async t=>{
  const {fixture,run}=require('./fixtures/legacy.cjs');
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'nf-disk-format-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true,maxRetries:4}));
  write(path.join(root,'test-only.txt'),'NeuralFrame parity fixture');
  const {key}=await run('seed',root);
  const f=fixture(root);
  const call=(name,options={})=>native.libraryAction(f.profile,name,JSON.stringify({dir:f.game,...options})).then(JSON.parse);
  const state=JSON.parse(native.loadProfile(f.settings));
  assert.equal(state.scans[key].api,'DirectX 12');
  assert.equal(state.addonFiles[0].path,state.addon);
  const theme=JSON.parse(native.profileAction('set-theme',JSON.stringify({state,args:['light']})));
  assert.deepEqual(theme.patch,{theme:'light'});
  native.writeAtomic(f.settings,JSON.stringify({...state,...theme.patch}),true);
  await run('deploy',root);
  const original=await run('inspect',root);
  assert.equal(original.settings.theme,'light');
  assert.equal(original.api,'d3d11');
  assert.equal(original.proxy,'d3d11');
  assert.deepEqual(original.settings.futureExtension,{retainMe:['one',2]});
  assert.deepEqual(await call('profile'),original.profile);
  const snapshot=JSON.parse(native.scanGame(f.game));
  assert.equal(snapshot.hasBackup,true);
  assert.equal(snapshot.install.route,'native');
  assert.equal(snapshot.chosen.path,f.exe);
  const inventory=await call('reviewInventory');
  const expected=JSON.parse(JSON.stringify(await f.review.inventory(f.game)));
  const ordered=({rows,...rest})=>({...rest,rows:rows.sort((a,b)=>a.rel.localeCompare(b.rel))});
  assert.deepEqual(ordered(inventory),ordered(expected));
  const lock=await call('reviewLock',{enabled:true});
  assert.deepEqual(f.review.read(f.game).lock,lock.lock);
  await f.review.setLock(f.game,false);
  assert.equal((await call('reviewInventory')).lock,null);
  const restored=await run('restore',root);
  assert.equal(restored.backup,false);
  assert.equal(JSON.parse(native.scanGame(f.game)).hasBackup,false);
  assert.deepEqual(await call('profile'),restored.profile);
  assert.equal(fs.readFileSync(f.original,'utf8'),'original-原件');
  assert.equal(fs.existsSync(f.added),false);
});
