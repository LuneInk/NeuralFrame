'use strict';
// Exercise the native engine through the development binding. The expected
// results come from the unmodified JS implementation, with native mode off.
process.env.NEURALFRAME_USE_RUST='0';
delete process.env.NEURALFRAME_NATIVE_HARDWARE;
const path=require('node:path');
const fs=require('node:fs');
const os=require('node:os');
const test=require('node:test');
const assert=require('node:assert/strict');
const engine = require('../../src-tauri/neuralframe.node');
const combined=require('../../src/core/combined-manager');
const environment=require('../../src/core/environment-preflight');
const {evaluateRequirements}=require('../../src/core/route-requirements');
const {writePe}=require('../fixtures/pe');
const policy=require('../../src/core/hardware-profile');
const models=require('../../src/core/neural-models');
const evaluate=(op,input)=>JSON.parse(engine.hardwarePolicy(op,JSON.stringify(input)));

test('GPU profiles, resource tiers and runtime stacks match legacy selection, including manual overrides',()=>{
  for (const name of ['RTX 4060Ti','RTX 4060 Ti','RTX 4050','RTX 4070 Laptop','RTX 4090','RTX 5090 D',
    'RTX 5080 Mobile','NVIDIA RTX PRO 6000 Blackwell','AMD Radeon','L40','GA102','GB203','RTX 2080 Ti',
    'RTX 3080Ti','TITAN RTX','AD102','TU102','A2000','RTX 3090','未知 RTX 3060 Notebook','']) {
    assert.deepEqual(evaluate('architecture',{name}),models.detectGpuArchitecture(name));
    for(const vramTotalMB of [null,0,8192,10240,10240.5,12288]) {
      for(const detected of [true,false]) {
        const gpu={name,vramTotalMB,detected};
        assert.deepEqual(evaluate('autoTier',{gpu}),policy.autoResourceTier(gpu));
        for(const fallbackProfile of [null,'rtx50_desktop']) {
          assert.equal(evaluate('runtimeStack',{gpu,fallbackProfile}),policy.defaultRuntimeStackForGpu(gpu,fallbackProfile));
        }
        for(const overrides of [{},{manifestProfile:'rtx40_laptop'},{defaultProfile:'rtx40_desktop'},
          {requestedProfile:'rtx50_desktop',manifestProfile:'rtx40_laptop',requestedPreset:'auto',manifestPreset:'full'},
          {requestedProfile:'toString',manifestProfile:'rtx40_desktop',manifestPreset:'saving'},{requestedPreset:'full'}]) {
          const input={...overrides,gpu};
          assert.deepEqual(evaluate('profile',input),policy.selectHardwareProfile(input));
          assert.deepEqual(evaluate('preset',input),policy.resolveResourcePreset(input));
        }
      }
    }
  }
});

test('1080p estimates preserve unknown modes and exact warning and critical boundaries',()=>{
  for(const vramTotalMB of [null,0,6144,6480,6820,7200,8192,8400,8540,8940,10240,16384.5]) {
    for(const hardwareProfile of Object.keys(models.HARDWARE_PROFILES)) {
      for(const resourceTier of [null,'saving','full']) {
        for(const neuralMode of ['off','on']) {
          for(const mfgMode of ['off','x2','x3','x4','dynamic','x6']) {
            const input={neuralMode,mfgMode,vramTotalMB,hardwareProfile,resourceTier};
            assert.deepEqual(evaluate('budget',input),combined.estimateVramBudget(input));
          }
        }
      }
    }
  }
});

test('Rust preflight agrees with JS for scheduling, version, resolution and graphics selection',()=>{
  const compare=(context,environment,systemRoot='')=>{
    const native=JSON.parse(engine.evaluateHardwareRequirements(JSON.stringify({context,environment,systemRoot})));
    assert.deepEqual(native,evaluateRequirements(context,environment,{systemRoot}));
  };
  for (const build of [19040,19041,22631,null]) {
    for (const preference of ['enabled','disabled','unknown']) {
      for (const effective of ['enabled','disabled','unknown']) {
        const env={build,hags:{preference,effective},hybridGraphics:true};
        for (const kind of ['restore','component-rollback','apply']) compare({kind,requiresDlssG:true},env);
        compare({kind:'apply',route:'hud',requiresDlssG:true},env);
      }
    }
  }
  const adapters=[{kind:'discrete',name:'RTX 5080'}];
  for(const driverVersion of ['616.55','616.56','616.5','617.1','31.0.1234.1','not known']) {
    for(const gpuName of [null,'NVIDIA RTX 4080','RTX 5080','RTX PRO 6000 Blackwell','RTX 5090D']) {
      const context={requiresOptiScaler:true,driverVersion,gpuName};
      compare(context,{adapters});
      compare(context,{adapters:[...adapters,{kind:'discrete',name:'RTX 4060'}]});
    }
  }
  for (const resolution of ['1080x1920','1440×2560','  3840 X 2160 ','2560x1080','4k',{width:2560,height:1440}]) {
    for (const vramTotalMB of [0,8191.5,8192,8193,null]) compare({resolution,vramTotalMB},{});
  }
});

