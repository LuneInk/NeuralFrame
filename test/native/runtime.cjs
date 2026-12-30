'use strict';
process.env.NEURALFRAME_USE_RUST='0';
const test=require('node:test');
const assert=require('node:assert/strict');
const path=require('node:path');
const fs=require('node:fs');
const os=require('node:os');
const engine = require('../../src-tauri/neuralframe.node');
const reference=require('../../src/core/runtime-status');
const {parseStandalone}=require('../../src/core/standalone-runtime');
const {loadedOverlays}=require('../../src/core/overlay-evidence');
const now=Date.parse('2026-11-05T12:00:30Z');
const proc={pid:77,exe:path.resolve('game/Game.exe'),startedAt:new Date(now-20000).toISOString(),processBirth:'134067000000000001',modules:[],moduleError:null};
const inspect=(op,data)=>JSON.parse(engine.inspectRuntime(op,JSON.stringify({now,process:proc,...data})));
const clean=v=>JSON.parse(JSON.stringify(v));
const compare=(op,data,expected)=>assert.deepEqual(inspect(op,data),clean(expected),op);

test('runtime event parsing distinguishes evaluation, provider output, disabled, failed and stale states',()=>{
  const events=[];
  for(const line of ['telemetry nr[evals=0]','telemetry nr[evals=27]','NR-VERDICT state=ENGAGED','NR-VERDICT state=OFF',
    'NR-VERDICT state=WARMUP','DLSSNR initialized','NR_LAB_READBACK Enable DLSS Neural Rendering=0.000',
    'Failed to load nvngx_dlssnr','Neural feature 18 0xbad00001','ForceMultiplier: 3x','Effective request=5',
    'mfgunlock: slDLSSGGetState reports 3 frames status=0x0','DLSS-G state sample: frames presented since prior query=1',
    'DLSS-G state sample: frames presented since prior query=7 status=0x1','mfgunlock: slDLSSGGetState runtime status is 0x80004005',
    'telemetry nr[evals=4] '+'字'.repeat(900)]){
    events.push({line,file:'ReShade.log',at:now-1000+events.length});
    for(const clock of [now,now+30000])compare('parseEvents',{events,now:clock},reference.parseEvents(events,clock));
  }
});

test('MFG status respects the exact process birth, request limits, restart and sample time',()=>{
  const base={pid:proc.pid,processBirth:proc.processBirth,getStateSeen:true,getStateResult:0,dlssgStatus:0,
    stateSampleAgeMs:150,actualFramesPresented:4,mode:'fixed',multiplier:4,appliedMultiplier:3,pending:true,
    fpsSampleAgeMs:700,fpsSampleWindowMs:200,realFpsMilli:42990,dlssFpsMilli:93001};
  for(const raw of [{},{pid:99},{processBirth:'134067000000000002'},{dlssgStatus:2},{applied:true,appliedFrameGenerationOn:false},
    {fpsSampleAgeMs:24000},{stateSampleAgeMs:-1},{stateSampleAgeMs:50001},{actualFramesPresented:1},{getStateSeen:false},
    {restartRequired:true},{streamlineRebuildRequired:true},{followGame:true},{dynamicMfgSupportKnown:true,dynamicMfgSupported:false},
    {pid:'0x4d'},{restartRequired:1},{streamlineRebuildRequired:1},{followGame:1},{pending:1},{getStateSeen:1,getStateResult:2},
    {getStateSeen:1,getStateResult:0},{multiplier:'0x4',appliedMultiplier:0},{appliedMultiplier:false},
    {gpuFamily:1,activeProviderVersionMajor:310,activeProviderVersionMinor:6,activeProviderVersionBuild:1,safeMaximumMultiplier:2,requestedMultiplierLimited:true,restartRequired:true}]){
    const log={text:JSON.stringify({...base,...raw}),file:'RTXMFG-Universal.status.json',size:345,mtime:now};
    for(const mtime of [now,now+5000,now-25000]){
      log.mtime=mtime;
      compare('parseMfgStatus',{log},reference.parseMfgStatus(log,proc,now));
    }
  }
  for(const text of ['{}','broken','{"pid":77,"processBirth":134067000000000001}','{"pid":77,"processBirth":134067000000000002}',
    '{"pid":77,"getStateSeen":true,"getStateResult":0.0,"dlssgStatus":0.0,"actualFramesPresented":3.0,"stateSampleAgeMs":10.0}']){
    const log={file:'s.status.json',size:Buffer.byteLength(text),mtime:now,text};
    compare('parseMfgStatus',{log},reference.parseMfgStatus(log,proc,now));
  }
});

