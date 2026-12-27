import test from 'node:test';
import assert from 'node:assert/strict';
import { createGlassCursor, setGlassCursorMode } from '../ui/src/components/liquid-glass/cursor.ts';
import { layerPool } from '../ui/src/components/liquid-glass/layer-pool.ts';
import { movedSnapshotCanvas, snapshotMeasurements, withSnapshotFrame } from '../ui/src/components/liquid-glass/snapshot-frame.ts';
import { pictureChanged, samePicture, colorStop } from '../ui/src/components/liquid-glass/snapshot-history.ts';
import { createGlassCanvas, sizeCanvas } from '../ui/src/components/liquid-glass/canvas-size.ts';
import { CLOSED_PANEL_MS, offscreenQueue, OFFSCREEN_MS } from '../ui/src/components/liquid-glass/offscreen.ts';
import { embeddedRaster } from '../ui/src/components/liquid-glass/snapshot-sources.ts';

function globals(t, values) {
  for (const [name, value] of Object.entries(values)) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, value });
    t.after(() => {
      if (previous) Object.defineProperty(globalThis, name, previous);
      else delete globalThis[name];
    });
  }
}

test('both glass renderers follow effective motion and let drags wake stationary controls', t => {
  const media = Object.assign(new EventTarget(), { matches: false });
  const win = Object.assign(new EventTarget(), { matchMedia: () => media });
  const root = new EventTarget();
  let lens, knob;
  t.after(() => {
    lens?.dispose();
    knob?.dispose();
    setGlassCursorMode('full');
  });
  globals(t, { window: win, document: { documentElement: root } });
  const emit = (target, type, data = {}) => target.dispatchEvent(Object.assign(new Event(type), data));
  const move = (x, buttons = 0) => emit(win, 'pointermove', { pointerType: 'mouse', clientX: x, clientY: 0, buttons });
  let glass = 0, controls = 0;
  lens = createGlassCursor(() => glass++);
  knob = createGlassCursor(() => controls++, true);
  move(40);
  for (const cursor of [lens, knob]) {
    assert.equal(cursor.advance(1).relight, true);
    assert.equal(cursor.light(1000, 0, 30, 30), 1);
  }
  setGlassCursorMode('near');
  for (const cursor of [lens, knob]) {
    assert.equal(cursor.advance(1).relight, true);
    assert.equal(cursor.light(0, 30, 30, 30), 1);
    assert.equal(cursor.light(54, 0, 30, 30), 0.5);
    assert.equal(cursor.light(1000, 0, 30, 30), 0);
  }
  setGlassCursorMode('off');
  for (const cursor of [lens, knob]) {
    assert.deepEqual(cursor.advance(0.01), { relight: true, running: false });
    assert.equal(cursor.light(0, 0, 30, 30), 0);
    assert.equal(cursor.advance(1).relight, false);
  }
  glass = controls = 0;
  move(20);
  emit(win, 'scroll');
  assert.deepEqual([glass, controls], [0, 0]);
  move(32, 1);
  assert.deepEqual([glass, controls], [0, 1]);
  emit(media, 'change', { matches: true });
  setGlassCursorMode('full');
  move(27);
  assert.deepEqual([glass, controls], [0, 1]);
  emit(media, 'change', { matches: false });
  for (const cursor of [lens, knob]) {
    assert.equal(cursor.x, 27);
    assert.equal(cursor.advance(0.02).running, true);
    assert.ok(cursor.mix > 0);
  }
  emit(root, 'pointerleave');
  for (const cursor of [lens, knob]) {
    assert.equal(cursor.advance(1).relight, true);
    assert.equal(cursor.mix, 0);
    cursor.dispose();
  }
  glass = controls = 0;
  move(42);
  emit(media, 'change', { matches: true });
  emit(win, 'scroll');
  setGlassCursorMode('near');
  assert.deepEqual([glass, controls], [0, 0]);
});

