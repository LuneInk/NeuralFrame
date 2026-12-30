'use strict';
process.env.NEURALFRAME_USE_RUST='0';
const test=require('node:test'), assert=require('node:assert/strict');
const fs=require('node:fs'), os=require('node:os'), path=require('node:path'), crypto=require('node:crypto');
const {ComponentLibrary}=require('../../src/core/component-library');
const {ComponentUpdates,candidates}=require('../../src/core/component-updates');
const {PROVIDERS}=require('../../src/core/component-definitions');
const {repositories,endpoint,indexUrl,modelProvider,optionalRepository}=require('../../src/core/component-index');
const {indexV3Url}=require('../../src/core/component-index-v3');
const {buildIndex}=require('../../scripts/build-component-index.cjs');
const {buildIndexV3}=require('../../scripts/build-component-index-v3.cjs');
const {writePe}=require('../fixtures/pe');
const engine=require('../../src-tauri/neuralframe.node');
const repository='example/NeuralFrame',v3=indexV3Url(repository),v2=indexUrl(repository);
const at=new Date(Date.now()-900000).toISOString(), mfg=PROVIDERS.mfg.repo, api=endpoint(mfg);
function release(repo,tag,name,sha='a'.repeat(64),size=3456) {
  return {id:42,tag_name:tag,prerelease:false,published_at:at,assets:[{id:202,name,size,
    digest:'sha256:'+sha,created_at:at,browser_download_url:'https://github.com/'+repo+'/releases/download/'+tag+'/'+name}]};
}
function fixture(t){
  const folder=fs.mkdtempSync(path.join(os.tmpdir(),'nf-updates-'));
  t.after(()=>fs.rmSync(folder,{recursive:true,force:true,maxRetries:5}));
  const profile=path.join(folder,'Rust 组件更新');
  const root=path.join(profile,'component-library-v1');
  const cache=path.join(root,'updates.json');
  const ref=new ComponentLibrary(path.join(folder,'原版'));
  for (const dir of [root,ref.root]) fs.mkdirSync(dir,{recursive:true});
  const call=(method,input)=>engine.libraryAction(profile,method,JSON.stringify(input)).then(JSON.parse);
  return {profile,root,cache,ref,call,folder};
}
function upstream(){
  const replies={};
  for(const [repo,keys] of repositories){
    const def=PROVIDERS[keys[0]];
    const row={id:20,tag_name:def.releaseTag||'v2.0',published_at:at,prerelease:false,assets:[]};
    replies[endpoint(repo)]={json:repo===mfg?[release(repo,'v2.0','renodx-mfgunlock.addon64')]:def.releaseTag?row:
      def.versionTag?[{name:'v6.8.0'}]:[row],headers:{etag:'"page-1"'}};
  }
  return replies;
}
function fetcher(replies){
  return async url=>{
    const row=replies[url];
    if (!row && url.startsWith('https://raw.githubusercontent.com/'+PROVIDERS[modelProvider].repo+'/'))
      return new Response('version https://git-lfs.github.com/spec/v1\noid sha256:'+'a'.repeat(64)+'\nsize 800');
    const {json,text,status=200,headers={}}=row||{status:404};
    return new Response(json?JSON.stringify(json):text||null,{status,headers});
  };
}
const plain=v=>JSON.parse(JSON.stringify(v));
const stable=v=>JSON.parse(JSON.stringify(v,(key,val)=>{
  if(['nextCheckAt','apiNextCheckAt','indexCheckedAt'].includes(key) && val>0)return 'scheduled';
  if(typeof val==='string' && /T\d\d:\d\d:\d\d\.\d\d\dZ$/.test(val) && Math.abs(Date.parse(val)-Date.now())<120000)return 'current';
  return val;
}));
async function compare(t,replies,{old={},feed=true,manual=false,packages=[]}={}){
  const {ref,cache,root,call}=fixture(t);
  const github={status:()=>({configured:false,available:true}),current:r=>!r,read:()=>({})};
  const client=new ComponentUpdates(ref,{publicRepository:feed?repository:null,fetcher:fetcher(replies),access:github});
  const seed=JSON.stringify({...client.readIndex(),...old});
  for(const file of [client.cache,cache])fs.writeFileSync(file,seed);
  for(const dir of [root,ref.root])fs.writeFileSync(path.join(dir,'catalog.json'),JSON.stringify({schema:1,packages}));
  const expected=await client.check({published:manual});
  const {result,calls}=await call('refreshCheck',{repository:feed?repository:null,manual,replies});
  assert.deepEqual(stable(result),stable(expected));
  const saved=JSON.parse(fs.readFileSync(cache,'utf8'));
  assert.deepEqual(stable(saved),stable(JSON.parse(fs.readFileSync(client.cache,'utf8'))));
  assert.ok(calls.every(r=>!r.auth));
  return {saved,result,calls,call,cache};
}
test('direct API, conditional metadata and incomplete history match the reference',async t=>{
  const replies=upstream();
  const first=await compare(t,replies,{feed:false});
  const cached=await compare(t,{}, {old:first.saved,feed:false});
  assert.ok(cached.result.cached && !cached.calls.length);
  const old={...first.saved,nextCheckAt:0};
  const resumed=await compare(t,{...replies,[api]:{status:304}},{old,feed:false});
  assert.equal(resumed.calls.find(r=>r.url===api).etag,'"page-1"');
  const link='<'+api+'&page=2>; rel="next"';
  const next={...replies,[api]:{json:[release(mfg,'v3.0','renodx-mfgunlock.addon64','b'.repeat(64))],headers:{link}}};
  await compare(t,{...next,[api+'&page=2']:{status:503}},{old,feed:false});
  await compare(t,{...next,[api+'&page=2']:next[api]},{old,feed:false});
  await compare(t,{...next,[api+'&page=2']:replies[api]},{old,feed:false});
  await compare(t,{...replies,[api]:{status:500}},{old,feed:false});
  await compare(t,{...replies,[api]:{json:{unrelated:true}}},{old,feed:false});
  await compare(t,{...replies,[endpoint(optionalRepository)]:{status:503}},{old,feed:false});
});
test('v3, v2 fallback, partial data, stale ETag and cancellation preserve the public index',async t=>{
  const read=fetcher(upstream());
  const current=await buildIndexV3(read);
  const prior=await buildIndex(read);
  const feed={json:current,headers:{etag:'"feed-v3"'}};
  const {saved,call,cache}=await compare(t,{[v3]:feed});
  assert.equal(saved.indexSchema,3);
  await compare(t,{[v3]:{status:404},[v2]:{json:prior}});
  await compare(t,{[v3]:{json:{schema:3}},[v2]:{json:prior}});
  await compare(t,{[v3]:{status:304}},{old:{...saved,nextCheckAt:0}});
  const partial=plain(current);
  delete partial.repos[mfg];
  await compare(t,{[v3]:{json:partial}},{old:{...saved,nextCheckAt:0}});
  const expired={...current,generatedAt:new Date(Date.now()-90000000).toISOString()};
  await compare(t,{[v3]:{json:expired},...upstream()});
  const limited={...saved,apiNextCheckAt:Date.now()+900000,nextCheckAt:0};
  await compare(t,{}, {old:limited});
  const before=JSON.stringify({...saved,nextCheckAt:0});
  fs.writeFileSync(cache,before);
  const {result}=await call('refreshCheck',{repository,replies:{[v3]:{cancel:true}}});
  assert.equal(result.cancelled,true);
  assert.equal(result.cached,true);
  assert.equal(fs.readFileSync(cache,'utf8'),before);
});
test('withdrawals need complete upstream proof and can be reversed',async t=>{
  const replies=upstream();
  const [candidate]=candidates(replies[api].json,'mfg');
  const pkg={id:'3'.repeat(64),component:candidate.component,archiveSha256:candidate.sha256,files:[{rel:candidate.name,sha256:candidate.sha256}]};
  const packages=[pkg];
  const {saved}=await compare(t,replies,{feed:false,packages});
  const old={...saved,nextCheckAt:0};
  const missing=await compare(t,{...replies,[api]:{json:[]}},{old,feed:false,packages});
  assert.equal(missing.result.withdrawn.length,1);
  const restored=await compare(t,replies,{old:{...missing.saved,nextCheckAt:0},feed:false,packages});
  assert.equal(restored.result.withdrawn.length,0);
  const partial=plain(replies);
  delete partial[api].json[0].assets[0].digest;
  await compare(t,partial,{old,feed:false,packages});
});
test('an interrupted check can use published GitHub pages without allowing asset credentials',async t=>{
  const replies=upstream();
  const {saved}=await compare(t,replies,{feed:false});
  const old={...saved,nextCheckAt:Date.now()+100000,
    errors:[{provider:'mfg',message:'GitHub 请求已限流'}]};
  const site='https://github.com/'+mfg+'/releases/';
  const page={text:'<head><meta property="og:url" content="'+site+'tag/v2.0"></head>'};
  const html={text:'<li><a href="/'+mfg+'/releases/download/v2.0/renodx-mfgunlock.addon64">asset</a><input value="sha256:'+'a'.repeat(64)+'"></li>'};
  const {result}=await compare(t,{[site+'latest']:page,[site+'expanded_assets/v2.0']:html},{old,feed:false,manual:true});
  assert.equal(result.publishedCheck.checked,1);
});
test('only catalog release IDs can be downloaded and each byte is verified before import',async t=>{
  const {cache,call,folder,root}=fixture(t);
  const name='renodx-mfgunlock.addon64';
  const file=writePe(path.join(folder,name),{text:'RenoDX-MFG'});
  const data=fs.readFileSync(file);
  const digest=crypto.createHash('sha256').update(data).digest('hex');
  const [candidate]=candidates([release(mfg,'v2.0',name,digest,data.length)],'mfg');
  const store=c=>fs.writeFileSync(cache,JSON.stringify({sourcesVersion:9,candidates:[c],errors:[]}));
  const download=opts=>call('downloadRelease',{id:candidate.id,file,...opts});
  for (const changes of [{provider:'unknown'},{url:'https://example.org/'+name},{sha256:null},{name:'../'+name},{component:'other'},{tag:'other'}]){
    store({...candidate,...changes});
    await assert.rejects(download(),/下载记录无效/);
  }
  store(candidate);
  for (const discard of [true,false]){
    const {result}=await download({cancel:true,discard});
    assert.ok(result.cancelled);
    assert.equal(result.discarded,discard);
  }
  fs.writeFileSync(file,Buffer.alloc(data.length));
  await assert.rejects(download(),/校验失败/);
  assert.ok(!fs.existsSync(path.join(root,'catalog.json')));
  fs.writeFileSync(file,data);
  const {result,progress}=await download();
  assert.equal(result.package.files[0].sha256,digest);
  assert.deepEqual(progress.map(e=>e.stage),['prepare','download','verify']);
  fs.unlinkSync(file);
  const cached=await download();
  assert.equal(cached.result.package.id,result.package.id);
  assert.deepEqual(cached.progress.map(e=>e.stage),['prepare','verify']);
});