test('local runtime precedence, x86 helpers and missing or unreadable DLLs agree with the reference',t=>{
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'nf-hw-vc-'));
  t.after(()=>fs.rmSync(root,{recursive:true,force:true,maxRetries:5}));
  const systemRoot=path.join(root,'Windows'),exeDir=path.join(root,'Game');
  fs.mkdirSync(exeDir);
  const compare=(context)=>{
    const input={context,systemRoot,environment:null};
    const actual=JSON.parse(engine.evaluateHardwareRequirements(JSON.stringify(input)));
    assert.deepEqual(actual,evaluateRequirements(context,null,{systemRoot}));
  };
  const x86={requiresFeeder:true,bitness:32,exeDir};
  const x64={requiresOptiScaler:true,bitness:64,exeDir};
  compare(x86);
  compare(x64);
  for(const bitness of [32,64]) {
    const dir=path.join(systemRoot,bitness===32?'SysWOW64':'System32');
    for(const name of ['msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll']) writePe(path.join(dir,name),{bitness});
  }
  compare(x86);
  compare(x64);
  writePe(path.join(exeDir,'msvcp140_atomic_wait.dll'),{bitness:64});
  writePe(path.join(exeDir,'vcruntime140.dll'),{bitness:64});
  fs.mkdirSync(path.join(exeDir,'host64','msvcp140.dll'),{recursive:true});
  compare(x86);
  compare(x64);
});

test('hardware probes and the reference implementation agree on stable fields',async t=>{
  const [hardware,snapshot,reference,legacy]=await Promise.all([
    engine.probeHardware().then(JSON.parse),
    engine.probeEnvironment().then(JSON.parse),
    combined.detectHardwareEnvironment(true),
    environment.probeEnvironment({forceRefresh:true}),
  ]);
  const staticInfo=({checkedAt,gpu:{vramUsedMB,vramFreeMB,...gpu},...rest})=>({...rest,gpu});
  assert.ok(hardware.checkedAt>0 && snapshot.checkedAt>0);
  assert.equal(snapshot.hags.effective,'unknown');
  assert.doesNotMatch(JSON.stringify(snapshot),/pnpdeviceid|PCI\\\\VEN_/i);
  assert.deepEqual(snapshot.vcRuntime,legacy.vcRuntime);
  assert.equal(snapshot.build,legacy.build);
  assert.equal(hardware.gpu.detected,!!hardware.gpu.name);
  // PowerShell may be blocked or time out. Its missing inventory is not
  // evidence that a native probe must also fail.
  if (legacy.adapterStatus==='ok') {
    assert.equal(snapshot.adapterStatus,legacy.adapterStatus);
    assert.deepEqual(snapshot.adapters,legacy.adapters);
    assert.equal(snapshot.hybridGraphics,legacy.hybridGraphics);
    assert.deepEqual(snapshot.hags,legacy.hags);
    assert.equal(snapshot.ubr,legacy.ubr);
    if(legacy.wddm) assert.equal(snapshot.wddm,legacy.wddm);
    if (reference.gpu.detected || !hardware.gpu.detected) {
      assert.deepEqual(staticInfo(hardware),staticInfo(reference));
    }
  } else {
    t.diagnostic('Reference CIM inventory unavailable; checking independent OS and CPU fields');
    for(const key of ['os','cpu','ramGB','cpuCores']) assert.equal(hardware[key],reference[key]);
  }
});

test('private snapshots update the worker cache without changing the display seen by the renderer',async()=>{
  const hw=require('../../src/hardware-ipc');
  const observed=[];
  hw({ipcMain:{handle(){}},screen:{},inspections:()=>({setHardware:s=>observed.push(s)})});
  const snapshot={checkedAt:Date.now()+100,gpu:{name:'RTX 4070',detected:true},display:null};
  hw.acceptSnapshot({channel:'enhanced-hardware',snapshot,refresh:true});
  hw.acceptSnapshot({channel:'enhanced-hardware',snapshot:{checkedAt:1},refresh:true});
  assert.deepEqual(observed,[snapshot]);
  assert.equal(await combined.detectHardwareEnvironment(),snapshot);
  const env={checkedAt:Date.now(),build:19041};
  hw.acceptSnapshot({channel:'get-environment',snapshot:env});
  assert.equal(environment.cachedEnvironment(),env);
});
