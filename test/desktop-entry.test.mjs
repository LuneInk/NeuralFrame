import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

const desktop = fs.readFileSync(new URL('../scripts/native.cjs',import.meta.url),'utf8');
const binding = fs.readFileSync(new URL('../src/core/native-engine.js',import.meta.url),'utf8');

function capture(platform,command,arch='x64') {
  const calls=[];
  const exit={};
  const env={npm_execpath:'npm-cli.js',npm_lifecycle_event:command,
    NEURALFRAME_DEV_UI:'1',TAURI_CONFIG:'external override'};
  const runtime={
    platform,arch,env,execPath:'node',argv:['node','native.cjs',command,'--qa-argument'],
    exit(code){assert.equal(code,0);throw exit;}
  };
  const modules={
    'node:fs':{existsSync:()=>false},'node:path':path,
    'node:child_process':{
      spawnSync(exe,args,{env}) {
        calls.push({exe,args:[...args],env});
        return {status:0};
      }
    }
  };
  try {
    vm.runInNewContext(desktop,{__dirname:import.meta.dirname,process:runtime,
      require:id=>modules[id],console:{warn(){}}});
  } catch (err) {if(err!==exit)throw err;}
  return calls;
}

test('Linux runs the existing Electron entries with the original arguments and no Cargo dependency',()=>{
  for(const cmd of ['start','dev']){
    const calls=capture('linux',cmd);
    assert.deepEqual(calls.map(c=>c.args),[['npm-cli.js','run',cmd+':electron','--','--qa-argument']]);
  }
  assert.throws(()=>capture('linux','runtime'),/Windows x64/);
  const module={exports:{}};
  vm.runInNewContext(binding,{module,require:()=>assert.fail('Windows binding requested on Linux'),
    process:{platform:'linux',arch:'x64',env:{NEURALFRAME_USE_RUST:'1'}}});
  assert.equal(module.exports.engine,null);
});

test('Windows x64 starts the Rust binary and limits the Vite origin to supervised development',()=>{
  for(const cmd of ['start','dev']){
    const calls=capture('win32',cmd);
    const build=calls.find(c=>c.exe==='cargo');
    assert.ok(build.args.includes('neuralframe'));
    assert.ok(!build.args.includes('--workspace'));
    assert.ok(!calls.some(c=>c.args.some(a=>a.includes(':electron'))));
    assert.equal(build.env.NEURALFRAME_DEV_UI,undefined);
    const launch=calls.at(-1);
    assert.equal(launch.args.at(-1),'--qa-argument');
    if(cmd==='start'){
      assert.equal(build.env.TAURI_CONFIG,undefined);
      assert.ok(build.args.includes('custom-protocol'));
      assert.equal(path.basename(launch.exe),'neuralframe.exe');
    }else{
      assert.equal(JSON.parse(build.env.TAURI_CONFIG).build.devUrl,'http://127.0.0.1:5173/');
      assert.ok(build.args.includes('dev-server'));
      assert.equal(launch.args[0],'scripts/native-dev.mjs');
      assert.equal(path.basename(launch.args[1]),'neuralframe.exe');
    }
  }
});