test('standalone runtime requires fresh cumulative progress and preserves effective vs requested values',()=>{
  let previous,at=now;
  for(const [dlss5State,dlss5Evaluations,extra] of [[2,9,{}],[2,12,{}],[2,12,{}],[2,14,{dlss5Pending:true}],
    [2,14,{}],[0,14,{}],[2,14,{dlss5Live:true}],[2,15,{dlss5Live:'0x1'}],[2,16,{dlss5:false}],[1,18,{}],
    ...[3,4,5,6,7,8,9,10].map(code=>[code,20,{dlss5Result:42}])]){
    const log={file:'s.status.json',fileId:String(at),mtime:at};
    const status={pid:77,dlss5State,dlss5Evaluations,dlss5Live:1,dlss5:true,dlss5HookStage:2,dlss5ResolutionScale:75,
      dlss5Stage:3,dlss5EffectiveScale:50,dlss5Width:1920,dlss5Height:1080,dlss5GpuMs:3.4,dlss5Boost:true,
      activeProviderVersionMajor:310,activeProviderVersionMinor:7,activeProviderVersionBuild:3,activeProviderVersionPrivate:0,...extra};
    const expected=parseStandalone(status,log,at,previous);
    compare('parseStandalone',{status,log,now:at,previous},expected);
    previous=expected.history;at+=3000;
  }
});

test('clock-only log lines require a launch marker, a new file or an observed append',()=>{
  const stamp=new Date(now).toTimeString().slice(0,8);
  const body='多字节\n'+stamp+' [INFO] telemetry nr[evals=5]\r\n2026-11-05T12:00:29Z initialized\npartial';
  const init=stamp+' Initializing ReShade';
  for(const head of ['',init,init+'\n'])for(const birth of [now-80000,now-100]){
    const log={file:'ReShade.log',text:body,head,birth,mtime:now,size:Buffer.byteLength(body),offset:0};
    for(const previous of [undefined,{size:Buffer.byteLength('多字节\n'),baseline:Buffer.byteLength('多字节\n')}]){
      compare('logEvents',{log,previous},reference.logEvents(log,proc,now,previous));
    }
  }
});

test('module evidence separates path, basename and background overlay matches',()=>{
  const modules=['RTSSHooks64.dll','rtsshooks.dll','Nvspcap64.dll','steam.exe','DiscordHook.dll','x.addon64']
    .map(name=>({name,path:path.resolve('bin',name)}));
  for(const source of [null,proc,{...proc,modules},{...proc,modules,moduleError:'access_denied'}]){
    compare('loadedOverlays',{process:source},loadedOverlays(source,now));
    for(const processState of ['running','stopped','unreadable']){
      const runtime={processState,process:source,modules:source?.modules||[]};
      for(const name of ['bin/rtsshooks64.dll','Game/rtsshooks64.dll','config.json','bin/x.addon64','x.asi','game.exe']){
        const file=path.resolve(name);
        compare('moduleState',{file,runtime},reference.moduleState(runtime,file));
      }
    }
  }
});

test('an overlapping process invalidates shared log evidence until a new unambiguous observation',async t=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'nf-runtime-'));
  t.after(()=>fs.rmSync(dir,{force:true,recursive:true,maxRetries:3}));
  const exe=path.join(dir,'Game.exe'),clock=Date.now();
  const game={...proc,exe,startedAt:new Date(clock-10000).toISOString()};
  const scan={chosen:{path:exe,bitness:64},exeCandidates:[{path:path.join(dir,'launcher.exe')}]};
  const samples=[{processes:[]},{processes:[],unreadable:[{pid:123,name:'Game.exe'}]},{processes:[game]},
    {processes:[game,{...game,pid:44}]},{processes:[game]},{processes:[game],unreadable:[{pid:123,name:'Game.exe'}]},
    {processes:[game]},{processes:[]}].map((answer,i)=>({answer,now:clock+i*3000}));
  fs.writeFileSync(path.join(dir,'ReShade.log'),new Date(clock).toISOString()+' telemetry nr[evals=7]\n');
  let current=samples[0];
  const reader=new reference.RuntimeStatus({scanGame:async()=>scan,query:async()=>current.answer,clock:()=>current.now,temp:dir});
  const expected=[];
  for(current of samples)expected.push(await reader.inspect(dir));
  compare('probe',{gameDir:dir,temp:dir,scan,samples},expected);
});
