'use strict';
process.env.NEURALFRAME_USE_RUST='0';
const test=require('node:test'),assert=require('node:assert/strict');
const path=require('node:path'),os=require('node:os'),fs=require('node:fs');
const crypto=require('node:crypto');
const policy=require('../../src/core/component-patch-policy');
const {PROVIDERS}=require('../../src/core/component-definitions');
const {packs}=require('../../src/core/runtime-catalog.json');
const {unpack}=require('../../src/core/component-archive');
const engine = require('../../src-tauri/neuralframe.node');
const fixtures=process.env.NEURALFRAME_COMPONENT_UPDATE_FIXTURES||process.env.NEURALFRAME_MFG_ARCHIVES_DIR;
const payload=process.env.NEURALFRAME_TEST_PAYLOAD_DIR;
function temp(t){
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'nf-assessment-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true,maxRetries:4}));
  return root;
}
function release(provider,component,tag,name,sha256='a'.repeat(64),size=10){
  const repo=PROVIDERS[provider].repo;
  return {provider,component,tag,name,repo,sha256,size,url:'https://github.com/'+repo+'/releases/download/'+tag+'/'+name};
}
const assess=(candidate,root,cancelled=false)=>engine.libraryAction(root,'patchAssess',JSON.stringify({candidate,root,cancelled})).then(JSON.parse);
async function compare(row,root){
  const expected=await policy.assess(row,root);
  const actual=await assess(row,root);
  assert.deepEqual(actual,expected,row.name);
  return actual;
}
test('release inspection rejects invalid origins, changed layout, unknown plugins and stale work',async t=>{
  const root=temp(t);
  const name='renodx-dlss5.addon64';
  const row=release('renodx','renodx-nr','renodx-dlss5-8.5.1','renodx-dlss5_8.5.1.zip');
  assert.equal((await compare(row,root)).issue,'layout');
  fs.writeFileSync(path.join(root,name),'unverified');
  assert.equal((await compare(row,root)).issue,'plugin');
  fs.writeFileSync(path.join(root,'README.md'),'notes');
  assert.equal((await compare(row,root)).issue,'plugin');
  fs.writeFileSync(path.join(root,'unknown.dll'),'unverified');
  assert.equal((await compare(row,root)).issue,'layout');
  for(const edit of [{stale:true},{prerelease:true},{url:row.url+'?other'},{repo:'changed/repo'},{withdrawn:true}]){
    assert.equal(await compare({...row,...edit},root),null);
  }
  await assert.rejects(assess(row,root,true),/取消/);
});

test('pinned NGX and Feeder releases match the native interface and private-file assessments',async t=>{
  if(!payload||!fs.existsSync(path.join(payload,'enhanced/sm86-native-fg/nvngx_dlssg.dll')))return t.skip('runtime payload unavailable');
  for(const [provider,id,stem] of [['rhi-fg','sm86-native-fg','dlssg'],['rhi-sr','sm86-native-sr','dlss'],['rhi-rr','rr-modern','dlssd']]){
    const root=temp(t),pack=packs.find(p=>p.id===id);
    const file='nvngx_'+stem+'.dll';
    const source=pack.files.find(v=>path.basename(v.path)===file);
    fs.copyFileSync(path.join(payload,source.path),path.join(root,file));
    const row=release(provider,pack.component,stem+'-'+pack.version,'nvngx_'+stem+'_'+pack.version+'.zip');
    assert.equal((await compare(row,root)).members[0].sha256,source.sha256);
    fs.writeFileSync(path.join(root,file),'invalid PE');
    assert.equal((await compare(row,root)).issue,'binary');
  }
  const root=temp(t);
  const row=release('feeder','feeder','v1.19.1','DLSS5-Feeder-1.19.1.zip');
  fs.cpSync(path.join(payload,'enhanced/feeder-1.19.0'),root,{recursive:true,filter:file=>path.basename(file)!=='DrawText.fxh'});
  assert.equal((await compare(row,root)).members.length,4);
  fs.appendFileSync(path.join(root,'dlss5-feed-helper.addon64'),'unverified');
  assert.equal((await compare(row,root)).issue,'files');
});

for(const [provider,component,tag,filename] of [
  ['universal','mfg-universal','v1.7.3','MFGUnlocker-v1.7.3.zip'],
  ['universal','mfg-universal','v1.8.1','MFGUnlocker-v1.8.1.zip'],
  ['encore','encore','v2.5.2','RTX-Encore-v2.5.2.zip'],
  ['sm86','sm86','0.4.3','dlssg-release-0.4.3-x64.zip'],
  ['sm86-complete','sm86','payloads','dlssg-0.4.3-complete-913a2b26a445.zip'],
  ['sm86-delta','sm86-delta','payloads','rtxfg-0.4.3-dx12-vulkan-r1-complete-4e1f08533932.zip'],
  ['optiscaler-presr','optiscaler','payloads','optiscaler-nr-0.10.0-base-5f3016a8998d.zip'],
  ['intel-xefg','xemfg-intel','v3.0.2','XeSS_SDK_3.0.2.zip'],
]){
  test('native release contract matches real archive '+filename,async t=>{
    if(!fixtures||!fs.existsSync(path.join(fixtures,filename)))return t.skip('release fixture unavailable');
    const root=temp(t),archive=path.join(fixtures,filename);
    const hash=crypto.createHash('sha256');
    for await (const block of fs.createReadStream(archive))hash.update(block);
    const row=release(provider,component,tag,filename,hash.digest('hex'),fs.statSync(archive).size);
    await unpack(archive,root);
    const result=await compare(row,root);
    assert.ok(result?.members?.length,filename+' '+JSON.stringify(result));
    if(provider==='sm86-delta'){
      const version=result.members.find(v=>v.rel.endsWith('/version.dll'));
      fs.appendFileSync(path.join(root,version.rel),'modified');
      assert.equal((await compare(row,root)).issue,'signer');
    }else if(provider==='sm86'){
      const file=path.join(root,'manifest.json');
      const data=JSON.parse(fs.readFileSync(file,'utf8'));
      data.bundle.runtime_packaged=false;
      fs.writeFileSync(file,JSON.stringify(data));
      assert.equal((await compare(row,root)).issue,'files');
    }else if(provider==='universal'){
      fs.writeFileSync(path.join(root,'extra.dll'),'unexpected guest');
      assert.equal((await compare(row,root)).issue,'layout');
    }
  });
}
