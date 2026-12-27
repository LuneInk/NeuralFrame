import test from 'node:test';
import assert from 'node:assert/strict';
import { performanceTier, rendererLabel } from '../ui/src/performanceTier.ts';
import { backdropStyle, motionPreference, motionQuality } from '../ui/src/motionPreferences.ts';
import { toneBackdrop } from '../ui/src/backdropPixels.ts';
import { createFrameBudget } from '../ui/src/motionTiming.ts';

const fast = 'ANGLE (NVIDIA, NVIDIA GeForce RTX 4070 Laptop GPU (0x00002820) Direct3D11 vs_5_0 ps_5_0, D3D11)';
const tier = (options = {}) => performanceTier({preference:'auto', memoryGB:32, logicalCores:12, renderer:fast, ...options});
const quality = options => tier(options).quality;

test('new installs use automatic motion and a cover backdrop without rewriting explicit choices', () => {
  assert.equal(motionPreference(null), 'auto');
  for (const choice of ['auto','full','balanced','reduced']) assert.equal(motionPreference(choice), choice);
  assert.equal(motionPreference('invalid'), 'balanced');
  assert.equal(motionQuality('auto'), 'balanced', 'CSS-only surfaces never get an unknown effective quality');
  for (const choice of ['cover','aurora','solid']) assert.equal(backdropStyle(choice), choice);
  for (const invalid of [null,'invalid','']) assert.equal(backdropStyle(invalid), 'cover');
});

test('ANGLE reports the actual hybrid adapter and omits vendor wrappers and driver details', () => {
  assert.equal(rendererLabel(fast), 'NVIDIA GeForce RTX 4070 Laptop GPU');
  const hybrid = 'ANGLE (Intel, Intel(R) Iris(R) Xe Graphics Direct3D11 vs_5_0 ps_5_0, D3D11)';
  assert.equal(rendererLabel(hybrid), 'Intel Iris Xe Graphics');
  for (const renderer of [hybrid,'Intel UHD Graphics 620','Radeon Vega 8','AMD Radeon 610M',
    'GeForce MX450','GTX 1050 Ti','GTX 1650','Radeon RX 580','Radeon RX 6400','','WebKit WebGL',undefined]) {
    assert.equal(quality({renderer}), 'balanced', renderer);
  }
  for (const renderer of [fast,'RTX 2060','RTX 3060Ti','GeForce RTX 5080','AMD Radeon RX 6600 XT','RX 7900XTX',
    'RX 9070 XT','AMD Radeon(TM) 680M','Radeon 780M','Radeon 880M','Radeon 890M','Intel(R) Arc(TM) Graphics','Intel Arc A770']) {
    assert.equal(quality({renderer}), 'full', renderer);
  }
  for (const renderer of ['Intel(R) HD Graphics 4000','Intel HD Graphics 630','GTX 750 Ti','GTX 970']) {
    assert.equal(quality({renderer}), 'reduced', renderer);
  }
});

test('system settings and unavailable or software graphics take priority even for a saved preference', () => {
  for (const preference of ['auto','full','balanced','reduced']) {
    for (const renderer of [null,'ANGLE (Google, Vulkan 1.3 SwiftShader Device, Vulkan)','Microsoft Basic Render Driver',
      'WARP','llvmpipe','Mesa softpipe','Software Renderer']) {
      assert.equal(quality({preference,renderer}), 'reduced', String(renderer));
    }
    assert.equal(quality({preference,accessibility:true}),'reduced');
    assert.equal(quality({preference,safeGraphics:true}),'reduced');
  }
});

test('power and resource limits cap automatic quality without replacing a manual selection', () => {
  assert.equal(quality({logicalCores:4}),'reduced');
  assert.equal(quality({memoryGB:8}),'reduced');
  assert.equal(quality({logicalCores:6}),'balanced');
  assert.equal(quality({memoryGB:12}),'balanced');
  assert.equal(quality({memoryGB:undefined}),'balanced');
  assert.equal(quality({logicalCores:undefined}),'balanced');
  assert.equal(quality({memoryGB:15.7,logicalCores:8}),'full');
  assert.equal(quality({onBattery:true}),'balanced');
  assert.equal(quality({onBattery:false}),'full');
  assert.equal(quality({preference:'full',onBattery:true,renderer:'Intel UHD Graphics 620'}),'full');
  assert.equal(quality({preference:'balanced'}),'balanced');
  assert.equal(quality({preference:'reduced'}),'reduced');
});

test('one budget step, seven uninterrupted late frames and delayed recovery with no idle sampling', () => {
  assert.equal(quality({constrained:true}),'balanced');
  assert.equal(quality({preference:'full',constrained:true}),'balanced');
  assert.equal(quality({preference:'balanced',constrained:true}),'reduced');
  assert.equal(tier({preference:'reduced',constrained:true}).limited,false);
  const budget = createFrameBudget(), events = [];
  const off = budget.subscribe(() => events.push(budget.constrained));
  let now = 0;
  const sample = (ms, count) => {
    for (let i=0; i<count; i++) {
      budget.sample(now += ms);
      budget.sample(now);
    }
  };
  budget.sample(0);
  sample(35,6);
  sample(16,1);
  sample(35,6);
  assert.deepEqual(events,[]);
  sample(35,1);
  assert.deepEqual(events,[true]);
  sample(35,3);
  sample(16,60);
  assert.equal(budget.constrained,true);
  budget.pause();
  sample(10_000,1);
  sample(16,47);
  assert.equal(budget.constrained,true);
  sample(16,1);
  assert.deepEqual(events,[true,false]);
  off();
  sample(34,7);
  assert.equal(budget.constrained,true);
  assert.deepEqual(events,[true,false]);
});

