import assert from 'node:assert/strict';
import { describe, test } from 'bun:test';
import { readFile } from 'node:fs/promises';
import { open, opened, pack, page, refusal, restore, unpack, validName } from '../store.mjs';

describe('the page store interface', () => {
  test('names have the host-independent limits and each refusal names its fix', async () => {
    const rows = (await readFile('game/durable/tests/names.txt', 'utf8')).trimEnd().split('\n');
    for (const row of rows) {
      const [allowed, encoded] = row.split('\t'), name = encoded.replaceAll('\\n', '\n');
      if (allowed === 'yes') assert.equal(validName(name), name);
      else assert.throws(() => validName(name), /E0740:.*fix:/, JSON.stringify(name));
    }
    assert.match(String(refusal('unavailable')), /E0741:.*fix:/);
    assert.match(String(refusal('quota', 8193)), /E0742:.*8193-byte.*fix:/);
  });

  test('restore delegates loading and reconciliation to the session', () => {
    const calls = [];
    restore({ save: [1, 2, 3], resume: { actions: ['right'], contacts: [{ view: 0 }] } }, {
      put: bytes => calls.push(['put', [...bytes]]),
      invoke: name => calls.push(['invoke', name]),
      wasm: { next_tick: () => 9 }, encode: () => [], input: {},
    });
    assert.deepEqual(calls, [
      ['put', [1, 2, 3]],
      ['invoke', 'load'],
      ['invoke', 'resume_live'],
    ]);
  });

  test('keep captures controls and matching settings before awaiting the save, in one blob', async () => {
    const writes = [], held = new Set(['KeyD']), contacts = new Map([[7, { view: 0, position: [10, 20] }]]);
    const storage = {
      status: {}, get: async () => undefined, put: async (name, bytes) => writes.push([name, bytes]),
      drop: async () => {}, close() {}, interruptedPut: async () => {},
    };
    let answer;
    const request = () => new Promise(resolve => { answer = resolve; });
    const kept = await page({ KeyD: 'right' }, { save: 'save', settings: 'settings' }, storage);
    const controls = kept.controls({ request, release() {}, held, contacts, stop() {} });
    const pending = controls.keep();
    await Promise.resolve();
    held.clear(); contacts.clear();
    answer(Uint8Array.of(1, 2, 3));
    await pending;
    assert.equal(writes.length, 1);
    const stored = unpack(writes[0][1]);
    assert.deepEqual(stored.resume.actions, ['right']);
    assert.deepEqual(stored.resume.contacts, [{ view: 0, position: [10, 20] }]);
    assert.deepEqual(stored.resume.settings, { keys: { KeyD: 'right' }, volumes: {} });
    await assert.rejects(controls.keep('settings'), /save and settings names are distinct/);
  });

  test('the settings inside a save win over a separately written older snapshot', async () => {
    const encoded = value => new TextEncoder().encode(JSON.stringify(value));
    const old = encoded({ keys: { KeyA: 'left' }, volumes: { master: 100 } });
    const resume = { actions: [], contacts: [], settings: { keys: { KeyD: 'right' }, volumes: { master: 800 } } };
    const blob = pack(Uint8Array.of(9), resume);
    const storage = {
      status: {}, get: async name => name === 'settings' ? old : blob,
      put: async () => {}, drop: async () => {}, close() {}, interruptedPut: async () => {},
    };
    const kept = await page({}, { save: 'save', settings: 'settings' }, storage);
    assert.deepEqual(kept.keys, { KeyD: 'right' });
    assert.deepEqual(kept.controls({ request() {}, release() {}, held: new Set(), contacts: new Map(), stop() {} }).settings().volumes, { master: 800 });
  });

  async function settingsAfterKeep(seedEmbeddedWins) {
    const blobs = new Map();
    const storage = {
      status: {}, get: async name => blobs.get(name), drop: async name => blobs.delete(name),
      close() {}, interruptedPut: async () => {},
      async put(name, bytes) {
        if (seedEmbeddedWins && name === 'save' && blobs.has(name)) {
          const changed = unpack(bytes).resume.settings;
          blobs.set('settings', new TextEncoder().encode(JSON.stringify(changed)));
          return;
        }
        blobs.set(name, Uint8Array.from(bytes));
      },
    };
    const controls = (await page({ KeyA: 'left' }, { save: 'save', settings: 'settings' }, storage))
      .controls({ request: async () => Uint8Array.of(7, 8, 9), release() {}, held: new Set(), contacts: new Map(), stop() {} });
    await controls.keep();
    await controls.rebind({ KeyD: 'right' });
    await controls.volume('master', 725);
    const relaunched = await page({}, { save: 'save', settings: 'settings' }, storage);
    const settings = relaunched.controls({ request() {}, release() {}, held: new Set(), contacts: new Map(), stop() {} }).settings();
    assert.deepEqual([...relaunched.stored.save], [7, 8, 9]);
    assert.deepEqual(settings, { keys: { KeyD: 'right' }, volumes: { master: 725 } });
  }

  test('a setting changed after a keep survives a reload with the kept save', async () => {
    await settingsAfterKeep(false);
  });

  test('seeded_embedded_settings_always_winning_is_refused', async () => {
    await assert.rejects(settingsAfterKeep(true));
  });

  test('connections close on version change, late success, and failed initialization', async () => {
    const connection = () => ({ closed: 0, close() { this.closed++; }, createObjectStore() {} });
    {
      const db = connection(), request = {}, factory = { open: () => request };
      const result = opened('store', factory);
      request.result = db; request.onsuccess();
      assert.equal(await result, db);
      db.onversionchange();
      assert.equal(db.closed, 1);
    }
    {
      const db = connection(), request = {}, factory = { open: () => request };
      const result = opened('store', factory);
      request.onblocked();
      await assert.rejects(result, /E0741/);
      request.result = db; request.onsuccess();
      assert.equal(db.closed, 1);
    }
    {
      const db = { ...connection(), transaction() { throw Error('initialization failed'); } };
      const request = {}, factory = { open: () => request };
      const result = open({ save: 'save', settings: 'settings', persist: false }, 'store', factory);
      request.result = db; request.onsuccess();
      await assert.rejects(result, /E0741/);
      assert.equal(db.closed, 1);
    }
  });

  test('a persistence answer the browser holds does not hold the store, and reaches its status and its marker when it comes', async () => {
    // The two object stores as maps. A transaction's writes reach the maps when it completes, a task after its
    // requests; each transaction is kept with its mode and options. `closed` makes the next transaction throw.
    const database = () => {
      const stores = { blobs: new Map(), meta: new Map() }, transactions = [];
      const db = { closed: false, close() {}, transaction: (store, mode, options) => {
        if (db.closed) throw Error('the connection is closing');
        const writes = [], tx = { store, mode, options, objectStore: () => ({
          get(key) { const request = {}; queueMicrotask(() => { request.result = stores[store].get(key); request.onsuccess?.(); }); return request; },
          put(value, key) { assert.equal(mode, 'readwrite', 'a write needs a read-write transaction'); writes.push([key, value]); },
        }) };
        transactions.push(tx);
        setTimeout(() => { for (const [key, value] of writes) stores[store].set(key, value); tx.oncomplete(); });
        return tx;
      } };
      return { db, stores, transactions, factory: { open() { const request = { result: db }; queueMicrotask(() => request.onsuccess()); return request; } } };
    };
    const config = { save: 'save', settings: 'settings', persist: true };
    const within = promise => Promise.race([promise, new Promise(resolve => setTimeout(() => resolve('held'), 500))]);
    const never = () => new Promise(() => {}), settle = async () => { for (let i = 0; i < 4; i++) await new Promise(resolve => setTimeout(resolve)); };
    const unhandled = []; const note = reason => unhandled.push(reason); process.on('unhandledRejection', note);
    try {
      {
        // Firefox answers `persist()` only after the player answers its prompt; this answer never comes.
        const { stores, transactions, factory } = database();
        let asked = 0;
        const origin = { persisted: async () => false, persist: () => { asked++; return never(); } };
        const storage = await within(open(config, 'store', factory, origin));
        assert.notEqual(storage, 'held', 'the store opens while the browser holds its answer');
        assert.deepEqual(storage.status, { available: true, persistent: false, evictable: true, persistenceRequested: true });
        await settle();
        assert.equal(stores.meta.has('persistence-asked'), false, 'a prompt left open is not an answer');
        assert(transactions.every(tx => tx.mode === 'readonly'));
        await within(open(config, 'store', factory, origin));
        assert.equal(asked, 2, 'the next opening asks again');
      }
      for (const [answer, persistent] of [[() => Promise.resolve(true), true], [() => Promise.resolve(false), false], [() => Promise.reject(Error('no')), false], [undefined, false]]) {
        // Every answer, a failure and a browser with no such call included, reaches the status and writes the marker durably.
        const { stores, transactions, factory } = database();
        let asked = 0;
        const origin = { persisted: async () => false, ...(answer ? { persist: () => { asked++; return answer(); } } : {}) };
        const storage = await within(open(config, 'store', factory, origin));
        await settle();
        assert.deepEqual(storage.status, { available: true, persistent, evictable: !persistent, persistenceRequested: true });
        assert.equal(stores.meta.get('persistence-asked'), true);
        const write = transactions.filter(tx => tx.mode === 'readwrite');
        assert.deepEqual(write.map(tx => [tx.store, tx.options]), [['meta', { durability: 'strict' }]]);
        const later = await within(open(config, 'store', factory, origin));
        assert.equal(asked, answer ? 1 : 0, 'an answered page does not ask again');
        assert.equal(later.status.persistenceRequested, true);
      }
      {
        // An answer that comes after the page closed its database is dropped without a rejection nobody handles.
        let answer;
        const { db, stores, factory } = database();
        const storage = await within(open(config, 'store', factory, { persisted: async () => false, persist: () => new Promise(resolve => { answer = resolve; }) }));
        db.closed = true; answer(true); await settle();
        assert.deepEqual(storage.status, { available: true, persistent: true, evictable: false, persistenceRequested: true });
        assert.equal(stores.meta.has('persistence-asked'), false);
      }
      {
        // A page that asks for none makes no request and no write.
        const { transactions, factory } = database();
        const storage = await within(open({ ...config, persist: false }, 'store', factory, { persisted: async () => true, persist() { throw Error('asked'); } }));
        await settle();
        assert.deepEqual(storage.status, { available: true, persistent: true, evictable: false, persistenceRequested: false });
        assert(transactions.every(tx => tx.mode === 'readonly'));
      }
      assert.deepEqual(unhandled, []);
    } finally { process.off('unhandledRejection', note); }
  });

  test('bad settings and saves are set aside once and leave reset reachable', async () => {
    for (const [badName, bytes] of [['settings', Uint8Array.of(0xff)], ['save', Uint8Array.of(1, 2)]]) {
      const dropped = [];
      const storage = {
        status: {}, get: async name => name === badName ? bytes : undefined,
        put: async () => {}, drop: async name => dropped.push(name), close() {}, interruptedPut: async () => {},
      };
      const kept = await page({ KeyA: 'left' }, { save: 'save', settings: 'settings' }, storage);
      assert.equal(kept.stored, null);
      assert.equal(kept.error.code, 'E0743');
      assert.deepEqual(dropped, [badName]);
      await kept.controls({ request() { throw Error('no game'); }, release() {}, held: new Set(), contacts: new Map(), stop() {} }).forget();
      assert.deepEqual(dropped, [badName]);
      assert.equal(kept.stored, null);
    }
  });

  test('another identity is refused without preventing a fresh start', () => {
    const failure = Object.assign(Error('E0102: save belongs to another identity'), { code: 'E0102' });
    const calls = [];
    const found = restore({ save: [1], resume: {} }, {
      put: () => {}, invoke: name => { calls.push(name); if (name === 'load') throw failure; },
    });
    assert.equal(found, failure);
    assert.deepEqual(calls, ['load']);
  });
});
