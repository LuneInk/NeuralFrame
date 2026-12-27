import test from 'node:test';
import assert from 'node:assert/strict';
import { effectiveMotionQuality, performanceTier } from '../ui/src/performanceTier.ts';
import {
  getAppliedGlassMotionTier,
  getGlassMotionProfile,
  scaleMotionDuration,
  syncGlassMotion,
} from '../ui/src/glassMotion.ts';
import {
  COHESION,
  GLOW,
  GLOW_BRIEF,
  GLOW_SMALL,
  GOOEY,
  LIGHT,
  MENU,
  MIRROR,
  MORPH,
  MORPH_GLOW,
  MORPH_GLOW_SMALL,
  PULL,
  QUICK,
  SPRINGS,
  stepSpring,
} from '../ui/src/components/liquid-glass/engine.ts';
import { PRESS } from '../ui/src/components/liquid-glass/controls/glass/physics.ts';

function snapshotPhysics() {
  return {
    springs: Object.fromEntries(Object.entries(SPRINGS).map(([k, v]) => [k, { omega: v.omega, zeta: v.zeta }])),
    press: { omega: PRESS.omega, zeta: PRESS.zeta },
    pull: { ...PULL },
    cohesion: { ...COHESION },
    light: { ...LIGHT },
    glow: { ...GLOW },
    glowSmall: { ...GLOW_SMALL },
    glowBrief: { ...GLOW_BRIEF },
    morphGlow: { ...MORPH_GLOW },
    morphGlowSmall: { ...MORPH_GLOW_SMALL },
    mirror: { ...MIRROR },
    gooey: { ...GOOEY },
    morph: { ...MORPH },
    menu: { ...MENU },
    quick: {
      stretch: { ...QUICK.stretch },
      morph: { ...QUICK.morph },
      menu: { ...QUICK.menu },
    },
  };
}

function simulateSpring(spring, hz = 60, maxSeconds = 2) {
  const state = { x: 0, v: 0 };
  const dt = 1 / hz;
  let frames = 0;
  let peak = 0;
  let moving = true;
  while (moving && frames < hz * maxSeconds) {
    moving = stepSpring(state, 1, spring, dt);
    peak = Math.max(peak, state.x);
    frames++;
  }
  return { frames, ms: (frames / hz) * 1000, peak, settled: !moving, state };
}

test('effectiveMotionQuality unifies app, system, auto-downgrade, safe graphics and pause states', () => {
  const fast = 'ANGLE (NVIDIA, NVIDIA GeForce RTX 4070 Laptop GPU Direct3D11 vs_5_0 ps_5_0, D3D11)';
  const full = performanceTier({ preference: 'auto', memoryGB: 32, logicalCores: 12, renderer: fast }).quality;
  const balanced = performanceTier({ preference: 'auto', memoryGB: 32, logicalCores: 12, renderer: fast, onBattery: true }).quality;
  const budgetReduced = performanceTier({ preference: 'balanced', constrained: true }).quality;
  const manualReduced = performanceTier({ preference: 'reduced', renderer: fast }).quality;
  const systemReduced = performanceTier({ preference: 'full', accessibility: true, renderer: fast }).quality;
  const safeReduced = performanceTier({ preference: 'full', safeGraphics: true, renderer: fast }).quality;

  assert.equal(full, 'full');
  assert.equal(balanced, 'balanced');
  assert.equal(budgetReduced, 'reduced');
  assert.equal(manualReduced, 'reduced');
  assert.equal(systemReduced, 'reduced');
  assert.equal(safeReduced, 'reduced');

  for (const tier of ['full', 'balanced', 'reduced']) {
    assert.equal(effectiveMotionQuality(tier, false), tier);
    assert.equal(effectiveMotionQuality(tier, true), 'reduced');
  }
});

test('three-tier profiles strictly differentiate full, balanced, and reduced controls', () => {
  const full = getGlassMotionProfile('full');
  const balanced = getGlassMotionProfile('balanced');
  const reduced = getGlassMotionProfile('reduced');

  assert.equal(full.lensDisabled, false);
  assert.equal(balanced.lensDisabled, false);
  assert.equal(reduced.lensDisabled, true);

  assert.equal(full.button.pull, true);
  assert.equal(balanced.button.pull, true);
  assert.equal(reduced.button.pull, false);

  assert.equal(full.navTrack.cursorLight, true);
  assert.equal(balanced.navTrack.cursorLight, false);
  assert.equal(reduced.navTrack.cursorLight, false);
  assert.ok((full.navTrack.refraction ?? 0) > (balanced.navTrack.refraction ?? 0));
  assert.ok((balanced.navTrack.refraction ?? 0) > (reduced.navTrack.refraction ?? 0));
  assert.ok((full.navTrack.caustic ?? 0) > (balanced.navTrack.caustic ?? 0));
  assert.equal(reduced.navTrack.caustic, 0);
  assert.equal(reduced.navTrack.mirror, 0);

  assert.ok(full.switchProps.lensScale > balanced.switchProps.lensScale && balanced.switchProps.lensScale > reduced.switchProps.lensScale);
  assert.ok(full.switchProps.knobBounce > balanced.switchProps.knobBounce && reduced.switchProps.knobBounce === 0);
  assert.ok(full.sliderProps.lensScale > balanced.sliderProps.lensScale && balanced.sliderProps.lensScale > reduced.sliderProps.lensScale);
  assert.ok(full.sliderProps.motionStretch > balanced.sliderProps.motionStretch && reduced.sliderProps.motionStretch === 0);
  assert.ok(full.sliderProps.pressBounce > balanced.sliderProps.pressBounce && reduced.sliderProps.pressBounce === 0);
  assert.ok(full.checkboxProps.swell > balanced.checkboxProps.swell && reduced.checkboxProps.swell === 1);

  assert.equal(scaleMotionDuration(200, 'full'), 200);
  assert.equal(scaleMotionDuration(200, 'balanced'), 124);
  assert.equal(scaleMotionDuration(60, 'balanced'), 50);
  assert.equal(scaleMotionDuration(30, 'balanced'), 30);
  assert.equal(scaleMotionDuration(200, 'reduced'), 0);
  assert.equal(scaleMotionDuration(0, 'balanced'), 0);
});