test('moving from a 144 Hz display to a 60 Hz display does not pin the lower tier', () => {
  for(const gap of [0,800]) {
    const budget=createFrameBudget();
    let now=0;
    for(let i=0;i<80;i++) budget.sample(now+=1000/144);
    now+=gap;
    for(let i=0;i<700;i++) budget.sample(now+=1000/60);
    assert.equal(budget.constrained,false);
    for(let i=0;i<7;i++) budget.sample(now+=34);
    assert.equal(budget.constrained,true);
    budget.pause();
    now+=10_000;
    for(let i=0;i<50;i++) budget.sample(now+=1000/60);
    assert.equal(budget.constrained,false);
  }
});

test('high-refresh displays do not falsely downgrade on 45–60 fps bursts while genuine stalls still downgrade', () => {
  const budget = createFrameBudget();
  const events = [];
  budget.subscribe(() => events.push(budget.constrained));
  let now = 0;
  for (let i = 0; i < 60; i++) budget.sample(now += 1000 / 240);
  // Brief 45–60 fps frames (e.g. page switch or large list toggle) must not trip constrained.
  for (let i = 0; i < 20; i++) budget.sample(now += 22);
  assert.equal(budget.constrained, false);
  assert.deepEqual(events, []);
  // Seven consecutive genuine slow frames (>= 30 ms / missed 60 Hz vsync) still downgrade.
  for (let i = 0; i < 7; i++) budget.sample(now += 34);
  assert.equal(budget.constrained, true);
  assert.deepEqual(events, [true]);
});

test('discrete interaction bursts recover across idle gaps after cooldown without breaking late-frame protection', () => {
  const budget = createFrameBudget();
  let now = 0;
  budget.sample(0);
  for (let i = 0; i < 7; i++) budget.sample(now += 35);
  assert.equal(budget.constrained, true);

  // Smooth frames before the 10 s cooldown expires do not pre-bank recovery.
  for (let f = 0; f < 60; f++) budget.sample(now += 16);
  assert.equal(budget.constrained, true);

  // After cooldown, 7 discrete clicks/page switches separated by 500 ms idle pauses,
  // each measuring an 8-frame smooth burst (7 smooth intervals -> 49 total), recover cleanly.
  now += 10_000;
  for (let click = 0; click < 7; click++) {
    now += 500;
    budget.sample(now); // anchor frame after idle gap
    for (let f = 0; f < 7; f++) budget.sample(now += 16);
  }
  assert.equal(budget.constrained, false, 'Accumulated post-cooldown smooth interaction bursts recover');

  // Re-trigger constrained, then verify a single late frame resets accumulated quick frames.
  for (let i = 0; i < 7; i++) budget.sample(now += 35);
  assert.equal(budget.constrained, true);
  now += 11_000;
  budget.sample(now);
  for (let f = 0; f < 40; f++) budget.sample(now += 16);
  assert.equal(budget.constrained, true);
  budget.sample(now += 35); // late frame resets quick to 0
  for (let f = 0; f < 47; f++) budget.sample(now += 16);
  assert.equal(budget.constrained, true, 'A late frame must reset recovery progress');
  budget.sample(now += 16);
  assert.equal(budget.constrained, false);
});

test('breakStreak isolates page/resize transitions without wiping recovery progress or real stalls', () => {
  const budget = createFrameBudget();
  let now = 0;
  budget.sample(0);
  // 5 slow frames before a page switch + 5 slow frames after must not concatenate into 7+.
  for (let i = 0; i < 5; i++) budget.sample(now += 35);
  budget.breakStreak();
  for (let i = 0; i < 6; i++) budget.sample(now += 35);
  assert.equal(budget.constrained, false);
  // A continuous 7-frame slow run after the switch still constrains.
  budget.sample(now += 35);
  budget.sample(now += 35);
  assert.equal(budget.constrained, true);

  // breakStreak during constrained recovery preserves already accumulated quick frames.
  now += 10_500;
  budget.sample(now);
  for (let i = 0; i < 24; i++) budget.sample(now += 16);
  budget.breakStreak();
  budget.sample(now += 50); // fresh anchor after page switch
  for (let i = 0; i < 24; i++) budget.sample(now += 16);
  assert.equal(budget.constrained, false);
});

test('the final sRGB background stays in its luminance band for every hue and theme', () => {
  const colors=new Uint8ClampedArray(32**3 * 4);
  for(let i=0; i<32**3; i++) colors.set([i%32*255/31, (i>>5)%32*255/31, (i>>10)*255/31,255],i*4);
  const linear=x=>x<=10 ? x/3294.6 : ((x/255+.055)/1.055)**2.4;
  for (const light of [true,false]) {
    const data=colors.slice();
    toneBackdrop(data,light);
    for(let i=0; i<data.length; i+=4) {
      const l=.2126*linear(data[i])+.7152*linear(data[i+1])+.0722*linear(data[i+2]);
      assert.ok(light ? l>=.68 && l<=.86 : l>=.02 && l<=.08);
      assert.equal(data[i+3],255);
    }
  }
});