test('snapshot measurements are shared only within one uninterrupted drawing batch', t => {
  let reads = 0, styles = 0, connected = false;
  const records = [];
  class Watch {
    observe() { connected = true; }
    disconnect() { connected = false; records.length = 0; }
    takeRecords() { return records.splice(0); }
  }
  globals(t, {
    document: { documentElement: {} },
    MutationObserver: Watch,
    getComputedStyle: () => ({ id: ++styles }),
  });
  const node = () => ({ getBoundingClientRect: () => ({ x: ++reads }) });
  const el = node(), output = node();
  assert.equal(snapshotMeasurements(), undefined);
  withSnapshotFrame(() => {
    assert.equal(connected, false, 'no observer until a snapshot is actually drawn');
    const first = snapshotMeasurements();
    assert.equal(connected, true);
    const r = first.rect(el), s = first.style(el), canvas = first.rect(output);
    assert.equal(snapshotMeasurements().rect(el), r);
    assert.equal(snapshotMeasurements().style(el), s);
    records.push({ target: output, attributeName: 'style' });
    movedSnapshotCanvas(output);
    assert.notEqual(snapshotMeasurements().rect(output), canvas);
    assert.equal(snapshotMeasurements().rect(el), r);
    records.push({ target: el, attributeName: 'class' });
    movedSnapshotCanvas(output);
    const second = snapshotMeasurements();
    assert.notEqual(second.style(el), s);
    assert.notEqual(second.rect(el), r);
    for (const change of [{ attributeName: 'style' }, { type: 'childList' }, { type: 'characterData' }]) {
      const old = snapshotMeasurements();
      records.push({ target: el, ...change });
      assert.notEqual(snapshotMeasurements(), old);
    }
    assert.equal(withSnapshotFrame(() => snapshotMeasurements()), snapshotMeasurements());
  });
  assert.equal(connected, false);
  assert.equal(snapshotMeasurements(), undefined);
  assert.throws(() => withSnapshotFrame(() => {
    snapshotMeasurements();
    throw new Error('aborted paint');
  }), /aborted paint/);
  assert.equal(connected, false);
  assert.equal(snapshotMeasurements(), undefined);
});

test('scratch layers count front and back, evict LRU pairs, and preserve native size above budget', () => {
  const pool = layerPool((width, height) => ({ canvas: { width, height } }), 2, 100);
  const one = pool.get(4, 4, 4, 4);
  const two = pool.get(4, 5, 0, 0);
  assert.deepEqual(pool.stats(), { pairs: 2, pixels: 52 });
  assert.equal(pool.get(4, 4, 4, 4), one);
  const three = pool.get(3, 4, 0, 0);
  assert.equal(two.back.canvas.width, 0);
  assert.equal(one.front.canvas.width, 4);
  const four = pool.get(9, 10, 0, 0);
  assert.equal(three.back.canvas.height, 0);
  assert.equal(one.front.canvas.width, 0);
  assert.deepEqual(pool.stats(), { pairs: 1, pixels: 90 });
  const huge = pool.get(200, 180, 400, 360);
  assert.deepEqual(huge.front.canvas, { width: 400, height: 360 });
  assert.equal(pool.get(9, 10, 0, 0), four);
  assert.deepEqual(pool.stats(), { pairs: 1, pixels: 90 });
  pool.clear();
  assert.deepEqual(pool.stats(), { pairs: 0, pixels: 0 });
  assert.equal(four.back.canvas.width, 0);
});

test('decoded inline raster fast path excludes vectors, redirects and opaque origins', () => {
  for (const value of ['data:image/png;base64,aaa', 'data:image/JPEG,xxx', 'data:image/webp;base64,xyz'])
    assert.equal(embeddedRaster(value), true);
  for (const value of [
    'data:image/svg+xml;base64,abc', 'data:image/png+xml,abc', 'data:text/html,xxx',
    'file:///other/media.jpg', 'blob:null/opaque', 'https://local.example/icon.png', 'invalid',
  ]) assert.equal(embeddedRaster(value), false);
});

test('snapshot reuse requires the same drawing, sources, geometry, gradients and loaded fonts', t => {
  class Matrix { a = 1; b = 0; c = 0; d = 1; e = 0; f = 0; }
  class Gradient { addColorStop() {} }
  class Context {
    matrix = new Matrix();
    get canvas() { return { width: 160, height: 52 }; }
    getTransform() { return this.matrix; }
    get fillStyle() { return this.color; }
    set fillStyle(color) { this.color = color; }
    createLinearGradient() { return new Gradient(); }
    fillText() {}
    drawImage() {}
  }
  const font = { status: 'loading' };
  globals(t, {
    CanvasRenderingContext2D: Context, DOMMatrixReadOnly: Matrix, CanvasGradient: Gradient,
    document: { documentElement: { lang: 'zh' }, fonts: new Set([font]) },
  });
  const ctx = new Context(), history = [], source = {};
  let shade = '#eee';
  const compare = () => samePicture(ctx, history, pen => {
    const fill = pen.createLinearGradient(0, 0, 1, 1);
    colorStop(pen, fill, 0, shade);
    pen.fillStyle = fill;
    pen.drawImage(source, 0, 0);
    pen.fillText('标题', 16, 20);
  });
  assert.equal(compare(), false);
  assert.equal(compare(), false, 'unversioned sources may contain video or animated images');
  pictureChanged(source);
  assert.equal(compare(), false);
  assert.equal(compare(), true);
  for (const change of [
    () => { shade = '#123'; },
    () => { font.status = 'loaded'; },
    () => { ctx.matrix.e += 0.5; },
    () => { pictureChanged(source); },
  ]) {
    change();
    assert.equal(compare(), false);
    assert.equal(compare(), true);
  }
  assert.throws(() => samePicture(ctx, history, () => { throw Error('interrupted'); }));
  assert.equal(compare(), false);
});