test('syncGlassMotion tunes live springs cleanly across tiers and restores exact full defaults', () => {
  const pristine = snapshotPhysics();
  try {
    syncGlassMotion('full');
    assert.equal(getAppliedGlassMotionTier(), 'full');
    assert.deepEqual(snapshotPhysics(), pristine);
    const fullSlide = simulateSpring(SPRINGS.slide, 60);
    const fullPress = simulateSpring(SPRINGS.press, 60);
    const fullHoverY = simulateSpring(SPRINGS.hoverY, 60);
    assert.ok(fullSlide.settled && fullSlide.peak > 1.01, 'full slide preserves liquid spring overshoot');
    assert.ok(fullPress.settled && fullPress.peak > 1.05, 'full press preserves spring bounce');
    assert.ok(fullHoverY.settled && fullHoverY.peak > 1.2, 'full hover preserves liquid wobble');

    syncGlassMotion('balanced');
    assert.equal(getAppliedGlassMotionTier(), 'balanced');
    const balSlide = simulateSpring(SPRINGS.slide, 60);
    const balPress = simulateSpring(SPRINGS.press, 60);
    const balHoverY = simulateSpring(SPRINGS.hoverY, 60);
    assert.ok(balSlide.settled && balSlide.ms < fullSlide.ms * 0.7,
      `balanced slide should settle noticeably faster than full (${balSlide.ms.toFixed(0)}ms vs ${fullSlide.ms.toFixed(0)}ms)`);
    assert.ok(balSlide.peak < fullSlide.peak, 'balanced slide overshoots less than full');
    assert.ok(balPress.settled && balPress.ms < fullPress.ms * 0.75,
      `balanced press should settle faster than full (${balPress.ms.toFixed(0)}ms vs ${fullPress.ms.toFixed(0)}ms)`);
    assert.ok(balPress.peak < fullPress.peak, 'balanced press bounces less than full');
    assert.ok(balHoverY.peak < fullHoverY.peak - 0.15, 'balanced hover strongly reduces wobble');
    assert.equal(COHESION.on, false, 'balanced disables inter-button cohesion melting');
    assert.equal(PULL.on, true);
    assert.ok(PULL.reachMax < pristine.pull.reachMax && PULL.release < pristine.pull.release);
    assert.equal(MIRROR.fade, 0, 'balanced changes the reflected image directly');
    assert.equal(pristine.mirror.fade, 600, 'full keeps the upstream transition');
    assert.ok(GLOW.amount < pristine.glow.amount && GLOW.hold < pristine.glow.hold);

    syncGlassMotion('reduced');
    assert.equal(getAppliedGlassMotionTier(), 'reduced');
    for (const hz of [60, 120, 144, 240]) {
      for (const key of ['slide', 'press', 'hoverX', 'hoverY', 'drag']) {
        const res = simulateSpring(SPRINGS[key], hz);
        assert.equal(res.frames, 1, `reduced ${key} must snap in 1 frame at ${hz}Hz`);
        assert.equal(res.peak, 1, `reduced ${key} must not overshoot at ${hz}Hz`);
        assert.deepEqual(res.state, { x: 1, v: 0 });
      }
    }
    assert.equal(PULL.on, false);
    assert.equal(COHESION.on, false);
    assert.equal(LIGHT.on, false);
    assert.equal(GLOW.amount, 0);
    assert.equal(GLOW_SMALL.amount, 0);
    assert.equal(GLOW_BRIEF.hold, 0);
    assert.equal(MIRROR.fade, 0);
    assert.equal(GOOEY.itemsGap, 0);
    assert.equal(MORPH.openDelay, 0);
    assert.equal(MORPH.drop, 0);
    assert.equal(PRESS.omega, 6000);
    assert.equal(PRESS.zeta, 1);

    // Round-trip back through balanced to full must restore bit-for-bit pristine defaults.
    syncGlassMotion('balanced');
    syncGlassMotion('full');
    assert.equal(getAppliedGlassMotionTier(), 'full');
    assert.deepEqual(snapshotPhysics(), pristine);
  } finally {
    syncGlassMotion('full');
  }
});
