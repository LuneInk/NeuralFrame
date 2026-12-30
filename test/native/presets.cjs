'use strict';
// The desktop reads raw bytes with the same parser exposed by this test binding.
const test=require('node:test');
const assert=require('node:assert/strict');
const path=require('node:path');
const {parsePreset,encodePreset,SCHEMA,MAX_PRESET_BYTES}=require('../../src/core/preset-contract');
const native = require('../../src-tauri/neuralframe.node');

test('preset imports, normalization, build evidence and rejection match every supported route', t=>{
  let count=0;
  function compare(text) {
    let expected;
    ++count;
    try {expected=parsePreset(text);}
    catch(error){
      assert.throws(()=>native.parsePreset(text),e=>e.message===error.message,
        text.slice(0,510)+' expected '+error.message);
      return;
    }
    const actual=native.parsePreset(text);
    assert.deepEqual(JSON.parse(actual),expected,text.slice(0,510));
    assert.deepEqual(parsePreset(actual),parsePreset(encodePreset(expected)));
  }
  const base={schema:SCHEMA,version:1,name:'  测试 A  ',gameName:'Game',createdAt:'2026-12-29T00:00:00.000Z'};
  const routes=['native','feeder','renodx','optiscaler','streamline','wuwa-proxy','encore','anr','anr-addon','optifg','mfg-scene-feed','xemfg','xemfg-optiscaler','sm86','sm86-delta','unknown'];
  for(const route of routes) {
    for(const settings of [{},null,[],{filePath:'bad'}, {components:{nr:'ghp_'+'a'.repeat(20)}},
      {draft:{neuralMode:'oct2026_faster',runtimeStack:'oct2026-310.9.16',hdrCompatibility:true}},
      {draft:{neuralMode:'legacy'},encore:{neuralMode:'legacy'}},{draft:{neuralMode:'legacy'},components:{'dlss-nr':'local'}},
      {draft:{mfgMode:'dynamic'},mfgAdvanced:{model:1,character:-0.3,tone:1.7,characterMask:true}},
      {encore:{runtimeFiles:['nr','fg','sr'],upscaling:'dlss',mfgMode:'x6',nrScale:33,nrPasses:4}},
      {encore:{runtimeFiles:['fg','fg']}},{graphics:{buildId:route,engine:'DLSS',multiplier:2,srMode:'M-FP16'}},
      {graphics:{buildId:route+'-patch-'+'a'.repeat(64),srMode:'Auto-INT8',rrMode:'Mixed',nativeRuntimes:['sr','rr']}},
      {graphics:{buildId:'sm86-042-stock',srMode:'Auto-INT8'}},{graphics:{engine:'XeSS',multiplier:5}},
      {draft:{neuralMode:'legacy',resourcePreset:'full',neuralModelId:'310.9.16-oct2026'}},
      {graphics:{xeMode:'auto',multiplier:1,mfgPackageId:'',intelPackageId:'alt'}},{graphics:null},
      {componentsComplete:true,components:{a:'1',b:''}}, {components:{x:null}}, {components:[]},
      {unused:{logs:[]}},{unused: Array(257).fill(0)}, {unused:'x'.repeat(4097)}, {unused:{constructor:{}}},
      ...[0,1,1.5,2,3,4,5,6,7,true,null,'x3'].map(multiplier=>({graphics:{multiplier}}))]){
      compare(JSON.stringify({...base,route,settings}));
    }
  }
  const settings={components:{'dlss-nr':'user-v1'}};
  const file={name:'Runtime.DLL',sha256:'A'.repeat(64)};
  const build={kind:'package',component:'dlss-nr',packageId:'user-v1',version:'v1.2.3',files:[file]};
  for(const builds of [[],[build],[build,build],[{...build,files:[file,file]}],[{...build,archiveSha256:'a'.repeat(64)}],
    [{...build,version:'secret-1'}],[{...build,component:'another'}],null,{},[false]]){
    compare(JSON.stringify({...base,route:'native',settings,builds}));
  }
  for(const text of ['','{','[]','null','x'.repeat(MAX_PRESET_BYTES+1)])compare(text);
  t.diagnostic(count+' input cases');
});