// Both engines resolve the exact same remote candidate, but the transport is
// restricted to an existing original ZIP. No fixture is loaded as executable
// code. Compare the resulting on-disk package identities and selection gates.
const originalDir=process.env.NEURALFRAME_COMPONENT_UPDATE_FIXTURES;
const physicalArchives=[
  ['universal','v1.7.3','MFGUnlocker-v1.7.3.zip'],
  ['universal','v1.8.1','MFGUnlocker-v1.8.1.zip'],
  ['rhi-streamline','streamline-2.14.16.0-v2','streamline_2.14.16.0-v2.zip'],
  ['encore','v2.5.2','RTX-Encore-v2.5.2.zip'],
  ['intel-xefg','v3.0.2','XeSS_SDK_3.0.2.zip'],
  ['sm86','0.4.3','dlssg-release-0.4.3-x64.zip'],
  ['shyvortex-presr','v0.10.17','OptiScaler-NR-v0.10.17.zip']
];
for(const [provider,tag,name] of physicalArchives){
  const file=originalDir && path.join(originalDir,name);
  test('verified ZIP ingestion, catalog and reuse match for '+name,
    {skip:!file||!fs.existsSync(file),timeout:540000},async t=>{
      const {ref,cache,call,profile}=fixture(t);
      const sha=crypto.createHash('sha256');
      for await(const bytes of fs.createReadStream(file)) sha.update(bytes);
      const digest=sha.digest('hex'),size=fs.statSync(file).size;
      const record=release(PROVIDERS[provider].repo,tag,name,digest,size);
      const [item]=candidates([record],provider);
      assert.ok(item?.downloadable);
      const data=JSON.stringify({sourcesVersion:9,candidates:[item],errors:[]});
      const reference=new ComponentUpdates(ref,{fetcher:async (url,{headers})=>{
        assert.equal(url,item.url);
        assert.ok(!headers.Authorization);
        const range=/^bytes=(\d+)-(\d+)$/.exec(headers.Range||'');
        const input=fs.createReadStream(file,range?{start:+range[1],end:+range[2]}:{});
        return new Response(require('node:stream').Readable.toWeb(input),range?{
          status:206,headers:{'content-range':'bytes '+range[1]+'-'+range[2]+'/'+size}
        }:undefined);
      }});
      for(const index of [cache,reference.cache])fs.writeFileSync(index,data);
      const expected=await reference.download(item.id);
      const {result,progress}=await call('downloadRelease',{id:item.id,file});
      assert.ok(progress.some(e=>e.stage==='download'));
      // The two imports run in sequence. Validate both ISO timestamps and
      // compare all other fields, including the package and member hashes.
      for(const row of [expected,result]){
        assert.equal(new Date(row.package.at).toISOString(),row.package.at);
      }
      assert.deepEqual(result,{...expected,package:{...expected.package,at:result.package.at}});
      const readByReference=new ComponentLibrary(profile);
      const stored=readByReference.catalog().packages.find(p=>p.id===result.package.id);
      assert.ok(stored);
      assert.ok(await readByReference.verify(stored));
      const again=await call('downloadRelease',{id:item.id,file:path.join(profile,'offline')});
      assert.equal(again.result.package.id,result.package.id);
      assert.ok(!again.progress.some(e=>e.stage==='download'));
    });
}
