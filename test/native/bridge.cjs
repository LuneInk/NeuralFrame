'use strict';
// Reference-only compatibility host for differential development tests.
// The desktop peer is deliberately limited to fake pickers in our temp tree.
const test = require('node:test');
const assert = require('node:assert/strict');
const {spawn} = require('node:child_process');
const {once} = require('node:events');
const {createInterface} = require('node:readline');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {setTimeout: delay} = require('node:timers/promises');
const {writePe} = require('../fixtures/pe');
const root = path.resolve(__dirname,'../..');
const runtime = path.join(root,'dist/native-dev');
const desktop = path.resolve(root,process.env.CARGO_TARGET_DIR || 'src-tauri/target','debug/neuralframe.exe');
const contract = [...fs.readFileSync(path.join(root,'preload.js'),'utf8')
  .matchAll(/ipcRenderer\.invoke\('([^']+)'/g)].map(m=>m[1]);
const engine = require(path.join(root,'src-tauri/neuralframe.node'));

function workspace(t) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'nf-native-test-'));
  t.after(()=>{
    if (path.dirname(tmp)===path.resolve(os.tmpdir()) && path.basename(tmp).startsWith('nf-native-test-'))
      fs.rmSync(tmp,{recursive:true,force:true,maxRetries:5,retryDelay:100});
  });
  return tmp;
}

async function start(profile) {
  const child = spawn(process.execPath,[path.join(root,'src/native/host.cjs'),runtime,desktop],{
    cwd:profile,windowsHide:true,stdio:['pipe','pipe','pipe'],
    env:{...process.env, NEURALFRAME_USER_DATA:profile, NEURALFRAME_MANUAL_ONLY:'1'}
  });
  let stderr = '', nextId = 1;
  const inbox = new Map(), frames = [], picks = [];
  const ready = Promise.withResolvers();
  const send = data=>child.stdin.write(JSON.stringify(data)+'\n');
  const lines = createInterface({input:child.stdout,crlfDelay:Infinity});
  child.stderr.setEncoding('utf8');
  child.stderr.on('data',text=>{stderr=(stderr+text).slice(-1200);});
  const exit = once(child,'close');
  const fail = error=>{
    ready.reject(error);
    for (const task of inbox.values()) task.reject(error);
    inbox.clear();
  };
  child.stdin.on('error',fail);
  child.once('error',fail);
  child.once('close',code=>fail(Error('Host exited ' + code + ' ' + stderr)));
  lines.on('line',line=>{
    const msg = JSON.parse(line);
    if (msg.kind==='reply') {
      const pending = inbox.get(msg.id);
      if (!pending) return fail(Error('Unexpected reply'));
      inbox.delete(msg.id);
      if (msg.error) pending.reject(Object.assign(Error(msg.error),{code:msg.code}));
      else pending.resolve(msg.value);
    } else if (msg.kind==='ready') ready.resolve(msg);
    else if (msg.kind==='fatal') fail(Error(msg.message));
    else if (msg.kind==='host') {
      frames.push(msg);
      if (msg.op==='pick') {
        const file = picks.shift();
        send({kind:'result',key:msg.key,value:file ? {canceled:false,filePaths:[file]} : {canceled:true,filePaths:[]}});
      } else if (msg.op==='confirm') {
        send({kind:'result',key:msg.key,value:{response:msg.value.cancelId??0}});
      } else send({kind:'result',key:msg.key,error:'Desktop action not allowed by test'});
    } else frames.push(msg);
  });
  function call(channel,...args) {
    const result = Promise.withResolvers();
    const id = nextId++;
    inbox.set(id,result);
    send({kind:'invoke',id,channel,args,omitted:args.flatMap((a,i)=>a===undefined?[i]:[])});
    return result.promise;
  }
  async function close() {
    if (child.exitCode === null) send({kind:'quit'});
    const result = await Promise.race([exit,delay(6000,null,{ref:false})]);
    if (!result) {child.kill();await exit;}
    assert.equal(result?.[0],0,stderr || 'Host did not close cleanly');
    assert.ok(frames.some(x=>x.kind==='quitting'));
  }
  try {
    const hello = await Promise.race([ready.promise,delay(15000,null,{ref:false})]);
    assert.ok(hello,'Timed out starting host');
    assert.deepEqual(hello.channels.sort(),[...new Set(contract)].sort());
    return {call,frames,picks,close};
  } catch (error) {child.kill();await exit;throw error;}
}