test('unmeasured glass has no backing pixels, and a returning control keeps its same-size bitmap', t => {
  globals(t, {
    document: {
      createElement(tag) {
        assert.equal(tag, 'canvas');
        let w = 300, h = 150;
        return {
          writes: [],
          get width() { return w; },
          get height() { return h; },
          set width(value) { w = value; this.writes.push(['w', w]); },
          set height(value) { h = value; this.writes.push(['h', h]); },
        };
      },
    },
  });
  const view = createGlassCanvas(), scratch = createGlassCanvas(2, 2);
  assert.deepEqual([view.width, view.height, scratch.width, scratch.height], [0, 0, 2, 2]);
  for (const c of [view, scratch]) sizeCanvas(c, 80, 42);
  sizeCanvas(scratch, 0, 0);
  for (const c of [view, scratch]) {
    c.writes.length = 0;
    sizeCanvas(c, 80, 42);
  }
  assert.deepEqual(view.writes, []);
  assert.deepEqual(scratch.writes, [['w', 80], ['h', 42]]);
  sizeCanvas(view, 81, 42);
  assert.deepEqual(view.writes, [['w', 81]]);
  sizeCanvas(view, 0, 0);
  sizeCanvas(view, 0, 0);
  assert.deepEqual(view.writes.slice(1), [['w', 0], ['h', 0]]);
});

function retirementClock(t) {
  let now = 0, id = 0;
  const alarms = new Map(), released = [];
  globals(t, {
    performance: { now: () => now },
    window: { setTimeout(fn, ms) { alarms.set(++id, { fn, at: now + ms }); return id; } },
    clearTimeout: key => alarms.delete(key),
  });
  function tick(time) {
    now = time;
    for (const [key, { fn, at }] of [...alarms]) if (at <= now) { alarms.delete(key); fn(); }
  }
  return { tick, alarms, released };
}

test('offscreen time is per view, reusable during the grace period and cancelled on disposal', t => {
  const { tick, alarms, released } = retirementClock(t);
  const queue = offscreenQueue(v => released.push(v), () => released.push('detach'));
  queue.hide('first');
  queue.hide('back-soon');
  tick(1000);
  queue.hide('first');
  queue.hide('last');
  queue.show('back-soon');
  assert.equal(alarms.size, 1);
  tick(OFFSCREEN_MS - 1);
  assert.deepEqual(released, []);
  tick(OFFSCREEN_MS);
  assert.deepEqual(released, ['detach', 'first']);
  tick(OFFSCREEN_MS + 1000);
  assert.deepEqual(released, ['detach', 'first', 'detach', 'last']);
  queue.hide('closed');
  queue.clear();
  assert.equal(alarms.size, 0);
});

test('a closed panel retires ahead of an older hidden page and gets a fresh grace period after reopening', t => {
  const { tick, alarms, released } = retirementClock(t);
  const pages = offscreenQueue(v => released.push(v));
  const panels = offscreenQueue(v => released.push(v), () => released.push('detach'), CLOSED_PANEL_MS);
  assert.equal(OFFSCREEN_MS, 20_000);
  assert.equal(CLOSED_PANEL_MS, 2_000);
  pages.hide('page');
  tick(100);
  panels.hide('quick');
  panels.hide('settled');
  panels.hide('unmounted');
  assert.equal(alarms.size, 2);
  tick(1000);
  panels.show('quick');
  panels.show('unmounted');
  tick(1200);
  panels.hide('quick');
  panels.hide('settled');
  tick(2099);
  assert.deepEqual(released, []);
  tick(2100);
  assert.deepEqual(released, ['detach', 'settled']);
  tick(3200);
  assert.deepEqual(released, ['detach', 'settled', 'detach', 'quick']);
  assert.equal(alarms.size, 1);
  tick(20_000);
  assert.equal(released.at(-1), 'page');
  assert.equal(alarms.size, 0);
});
