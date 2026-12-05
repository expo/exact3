import assert from 'node:assert/strict';
import test from 'node:test';
import {createConfinedWorkerScope, SCRUBBED_AMBIENT_GLOBALS} from './worker-confinement.mjs';

function makeRawWorkerGlobal() {
  return {
    fetch: () => 'ambient-fetch',
    WebSocket: function AmbientWs() {},
    EventSource: function AmbientEs() {},
    XMLHttpRequest: function AmbientXhr() {},
    indexedDB: {open() {}},
    caches: {open() {}},
    importScripts: () => {},
    process: {env: {SECRET: 'leak'}},
    eval: () => 1,
    Function: () => () => 1,
    Buffer: {from() {}},
    navigator: {language: 'en-US', sendBeacon: () => true},
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    crypto: globalThis.crypto,
  };
}

test('stateless worker confinement scrubs all ambient globals, process, timers, and sendBeacon', () => {
  const scope = makeRawWorkerGlobal();
  createConfinedWorkerScope(scope, {}, {mode: 'stateless', freezePrototypes: false});
  for (const name of SCRUBBED_AMBIENT_GLOBALS) {
    assert.equal(scope[name], undefined, `${name} must be scrubbed`);
  }
  assert.equal(typeof scope.process, 'undefined');
  assert.equal(scope.Buffer, undefined);
  assert.equal(scope.setTimeout, undefined);
  assert.equal(scope.navigator.sendBeacon, undefined);
});

test('actor worker confinement enforces grant-checked mediated fetch and refuses undeclared origins', async () => {
  const scope = makeRawWorkerGlobal();
  const seen = [];
  createConfinedWorkerScope(
    scope,
    {
      fetch: async url => {
        seen.push(url);
        return {ok: true, status: 200};
      },
      scheduleTimer: (_fn, delay) => delay + 1,
      cancelTimer: () => {},
    },
    {
      mode: 'actor',
      allowedOrigins: ['https://api.notes.example'],
      freezePrototypes: false,
    },
  );

  const ok = await scope.fetch('https://api.notes.example/v1/notes');
  assert.equal(ok.status, 200);
  assert.deepEqual(seen, ['https://api.notes.example/v1/notes']);

  // Seeded ambient escape: undeclared origin must fail closed.
  await assert.rejects(
    () => scope.fetch('https://evil.example/exfiltrate'),
    /forbidden-global.*undeclared origin/,
  );
  // Seeded ambient escape: XMLHttpRequest / indexedDB / importScripts remain scrubbed in actor mode.
  assert.equal(scope.XMLHttpRequest, undefined);
  assert.equal(scope.indexedDB, undefined);
  assert.equal(scope.importScripts, undefined);
  assert.equal(typeof scope.process, 'undefined');
  assert.equal(scope.setTimeout(() => {}, 10), 11);
});

test('build-bake worker confinement taints and refuses entropy reads', () => {
  const scope = makeRawWorkerGlobal();
  const handle = createConfinedWorkerScope(scope, {}, {mode: 'build-bake', freezePrototypes: false});
  assert.throws(() => scope.crypto.randomUUID(), /render=build tainted/);
  assert.equal(handle.isBuildTainted(), true);
});

test('worker confinement transfers IBSL v1 TypedSlab frames as Transferable ArrayBuffers', () => {
  const scope = makeRawWorkerGlobal();
  let received = null;
  const handle = createConfinedWorkerScope(
    scope,
    {postSlab: (bytes, transfers) => { received = {bytes, transfers}; }},
    {mode: 'stateless', freezePrototypes: false},
  );
  handle.postSlab(new Uint8Array([0x49, 0x42, 0x53, 0x4c]));
  assert.equal(received.transfers.length, 1);
  assert.equal(received.transfers[0], received.bytes.buffer);
});
