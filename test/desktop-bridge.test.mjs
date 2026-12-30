import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
import {setImmediate} from 'node:timers/promises';

const source = name => fs.readFileSync(new URL('../' + name, import.meta.url), 'utf8');
const preload = source('preload.js');
const bridge = source('src-tauri/src/bridge.js');

function desktop({native = true, fail = false, listening = Promise.resolve()} = {}) {
  const callbacks = new Map(), requests = [], regular = [];
  let seq = 0;
  const core = {
    transformCallback(fn, once) {
      assert.equal(once, true);
      const id = ++seq;
      callbacks.set(id, value => { callbacks.delete(id); fn(value); });
      return id;
    },
    async invoke(cmd, payload) {
      assert.equal(cmd, 'lab_request');
      regular.push(JSON.parse(JSON.stringify(payload)));
      return payload.channel;
    },
  };
  const window = {
    __TAURI__: {core, event: {listen: () => listening}},
    __TAURI_INTERNALS__: {unregisterCallback: id => callbacks.delete(id)},
    ipc: native ? {postMessage(data) {
      if (fail) throw Error('closed');
      requests.push(JSON.parse(data));
    }} : undefined,
  };
  window.top = window;
  vm.runInNewContext('(() => {\n' + preload + '\n' + bridge + '\n})();', {
    window, document: {addEventListener() {}}, location: {origin: 'http://tauri.localhost'},
    invokeKey: 'test-key', devOrigin: null,
  });
  return {lab: window.lab, callbacks, requests, regular};
}

test('native reads wait for events and release both callbacks on out-of-order success or failure', async () => {
  const gate = Promise.withResolvers();
  const {lab, callbacks, requests, regular} = desktop({listening: gate.promise});
  const first = lab.boot(), second = lab.settings();
  await setImmediate();
  assert.equal(requests.length, 0);
  gate.resolve();
  await setImmediate();
  assert.equal(callbacks.size, 4);
  assert.deepEqual(requests.map(r => r.payload), [
    {channel: 'boot', args: [], omitted: []}, {channel: 'settings', args: [], omitted: []},
  ]);
  assert.ok(requests.every(r => r.cmd === 'lab_request' && r.__TAURI_INVOKE_KEY__ === 'test-key'));
  callbacks.get(requests[1].callback)({posterCount: 4});
  assert.deepEqual(await second, {posterCount: 4});
  callbacks.get(requests[0].error)('正在退出');
  await assert.rejects(first, /正在退出/);
  assert.equal(callbacks.size, 0);
  assert.deepEqual(regular, []);
});

test('failed posts are never replayed and unavailable message support uses normal Tauri invoke', async () => {
  const failed = desktop({fail: true});
  await assert.rejects(failed.lab.artStatus(), /closed/);
  assert.equal(failed.callbacks.size, 0);
  assert.equal(failed.regular.length, 0);
  const fallback = desktop({native: false});
  assert.equal(await fallback.lab.overlayBridge(), 'overlay-bridge');
  assert.equal(await fallback.lab.boot(), 'boot');
});

test('mutations and calls with optional arguments retain the original IPC contract', async () => {
  const {lab, requests, regular} = desktop();
  await lab.reset();
  await lab.setTheme('dark');
  await lab.enhancedStatus('game', undefined, 'selection');
  await lab.enhancedStatus('game', null, 'selection');
  await lab.enhancedStatus('game');
  assert.equal(requests.length, 0);
  assert.deepEqual(regular, [
    {channel: 'reset', args: [], omitted: []},
    {channel: 'set-theme', args: ['dark'], omitted: []},
    {channel: 'enhanced-status', args: ['game', null, 'selection'], omitted: [1]},
    {channel: 'enhanced-status', args: ['game', null, 'selection'], omitted: []},
    {channel: 'enhanced-status', args: ['game'], omitted: []},
  ]);
});

test('startup decorations return on content paint or timeout and never change graphics preferences', () => {
  for (const end of ['paint', 'timeout', 'reload']) {
    let start, notify, timeout, disconnected = false;
    const root = {dataset: {safeGraphics: 'false', theme: 'dark'}};
    const document = {
      documentElement: root,
      addEventListener(name, fn) { assert.equal(name, 'readystatechange'); start = fn; },
    };
    class PerformanceObserver {
      static supportedEntryTypes = ['paint'];
      constructor(fn) { notify = fn; }
      observe(options) { assert.equal(options.buffered, true); }
      disconnect() { disconnected = true; }
    }
    const window = {PerformanceObserver};
    window.top = window;
    vm.runInNewContext(source('src-tauri/src/first-paint.js'), {
      window, document, PerformanceObserver, location: {pathname: '/index.html'},
      performance: {getEntriesByType: () => [{type: end === 'reload' ? 'reload' : 'navigate'}]},
      setTimeout(fn) { timeout = fn; return 1; },
      clearTimeout(id) { assert.equal(id, 1); timeout = undefined; },
    });
    start();
    if (end !== 'reload') {
      notify({getEntriesByName: () => []});
      assert.equal(root.dataset.nfFirstPaint, '');
      if (end === 'paint') notify({getEntriesByName: name => name === 'first-contentful-paint' ? [{}] : []});
      else timeout();
      assert.ok(disconnected);
    }
    assert.equal(timeout, undefined);
    assert.deepEqual(root.dataset, {safeGraphics: 'false', theme: 'dark'});
  }
});
