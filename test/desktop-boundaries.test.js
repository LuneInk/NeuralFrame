'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { pathToFileURL } = require('node:url');
const { desktopIpc, isLocalPath } = require('../src/desktop-ipc');
const artwork = require('../src/art-files');
const { createDisplayReader } = require('../src/core/display-info');
const { formatEnvironmentFacts } = require('../src/core/diagnostics');
const { probeEnvironment } = require('../src/core/environment-preflight');
const { parseDriverNumber, classifyDisplayAdapter } = require('../src/core/install-guards');

test('desktop IPC requires the live window, main frame and exact application entry before authorization', () => {
  const entry = 'file:///C:/App/index.html';
  const senderFrame = {url: entry};
  const sender = {mainFrame: senderFrame, isDestroyed: () => false};
  const win = {webContents: sender, isDestroyed: () => false};
  let invoke, checks = 0;
  const transport = {handle(_name, run) { invoke = run; }};
  desktopIpc(transport, () => win, entry, (name, args) => {
    checks++;
    assert.equal(name, 'open');
    assert.deepEqual(args, ['known']);
  }).handle('open', (_event, dir) => dir);
  const event = {sender, senderFrame};
  assert.equal(invoke(event, 'known'), 'known');
  for (const source of [{}, {...event, sender: {...sender}}, {...event, senderFrame: {...senderFrame}}]) {
    assert.throws(() => invoke(source, 'known'), /Invalid desktop IPC sender/);
  }
  senderFrame.url = entry + '/another';
  assert.throws(() => invoke(event, 'known'), /Invalid desktop IPC sender/);
  senderFrame.url = entry;
  win.isDestroyed = () => true;
  assert.throws(() => invoke(event, 'known'), /Invalid desktop IPC sender/);
  assert.equal(checks, 1);
});

test('local paths exclude Windows shares, rooted and device paths, streams and control characters', () => {
  for (const file of ['\\\\host\\share', '//host/share', '\\\\?\\C:\\Game', '\\Device', 'C:relative',
    'C:\\game.exe:other', 'C:\\game\0', null]) assert.equal(isLocalPath(file, 'win32'), false);
  assert.equal(isLocalPath('D:\\游戏\\game.exe','win32'), true);
  assert.equal(isLocalPath('/games/application','linux'), true);
});

test('display timeout does not poison subsequent reads and concurrent probes share work',
  {skip: process.platform !== 'win32'}, async () => {
    const screen = {getPrimaryDisplay: () => ({id: 1, bounds:{x:0,y:0,width:1920,height:1080},scaleFactor:2}),
      dipToScreenPoint: ({x,y}) => ({x:x*2,y:y*2})};
    let calls = 0;
    const read = createDisplayReader(screen, async () => {
      if (++calls === 1) throw new Error('timeout');
      return [{X:0,Y:0,Width:3840,Height:2160}];
    });
    assert.equal((await read()).resolution, undefined);
    const both = await Promise.all([read(),read()]);
    assert.deepEqual(both.map(v => v.resolution),['3840x2160','3840x2160']);
    await read();
    assert.equal(calls, 2);
  });

test('diagnostics preserve known HAGS sources and retain the last complete snapshot after an interrupted probe', async () => {
  const record = source => formatEnvironmentFacts({hags:{source}}).hagsSource;
  for (const source of ['d3dkmt:WDDM2_7_CAPS', 'd3dkmt:WDDM2_7_CAPS+registry:HwSchMode']) assert.equal(record(source),source);
  assert.equal(record('d3dkmt:WDDM2_7_CAPS+invalid'),'unknown');
  const result = await probeEnvironment({platform:'win32', vcInspector:()=>({}),
    runner:async ()=>'{"build":26100}\r\n{"build":26100,"ubr":33,"hwSchMode":2}\r\n{"build":26100,"hagsEf'});
  assert.equal(result.build,26100);
  assert.equal(result.ubr,33);
  assert.notEqual(result.hags.source,'d3dkmt:WDDM2_7_CAPS+registry:HwSchMode');
});

test('short driver versions and integrated Arc and Radeon names retain their hardware classifications', () => {
  assert.equal(parseDriverNumber('616.6'),parseDriverNumber('616.60'));
  assert.notEqual(parseDriverNumber('616.6'),parseDriverNumber('616.06'));
  for (const model of ['140V','130V','140T']) {
    assert.equal(classifyDisplayAdapter({vendor:'8086',name:'Intel(R) Arc(TM) '+model+' Graphics'}),'integrated');
  }
  assert.equal(classifyDisplayAdapter({vendor:'1002',name:'AMD Radeon 8060S Graphics'}),'integrated');
  assert.equal(classifyDisplayAdapter({vendor:'8086',name:'Intel Arc A770'}),'discrete');
});

test('removing obsolete cover copies preserves current images and unrelated or external files', t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(),'nf-covers-'));
  t.after(() => fs.rmSync(root,{recursive:true,force:true}));
  const dir = path.join(root,'art');
  fs.mkdirSync(dir);
  const copy = name => path.join(dir,'0'.repeat(16)+'-cover-'+name.repeat(64)+'.jpg');
  const old=copy('1'), current=copy('2'), other=path.join(dir,'manual.jpg'), outside=path.join(root,path.basename(old));
  for (const file of [old,current,other,outside]) fs.writeFileSync(file,'sample');
  const url = file => pathToFileURL(file).href;
  const state={art:{game:{cover:url(current)}}};
  artwork.retire(root,state,[old,current,other,outside].map(url));
  assert.equal(fs.existsSync(old),false);
  for (const file of [current,other,outside]) assert.ok(fs.existsSync(file));
  artwork.reset(root,state);
  assert.equal(fs.existsSync(current),false);
  for (const file of [other,outside]) assert.ok(fs.existsSync(file));
});

test('the compact preset build lookup matches the published runtime catalog', () => {
  const {packs}=require('../src/core/runtime-catalog.json');
  const expected=Object.fromEntries(packs.filter(p=>['sm86','sm86-delta'].includes(p.component)).map(p=>[p.id,p.component]));
  assert.deepEqual(require('../src/shared/sm86-preset-builds.json'),expected);
});