test('DPAPI storage round trips a synthetic token locally and rejects a corrupt record', async t=>{
  const user = workspace(t);
  const access = require('../../src/core/component-access').createAccess(user,{
    isEncryptionAvailable:()=>true,
    encryptString:s=>engine.protect(Buffer.from(s)),
    decryptString:b=>engine.unprotect(b).toString()
  });
  const fake = 'ghp_' + 'notarealcredential'.repeat(2);
  const result = await access.update(fake,async url=>{
    assert.equal(url,'https://api.github.com/rate_limit');
    return new Response(null,{headers:{'x-ratelimit-limit':'5000','x-ratelimit-remaining':'3','x-ratelimit-reset':'120'}});
  });
  assert.equal(result.ok,true);
  const file = path.join(user,'component-github.json');
  assert.equal(fs.readFileSync(file,'utf8').includes(fake),false);
  assert.equal(access.read().token,fake);
  fs.writeFileSync(file,JSON.stringify({...JSON.parse(fs.readFileSync(file)),encrypted:'AAAA'}));
  assert.equal(access.read().problem,'locked');
  access.clear();
  assert.equal(fs.existsSync(file),false);
});

test('only explicitly adding a hidden game makes it visible again, without duplicate entries', {timeout:60000}, async t=>{
  const tmp=workspace(t), profile=path.join(tmp,'profile'), game=path.join(tmp,'游戏');
  fs.mkdirSync(profile);
  writePe(path.join(game,'Game.exe'),{text:'D3D12CreateDevice'});
  const {call,picks,close}=await start(profile);
  try {
    assert.equal(await call('add-game-path',game),game);
    await call('hide',game);
    assert.deepEqual(await call('library'),[]);
    assert.equal(await call('add-game'),null);
    assert.deepEqual((await call('settings')).hidden,[game]);
    assert.equal(await call('add-game-path',game),game);
    assert.deepEqual((await call('library')).map(row=>row.dir),[game]);
    await call('hide',game);
    picks.push(game);
    assert.equal(await call('add-game'),game);
    assert.deepEqual((await call('settings')).hidden,[]);
    const saved=JSON.parse(fs.readFileSync(path.join(profile,'library.json'),'utf8'));
    assert.deepEqual(saved.manual,[game]);
    assert.deepEqual(saved.hidden,[]);
  } finally { await close(); }
});

test('bridge matches preload, routes concurrent replies and handles pick, cancel, updates and artwork', {timeout:60000}, async t=>{
  const tmp=workspace(t), profile=path.join(tmp,'profile'), game=path.join(tmp,'游戏');
  fs.mkdirSync(profile);
  writePe(path.join(game,'Game.exe'),{text:'D3D12CreateDevice'});
  const {call,picks,frames,close}=await start(profile);
  try {
    const [boot,list,settings,check] = await Promise.all([call('boot'),call('library'),call('settings'),call('update-check')]);
    assert.equal(boot.version,require('../../package.json').version);
    assert.deepEqual(list,[]);
    assert.equal(settings.stateFile,path.join(profile,'library.json'));
    assert.equal(check.status,'manual');
    assert.equal((await call('update-apply')).ok,false);
    await assert.rejects(call('openPath',process.execPath),/Unavailable/);
    await assert.rejects(call('quit'),/Unavailable/);
    assert.equal(await call('add-game-path',game),game);
    assert.equal(await call('set-poster',game),null);
    picks.push(path.join(root,'assets/neuralframe/mark-ui.png'));
    const poster=await call('set-poster',game);
    assert.match(poster,/^http:\/\/nf-art\.localhost\/[a-f0-9]{64}$/);
    const card=(await call('library')).find(x=>x.dir===game).poster;
    assert.equal(card.custom,true);
    assert.match(card.url,/^http:\/\/nf-art\.localhost\/[a-f0-9]{64}$/);
    // The library attaches an mtime cache key. Both tokens must resolve to
    // the same copied cover without passing a file URL to WebView2.
    const art=new Map(frames.filter(msg=>msg.kind==='art').flatMap(msg=>msg.entries));
    const original=art.get(new URL(poster).pathname.slice(1));
    assert.equal(path.dirname(original),path.join(profile,'posters'));
    assert.equal(art.get(new URL(card.url).pathname.slice(1)),original);
    const oldBytes=fs.readFileSync(original),invalid=path.join(tmp,'invalid.png');
    fs.writeFileSync(invalid,'not an image');
    picks.push(invalid);
    await assert.rejects(call('set-poster',game),/32 MiB/);
    fs.truncateSync(invalid,32*1024*1024+1);
    picks.push(invalid);
    await assert.rejects(call('set-poster',game),/32 MiB/);
    assert.deepEqual(fs.readFileSync(original),oldBytes);
    assert.deepEqual(fs.readdirSync(path.dirname(original)),[path.basename(original)]);
    picks.push(path.join(tmp,'ignored.addon64'));
    assert.deepEqual(await call('overlay-add'),{ok:true,value:null});
    assert.ok(frames.some(msg=>msg.op==='confirm' && msg.value.cancelId===0));
    await call('set-close-to-tray',false);
    await call('set-remember-window',true);
    assert.ok(frames.some(msg=>msg.kind==='closeToTray' && !msg.value));
    assert.ok(frames.some(msg=>msg.kind==='rememberWindow' && msg.value));
    assert.equal((await call('scan',game)).bitness,64);
    const bridge=await call('overlay-bridge');
    assert.equal('pipeName' in bridge || 'endpoint' in bridge,false);
    assert.equal(await call('reset'),true);
    assert.equal(frames.findLast(msg=>msg.kind==='closeToTray')?.value,true);
    assert.equal(frames.findLast(msg=>msg.kind==='rememberWindow')?.value,false);
    const defaults=await call('settings');
    assert.equal(defaults.closeToTray,true);
    assert.equal(defaults.rememberWindow,false);
  } finally {await close();}
});

test('real IPC imports a local component, previews, commits only once and restores original bytes', {timeout:120000},async t=>{
  const tmp=workspace(t), profile=path.join(tmp,'profile'), game=path.join(tmp,'样本游戏');
  fs.mkdirSync(profile);
  writePe(path.join(game,'Game.exe'),{text:'D3D12CreateDevice'});
  const target = writePe(path.join(game,'nvngx_dlss.dll'),{version:[2,3,0,0],text:'nvngx_dlss.pdb'});
  const source = writePe(path.join(tmp,'incoming','nvngx_dlss.dll'),{version:[3,1,4,0],text:'nvngx_dlss.pdb'});
  const before=fs.readFileSync(target), after=fs.readFileSync(source);
  const {call,picks,close}=await start(profile);
  try {
    assert.equal(await call('add-game-path',game),game);
    assert.equal((await call('library-import','dlss-sr')).cancelled,true);
    picks.push(source);
    const imported=await call('library-import','dlss-sr');
    assert.equal(imported.ok,true,imported.message);
    const draft={'dlss-sr':imported.package.id};
    const apply=token=>call('library-apply',game,token,draft,'patch');
    const plan=await apply();
    assert.ok(plan.preview?.token,JSON.stringify(plan));
    assert.deepEqual(fs.readFileSync(target),before);
    assert.ok(!fs.existsSync(path.join(game,'_DLSS5_Backup')));
    const edited=Buffer.from(before);
    edited[edited.length-1]^=1;
    fs.writeFileSync(target,edited);
    assert.equal((await apply(plan.preview.token)).code,'errPreviewChanged');
    assert.deepEqual(fs.readFileSync(target),edited);
    fs.writeFileSync(target,before);
    const refreshed=await apply();
    assert.ok(refreshed.preview?.token);
    const done=await apply(refreshed.preview.token);
    assert.equal(done.ok,true,JSON.stringify(done));
    assert.deepEqual(fs.readFileSync(target),after);
    assert.equal((await apply(refreshed.preview.token)).code,'errPreviewExpired');
    const restore=await call('restore',game);
    assert.ok(restore.preview?.token,JSON.stringify(restore));
    assert.deepEqual(fs.readFileSync(target),after);
    const restored=await call('restore',game,restore.preview.token);
    assert.equal(restored.ok,true,JSON.stringify(restored));
    assert.deepEqual(fs.readFileSync(target),before);
    assert.deepEqual(fs.readFileSync(source),after);
  } finally {await close();}
});
