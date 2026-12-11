import { expect, test } from 'bun:test';
import { createHash, createPrivateKey, createPublicKey, sign as edSign } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const vectorsPath = process.env.EXACT_WEB_DELIVERY_VECTORS;
// A seeded run points the suite at a mutated copy of the module.
const modulePath = process.env.EXACT_WEB_DELIVERY_MODULE ?? path.resolve(import.meta.dir, '../src/delivery.js');
const defaultModuleUrl = pathToFileURL(modulePath).href;
const delivery = await import(defaultModuleUrl);
const { createDeliveryClient, parseRoot, parseTargets, parseTimestamp, storageKey } = delivery;

// One origin's exclusive lock, shared by the tabs of a storage. `queued()` resolves when a
// request arrives while the lock is held.
function memoryLock() {
  let tail = Promise.resolve();
  let held = false;
  let waiters = [];
  const lock = (_name, fn) => {
    if (held) waiters.splice(0).forEach((resolve) => resolve());
    const run = tail.then(async () => {
      held = true;
      try {
        return await fn();
      } finally {
        held = false;
      }
    });
    tail = run.catch(() => {});
    return run;
  };
  lock.queued = () => new Promise((resolve) => waiters.push(resolve));
  return lock;
}

// An origin's CacheStorage: named caches of response bodies by request URL. Each hook runs
// before its operation and may throw, as a browser's cache may refuse.
function memoryCaches(hooks = {}) {
  const stores = new Map();
  const urlOf = (request) => (typeof request === 'string' ? request : request.url);
  return {
    async open(name) {
      await hooks.open?.(name);
      if (!stores.has(name)) stores.set(name, new Map());
      const entries = stores.get(name);
      return {
        match: async (request) => (entries.has(urlOf(request)) ? new Response(entries.get(urlOf(request))) : undefined),
        put: async (request, response) => {
          await hooks.put?.(urlOf(request));
          entries.set(urlOf(request), new Uint8Array(await response.arrayBuffer()));
        },
        keys: async () => {
          await hooks.keys?.();
          return [...entries.keys()].map((url) => new Request(url));
        },
        delete: async (request) => entries.delete(urlOf(request)),
      };
    },
    size: () => [...stores.values()].reduce((n, entries) => n + entries.size, 0),
    urls: () => [...stores.values()].flatMap((entries) => [...entries.keys()]).sort(),
  };
}

const BLOB_URL = 'https://exact-delivery.invalid/blob/';
const blobUrls = (bundle) => Object.keys(bundle.blobs).map((digest) => BLOB_URL + digest).sort();

function memoryStorage() {
  const map = new Map();
  return {
    lock: memoryLock(),
    getItem(k) {
      return map.has(k) ? map.get(k) : null;
    },
    setItem(k, v) {
      map.set(k, String(v));
    },
  };
}

// Signing harness: deterministic Ed25519 keys and exact-trust-v1 envelopes.
const DOMAIN = 'app.test';
const CHANNEL = 'prod';
const TARGET = 'web-static';
const T0 = 1_700_000_000;
const NOW = T0 + 1_000;
const PKCS8_ED25519 = Buffer.from('302e020100300506032b657004220420', 'hex');
const sha256hex = (data) => createHash('sha256').update(data).digest('hex');

function signer(seed) {
  const priv = createPrivateKey({
    key: Buffer.concat([PKCS8_ED25519, Buffer.alloc(32, seed)]),
    format: 'der',
    type: 'pkcs8',
  });
  const pub = createPublicKey(priv).export({ format: 'der', type: 'spki' }).subarray(12);
  return { priv, pubHex: pub.toString('hex'), kid: sha256hex(pub) };
}

const R1 = signer(1);
const K1 = signer(2);
const K2 = signer(3);
const S1 = signer(4);
const S2 = signer(5);
const S3 = signer(6);

function envelope(payload, signers) {
  const sigs = signers.map((s) => `sig ${s.kid} ${edSign(null, Buffer.from(payload), s.priv).toString('hex')}`);
  return `${payload}\n---\n${sigs.join('\n')}\n`;
}

function roleLines(name, keys) {
  const sorted = [...keys].sort((a, b) => (a.kid < b.kid ? -1 : 1));
  return [
    `${name}_threshold ${sorted.length ? 1 : 0}`,
    `${name}_keys ${sorted.length}`,
    ...sorted.map((k) => `${k.kid} ${k.pubHex}`),
  ];
}

function makeRoot({ version = 1, root = [R1], targets = [K1], timestamp = [S1], signers = [R1] } = {}) {
  const payload = [
    'exact-trust-v1:root',
    `domain ${DOMAIN}`,
    `channel ${CHANNEL}`,
    `version ${version}`,
    `issued_at ${T0}`,
    `expires_at ${T0 + 90 * 86_400}`,
    'freshness automated:86400',
    'max_targets_validity 86400',
    ...roleLines('root', root),
    ...roleLines('targets', targets),
    ...roleLines('timestamp', timestamp),
  ].join('\n');
  return envelope(payload, signers);
}

const ROOT1 = makeRoot();

function makeRelease({
  seq,
  tsSeq = seq,
  payloads = { 'app.html': `<h1>v${seq}</h1>` },
  schema = { min_read: 1, max_read: 1, writes: 1 },
  targetsKey = K1,
  tsKey = S1,
  editTargets = (lines) => lines,
  rootChain = [],
}) {
  const issuedAt = T0 + seq;
  const assets = {};
  const blobs = {};
  for (const [name, text] of Object.entries(payloads)) {
    const bytes = Buffer.from(text);
    const digest = sha256hex(bytes);
    assets[name] = { sha256: digest, bytes: bytes.length };
    blobs[digest] = bytes.toString('base64');
  }
  const manifest = JSON.stringify({
    target: TARGET,
    runtime_abi: 1,
    plan_format: 1,
    grants: [],
    linked_capabilities: [],
    schema,
    assets,
  });
  const lines = editTargets([
    'exact-trust-v1:targets',
    `domain ${DOMAIN}`,
    `channel ${CHANNEL}`,
    `sequence ${seq}`,
    `issued_at ${issuedAt}`,
    `expires_at ${issuedAt + 3_600}`,
    `target ${TARGET}`,
    `commit ${'c'.repeat(40)}`,
    `manifest_sha256 ${sha256hex(manifest)}`,
    `manifest_bytes ${Buffer.byteLength(manifest)}`,
  ]);
  const targets = envelope(lines.join('\n'), [targetsKey]);
  const timestamp = envelope(
    [
      'exact-trust-v1:timestamp',
      `domain ${DOMAIN}`,
      `channel ${CHANNEL}`,
      `timestamp_seq ${tsSeq}`,
      `issued_at ${issuedAt}`,
      `expires_at ${issuedAt + 3_600}`,
      `targets_sequence ${seq}`,
      `targets_sha256 ${sha256hex(targets)}`,
    ].join('\n'),
    [tsKey],
  );
  return { root_chain: rootChain, timestamp, targets, manifest, blobs };
}

function bootstrapFor(extra = {}) {
  return {
    domain: DOMAIN,
    channel: CHANNEL,
    origin: 'https://updates.example/update.json',
    root_version: 1,
    root_text: ROOT1,
    targets_seq_floor: 0,
    time_floor: T0,
    target: TARGET,
    runtime_abi: 1,
    plan_format: 1,
    schema_version: 1,
    grants: [],
    linked_capabilities: [],
    ...extra,
  };
}

function tab(storage, tabId, extra = {}) {
  return createDeliveryClient({
    bootstrap: extra.bootstrap ?? bootstrapFor(),
    storage,
    lock: storage.lock,
    nowSec: () => NOW,
    tabId,
    ...extra,
  });
}

function stored(storage) {
  return JSON.parse(storage.getItem(storageKey(DOMAIN, CHANNEL)));
}

function edit(storage, change) {
  const st = stored(storage);
  change(st);
  storage.setItem(storageKey(DOMAIN, CHANNEL), JSON.stringify(st));
}

const dec = new TextDecoder();

// Boots the active release in a fresh tab through first pixel and the stability window.
async function bootHealthy(storage, tabId) {
  const t = tab(storage, tabId);
  await t.launch();
  await t.markFirstPixel(1_000);
  await t.markHealthy(31_000);
  await t.unpin();
}

test('web delivery standalone unit invariants: TUF grammar, attacker bundle.now, multi-tab lease, monotonic clock, and root reconciliation', async () => {
  // Strict TUF grammar refusals (NaN / invalid freshness / unsorted keys / trailing fields / CR).
  await expect(parseRoot('exact-trust-v1:root\r\n---\nsig ' + '0'.repeat(64) + ' ' + '0'.repeat(128))).rejects.toThrow(
    /CR is forbidden/,
  );
  await expect(parseRoot('exact-trust-v1:root\ndomain a\nchannel b\nversion NaN\n---\nsig ' + '0'.repeat(64) + ' ' + '0'.repeat(128))).rejects.toThrow(
    /invalid integer/,
  );
  // Signed-head root with timestamp_threshold 0 / timestamp_keys 0 is admitted by parser.
  const pubHex = 'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a';
  const kid = sha256hex(Buffer.from(pubHex, 'hex'));
  const signedHeadRoot = [
    'exact-trust-v1:root',
    'domain app.test',
    'channel prod',
    'version 1',
    'issued_at 1700000000',
    'expires_at 1800000000',
    'freshness signed-head:86400',
    'max_targets_validity 86400',
    'root_threshold 1',
    'root_keys 1',
    `${kid} ${pubHex}`,
    'targets_threshold 1',
    'targets_keys 1',
    `${kid} ${pubHex}`,
    'timestamp_threshold 0',
    'timestamp_keys 0',
    '---',
    `sig ${kid} ${'0'.repeat(128)}`,
  ].join('\n');
  const parsed = await parseRoot(signedHeadRoot);
  expect(parsed.freshness.kind).toBe('signed-head');
  expect(parsed.timestamp.keys.size).toBe(0);

  // Attacker-supplied bundle.now is unconditionally refused.
  const bootstrap = bootstrapFor({ root_text: signedHeadRoot, time_floor: 1700000000 });
  const storage = memoryStorage();
  const c = createDeliveryClient({ bootstrap, storage, lock: storage.lock, nowSec: () => 1700000100, nowMs: () => 100 });
  await expect(c.applySignedBundle({ now: 1700000100, targets: '', manifest: '' })).rejects.toThrow(
    /bundle\.now is forbidden/,
  );

  // Missing / zero host clock is loudly refused.
  const badClock = createDeliveryClient({ bootstrap, storage, lock: storage.lock, nowSec: () => 0 });
  await expect(badClock.applySignedBundle({ targets: '', manifest: '' })).rejects.toThrow(/host clock unavailable/);

  // Multi-tab boot lease: a secondary tab without lease gets boot_id === null and cannot bump abnormal count.
  await c.launch();
  edit(storage, (st) => {
    st.targetsSeqFloor = 2;
    st.active = { sequence: 2, manifest_sha256: 'a'.repeat(64) };
    st.lastBootId = 1;
    st.pending = { id: 1, owner: 'tab-1', activationEpoch: 0, stage: 'pre_first_pixel', firstPixelMs: null, crashed: false };
    st.releases = {
      ['a'.repeat(64)]: {
        target: 'web-static',
        runtime_abi: 1,
        plan_format: 1,
        grants: [],
        linked_capabilities: [],
        schema: { min_read: 1, max_read: 2, writes: 1 },
        assets: {},
      },
    };
  });
  const tab2 = createDeliveryClient({
    bootstrap,
    storage,
    lock: storage.lock,
    tabId: 'tab-2',
    hasBootLease: () => false,
    nowSec: () => 1700000100,
  });
  const l2 = await tab2.launch();
  expect(l2.kind).toBe('staged');
  expect(l2.boot_id).toBeNull();
  expect(stored(storage).abnormal).toBe(0);

  // Path traversal rejected on openAsset.
  await expect(tab2.openAsset('../secret')).rejects.toThrow(/path traversal/);

  // Embedded root upgrade reconciles stored rootVersion and floors on returning clients.
  const upgradedBoot = { ...bootstrap, root_version: 2, targets_seq_floor: 5, time_floor: 1700000500 };
  const upgraded = createDeliveryClient({ bootstrap: upgradedBoot, storage, lock: storage.lock, nowSec: () => 1700000600 });
  await upgraded.launch();
  const afterUpgrade = stored(storage);
  expect(afterUpgrade.rootVersion).toBe(2);
  expect(afterUpgrade.targetsSeqFloor).toBe(5);
  expect(afterUpgrade.timeFloor).toBe(1700000500);
});

test('the storage key encodes (domain, channel) unambiguously and refuses state of another owner', async () => {
  expect(storageKey('a:b', 'c')).not.toBe(storageKey('a', 'b:c'));
  const storage = memoryStorage();
  await tab(storage, 'tab-1').launch();
  edit(storage, (st) => {
    st.owner = ['app', 'test:prod'];
  });
  await expect(tab(storage, 'tab-1').launch()).rejects.toThrow(/belongs to another \(domain, channel\)/);
});

test('an equal targets sequence over an unpinned floor is a conflict; the same targets reapply', async () => {
  const storage = memoryStorage();
  const bootstrap = bootstrapFor({ targets_seq_floor: 3 });
  const t = tab(storage, 'tab-1', { bootstrap });
  await expect(t.applySignedBundle(makeRelease({ seq: 3 }))).rejects.toThrow(
    /conflicting metadata at equal sequence/,
  );
  const v4 = makeRelease({ seq: 4 });
  expect((await t.applySignedBundle(v4)).sequence).toBe(4);
  expect((await t.applySignedBundle(v4)).sequence).toBe(4);
  await expect(t.applySignedBundle(makeRelease({ seq: 4, payloads: { 'app.html': 'other' } }))).rejects.toThrow(
    /conflicting metadata at equal sequence/,
  );
});

test('targets and timestamp fields are read in their fixed order', async () => {
  const good = makeRelease({ seq: 2 });
  const payload = (env) => env.slice(0, env.indexOf('\n---\n'));
  const lines = payload(good.targets).split('\n');
  expect(parseTargets(lines.join('\n')).sequence).toBe(2);
  const withoutCommit = lines.filter((l) => !l.startsWith('commit '));
  expect(() => parseTargets(withoutCommit.join('\n'))).toThrow(/targets: expected field commit/);
  const swapped = [...lines];
  [swapped[6], swapped[7]] = [swapped[7], swapped[6]];
  expect(() => parseTargets(swapped.join('\n'))).toThrow(/targets: expected field target/);
  expect(() => parseTargets([...lines, 'extra x'].join('\n'))).toThrow(/unknown critical field/);
  const core = `core_sha256 ${'1'.repeat(64)}`;
  const qual = `qualification_sha256 ${'2'.repeat(64)}`;
  expect(parseTargets([...lines, core, qual].join('\n')).sequence).toBe(2);
  expect(() => parseTargets([...lines, qual, core].join('\n'))).toThrow(/misordered core_sha256/);
  const tsLines = payload(good.timestamp).split('\n');
  expect(parseTimestamp(tsLines.join('\n')).timestampSeq).toBe(2);
  expect(() => parseTimestamp([...tsLines, 'extra x'].join('\n'))).toThrow(/unexpected trailing field/);

  // A signed targets document without `commit` is refused through the client too.
  const storage = memoryStorage();
  const unsigned = makeRelease({ seq: 2, editTargets: (l) => l.filter((x) => !x.startsWith('commit ')) });
  await expect(tab(storage, 'tab-1').applySignedBundle(unsigned)).rejects.toThrow(/expected field commit/);
});

test('a manifest naming one blob digest with two lengths is refused', async () => {
  const storage = memoryStorage();
  const release = makeRelease({ seq: 2 });
  const manifest = JSON.parse(release.manifest);
  const [first] = Object.values(manifest.assets);
  manifest.assets['copy.html'] = { sha256: first.sha256, bytes: first.bytes + 1 };
  const manifestText = JSON.stringify(manifest);
  const twisted = makeRelease({
    seq: 2,
    editTargets: (l) =>
      l.map((x) =>
        x.startsWith('manifest_sha256 ')
          ? `manifest_sha256 ${sha256hex(manifestText)}`
          : x.startsWith('manifest_bytes ')
            ? `manifest_bytes ${Buffer.byteLength(manifestText)}`
            : x,
      ),
  });
  twisted.manifest = manifestText;
  await expect(tab(storage, 'tab-1').applySignedBundle(twisted)).rejects.toThrow(/with two lengths/);
});

test('a cached blob is verified again before its fetch is skipped', async () => {
  const storage = memoryStorage();
  const t = tab(storage, 'tab-1');
  const shared = '<h1>shared</h1>';
  await t.applySignedBundle(makeRelease({ seq: 2, payloads: { 'app.html': shared } }));
  const digest = sha256hex(Buffer.from(shared));
  edit(storage, (st) => {
    st.blobs[digest] = Buffer.from('<h1>tamper</h1>').toString('base64');
  });
  await t.applySignedBundle(makeRelease({ seq: 3, payloads: { 'app.html': shared, 'b.txt': 'v3' } }));
  const reader = tab(storage, 'tab-2');
  expect((await reader.launch()).sequence).toBe(3);
  expect(dec.decode(await reader.openAsset('app.html'))).toBe(shared);
});

test('release blobs are kept in CacheStorage, and a release whose cached blobs are gone is staged again', async () => {
  const storage = memoryStorage();
  const release = () => makeRelease({ seq: 2, payloads: { 'app.html': '<h1>v2</h1>' } });
  globalThis.caches = memoryCaches();
  try {
    const staged = await tab(storage, 'tab-0').applySignedBundle(release());
    expect(Object.values(stored(storage).blobs).map((blob) => blob.cached)).toEqual([11]);
    expect(globalThis.caches.size()).toBe(1);
    const reader = tab(storage, 'tab-1');
    expect((await reader.launch()).sequence).toBe(2);
    expect(dec.decode(await reader.openAsset('app.html'))).toBe('<h1>v2</h1>');
    globalThis.caches = memoryCaches();
    const evicted = await tab(storage, 'tab-2').launch();
    expect([evicted.kind, evicted.quarantined]).toEqual(['embedded', []]);
    expect(await tab(storage, 'tab-3').applySignedBundle(release())).toEqual(staged);
    const again = tab(storage, 'tab-4');
    expect((await again.launch()).sequence).toBe(2);
    expect(dec.decode(await again.openAsset('app.html'))).toBe('<h1>v2</h1>');
  } finally {
    delete globalThis.caches;
  }
});

test('a cache write that carries the clock past expiry is refused before the commit, and its blobs are removed', async () => {
  const storage = memoryStorage();
  let now = NOW;
  globalThis.caches = memoryCaches({
    put: () => {
      now = T0 + 2 + 3_600;
    },
  });
  try {
    const t = tab(storage, 'tab-1', { nowSec: () => now });
    await expect(t.applySignedBundle(makeRelease({ seq: 2 }))).rejects.toThrow(/metadata expired/);
    expect(now).toBe(T0 + 2 + 3_600);
    expect(stored(storage).active).toBeNull();
    expect(stored(storage).blobs).toEqual({});
    expect(globalThis.caches.urls()).toEqual([]);
    now = NOW;
    expect((await tab(storage, 'tab-2').launch()).kind).toBe('embedded');
  } finally {
    delete globalThis.caches;
  }
});

test('a cache that refuses to open leaves the blobs inline, and a release that fits still stages and launches', async () => {
  const storage = memoryStorage();
  let opens = 0;
  globalThis.caches = memoryCaches({
    open: () => {
      opens += 1;
      throw new DOMException('the cache is unavailable', 'SecurityError');
    },
  });
  try {
    const release = makeRelease({ seq: 2, payloads: { 'app.html': '<h1>v2</h1>', 'b.txt': 'b' } });
    expect((await tab(storage, 'tab-0').applySignedBundle(release)).sequence).toBe(2);
    expect(Object.values(stored(storage).blobs).sort()).toEqual(Object.values(release.blobs).sort());
    const reader = tab(storage, 'tab-1');
    expect((await reader.launch()).sequence).toBe(2);
    expect(dec.decode(await reader.openAsset('app.html'))).toBe('<h1>v2</h1>');
    expect((await tab(storage, 'tab-2').applySignedBundle(makeRelease({ seq: 3 }))).sequence).toBe(3);
    expect((await tab(storage, 'tab-3').launch()).sequence).toBe(3);
    expect(opens).toBeGreaterThan(0);
    expect(globalThis.caches.size()).toBe(0);
  } finally {
    delete globalThis.caches;
  }
});

test('a cache handle opened on probe is reused without reopening on writes, and expiry is rechecked after JSON serialization', async () => {
  const storage = memoryStorage();
  let opens = 0;
  globalThis.caches = memoryCaches({
    open: () => {
      opens += 1;
      if (opens > 1) throw new DOMException('second open refused', 'SecurityError');
    },
  });
  try {
    const client = tab(storage, 'tab-0');
    const staged = await client.applySignedBundle(makeRelease({ seq: 2 }));
    expect(staged.sequence).toBe(2);
    expect(opens).toBe(1);
    expect((await client.launch()).sequence).toBe(2);
    expect(dec.decode(await client.openAsset('app.html'))).toBe('<h1>v2</h1>');
  } finally {
    delete globalThis.caches;
  }

  // Advancing the clock during JSON.stringify before setItem refuses an expired commit.
  const storage2 = memoryStorage();
  let now = NOW;
  const origStringify = JSON.stringify;
  let activationSets = 0;
  const origSet = storage2.setItem;
  storage2.setItem = (k, v) => {
    if (origStringify && JSON.parse(v).active?.sequence === 2) activationSets += 1;
    return origSet(k, v);
  };
  JSON.stringify = (value, ...rest) => {
    if (value && typeof value === 'object' && value.active?.sequence === 2) {
      now = T0 + 2 + 3_600;
    }
    return origStringify(value, ...rest);
  };
  try {
    const client = tab(storage2, 'tab-1', { nowSec: () => now });
    await expect(client.applySignedBundle(makeRelease({ seq: 2 }))).rejects.toThrow(/metadata expired/);
    expect(activationSets).toBe(0);
    expect(stored(storage2).active).toBeNull();
    expect(stored(storage2).blobs).toEqual({});
  } finally {
    JSON.stringify = origStringify;
  }
});

test('a cache or state write that fails before the commit leaves no new blob in the cache', async () => {
  const release = makeRelease({ seq: 3, payloads: { 'app.html': '<h1>v3</h1>', 'b.txt': 'b3' } });
  for (const failing of ['put', 'setItem']) {
    const storage = memoryStorage();
    let fail = false;
    let puts = 0;
    // The second of the release's two blobs is refused, after the first is written.
    globalThis.caches = memoryCaches({
      put: () => {
        if (fail && failing === 'put' && ++puts === 2) throw new DOMException('full', 'QuotaExceededError');
      },
    });
    try {
      await tab(storage, 'tab-0').applySignedBundle(makeRelease({ seq: 2 }));
      const committed = blobUrls(makeRelease({ seq: 2 }));
      expect(globalThis.caches.urls()).toEqual(committed);
      const setItem = storage.setItem;
      storage.setItem = (k, v) => {
        if (fail && failing === 'setItem' && JSON.parse(v).active?.sequence === 3) {
          throw new DOMException('full', 'QuotaExceededError');
        }
        setItem(k, v);
      };
      fail = true;
      await expect(tab(storage, 'tab-1').applySignedBundle(release)).rejects.toThrow(/full/);
      expect([failing, puts]).toEqual([failing, failing === 'put' ? 2 : 0]);
      expect([failing, stored(storage).active.sequence]).toEqual([failing, 2]);
      expect([failing, globalThis.caches.urls()]).toEqual([failing, committed]);
      fail = false;
      expect((await tab(storage, 'tab-2').applySignedBundle(release)).sequence).toBe(3);
    } finally {
      delete globalThis.caches;
    }
  }
});

test('a sweep that fails after the commit does not fail the activation, and the next save sweeps', async () => {
  const storage = memoryStorage();
  let keysFail = true;
  globalThis.caches = memoryCaches({
    keys: () => {
      if (keysFail) throw new DOMException('the cache is unavailable', 'UnknownError');
    },
  });
  try {
    const orphan = `${BLOB_URL}${'0'.repeat(64)}`;
    await (await globalThis.caches.open(`exact.delivery.blobs.v2:${JSON.stringify([DOMAIN, CHANNEL])}`)).put(
      orphan,
      new Response('orphan'),
    );
    const release = makeRelease({ seq: 2 });
    expect(await tab(storage, 'tab-0').applySignedBundle(release)).toEqual({
      sequence: 2,
      manifest_sha256: stored(storage).active.manifest_sha256,
    });
    expect(globalThis.caches.urls()).toEqual([orphan, ...blobUrls(release)].sort());
    keysFail = false;
    const reader = tab(storage, 'tab-1');
    expect((await reader.launch()).sequence).toBe(2);
    expect(dec.decode(await reader.openAsset('app.html'))).toBe('<h1>v2</h1>');
    expect(globalThis.caches.urls()).toEqual(blobUrls(release));
  } finally {
    delete globalThis.caches;
  }
});

test('activation re-checks every signed expiry and the time floor on a fresh clock', async () => {
  for (const [later, refusal] of [
    [NOW + 3_000, /metadata expired/],
    [T0 - 1_000, /clock rolled back/],
  ]) {
    const storage = memoryStorage();
    let calls = 0;
    const t = tab(storage, 'tab-1', { nowSec: () => (calls++ === 0 ? NOW : later) });
    await expect(t.applySignedBundle(makeRelease({ seq: 2 }))).rejects.toThrow(refusal);
    expect(stored(storage).active).toBeNull();
  }
});

test('metadata that expires while the recovery is verified is refused, and the previous release stays active', async () => {
  const storage = memoryStorage();
  await tab(storage, 'tab-u').applySignedBundle(makeRelease({ seq: 2 }));
  await bootHealthy(storage, 'tab-2');
  const before = stored(storage);
  const recovery = before.releases[before.active.manifest_sha256];
  let now = NOW;
  const t = tab(storage, 'tab-u', { hasBootLease: () => false, nowSec: () => now });
  // The clock passes the candidate's expiry when the recovery's manifest is hashed.
  const subtle = crypto.subtle;
  const digest = subtle.digest;
  subtle.digest = function (alg, data) {
    if (dec.decode(data) === recovery) now = T0 + 3 + 3_600;
    return digest.call(subtle, alg, data);
  };
  try {
    await expect(t.applySignedBundle(makeRelease({ seq: 3 }))).rejects.toThrow(/targets: metadata expired/);
  } finally {
    delete subtle.digest;
  }
  expect(now).toBe(T0 + 3 + 3_600);
  const after = stored(storage);
  expect(after.active).toEqual(before.active);
  expect(after.stable).toBe(true);
  expect(after.fallback).toEqual(before.fallback);
});

test('the manifest text verified is the text persisted, whatever the bundle holds after a blob fetch', async () => {
  const storage = memoryStorage();
  const bundle = makeRelease({ seq: 2 });
  const verified = bundle.manifest;
  const blobs = bundle.blobs;
  delete bundle.blobs;
  const t = tab(storage, 'tab-1', {
    blobFetcher: async (url) => {
      bundle.manifest = makeRelease({ seq: 2, payloads: { 'app.html': '<h1>other</h1>' } }).manifest;
      return new Uint8Array(Buffer.from(blobs[url.split('/').pop()], 'base64'));
    },
  });
  const result = await t.applySignedBundle(bundle, { blobsBaseUrl: 'https://cdn.example/blobs/' });
  expect(bundle.manifest).not.toBe(verified);
  expect(stored(storage).releases[result.manifest_sha256]).toBe(verified);
  expect(result.manifest_sha256).toBe(sha256hex(verified));
});

test('a malformed manifest that throws on String() conversion still advances the rollback floor', async () => {
  const storage = memoryStorage();
  const t = tab(storage, 'tab-1');
  const v2 = makeRelease({ seq: 2 });
  await t.applySignedBundle(v2);
  const before = stored(storage);
  expect(before.active.sequence).toBe(2);

  const bad4 = makeRelease({ seq: 4 });
  bad4.manifest = Object.create(null);
  await expect(t.applySignedBundle(bad4)).rejects.toThrow();

  const afterBad = stored(storage);
  expect(afterBad.active).toEqual(before.active);
  expect(afterBad.targetsSeqFloor).toBe(4);

  const v3 = makeRelease({ seq: 3 });
  await expect(t.applySignedBundle(v3)).rejects.toThrow(/rollback refused/);
  expect(stored(storage).active).toEqual(before.active);
});

test('a tab verified under a root another tab rotated away from cannot activate', async () => {
  const storage = memoryStorage();
  let entered;
  const fetching = new Promise((resolve) => {
    entered = resolve;
  });
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  const v2 = makeRelease({ seq: 2 });
  const inline = v2.blobs;
  const tabA = tab(storage, 'tab-a', {
    blobFetcher: async (url) => {
      entered();
      await gate;
      return Buffer.from(inline[url.split('/').pop()], 'base64');
    },
  });
  const staging = tabA.applySignedBundle({ ...v2, blobs: undefined }, { blobsBaseUrl: 'https://cdn.example/blobs/' });
  await fetching;
  // Root 2 revokes targets key K1; tab B's own update fails after the rotation persists.
  const root2 = makeRoot({ version: 2, targets: [K2], signers: [R1] });
  const tabB = tab(storage, 'tab-b');
  await expect(tabB.applySignedBundle(makeRelease({ seq: 3, rootChain: [root2] }))).rejects.toThrow(
    /signature threshold not met/,
  );
  expect(stored(storage).rootVersion).toBe(2);
  release();
  await expect(staging).rejects.toThrow(/trust root changed during verification/);
  expect(stored(storage).active).toBeNull();
});

test('a tab cannot overwrite the root another tab commits between its read and its write', async () => {
  const storage = memoryStorage();
  const v2 = makeRelease({ seq: 2 });
  // Root 2 revokes targets key K1.
  const root2 = makeRoot({ version: 2, targets: [K2], signers: [R1] });
  const tabB = tab(storage, 'tab-b');
  let interleave = null;
  let rotation = null;
  // Tab A reads through this view. An armed read returns the state as it was, then lets tab B
  // run its root-2 rotation until it commits or waits for the lock.
  const viewA = {
    async getItem(k) {
      const value = storage.getItem(k);
      const run = interleave;
      interleave = null;
      if (run) await run();
      return value;
    },
    setItem: (k, v) => storage.setItem(k, v),
  };
  const tabA = tab(viewA, 'tab-a', {
    lock: storage.lock,
    blobFetcher: async (url) => {
      // The next read is tab A's activation read.
      interleave = async () => {
        rotation = tabB.applySignedBundle(makeRelease({ seq: 3, rootChain: [root2] })).catch((err) => err);
        await Promise.race([rotation, storage.lock.queued()]);
      };
      return Buffer.from(v2.blobs[url.split('/').pop()], 'base64');
    },
  });
  const staged = await tabA.applySignedBundle({ ...v2, blobs: undefined }, { blobsBaseUrl: 'https://cdn.example/blobs/' });
  expect(staged.sequence).toBe(2);
  expect((await rotation).message).toMatch(/signature threshold not met/);
  const final = stored(storage);
  expect(final.rootVersion).toBe(2);
  expect(final.rootText).toBe(root2);
  await expect(tab(storage, 'tab-c').applySignedBundle(makeRelease({ seq: 4 }))).rejects.toThrow(
    /signature threshold not met/,
  );
});

test("an old tab's stability timer cannot certify a release it never booted", async () => {
  const storage = memoryStorage();
  await tab(storage, 'tab-1').applySignedBundle(makeRelease({ seq: 2 }));
  const old = tab(storage, 'tab-1');
  const launched = await old.launch();
  expect(launched.sequence).toBe(2);
  expect(launched.activationEpoch).toBe(1);
  expect(await old.markFirstPixel(1_000)).toBe(true);
  await tab(storage, 'tab-2', { hasBootLease: () => false }).applySignedBundle(makeRelease({ seq: 3 }));
  expect(await old.markHealthy(31_000)).toBe(false);
  expect(await old.markAbnormalExit(1_500)).toBe(false);
  const final = stored(storage);
  expect(final.active.sequence).toBe(3);
  expect(final.stable).toBe(false);
  expect(final.abnormal).toBe(0);
  expect(final.activationEpoch).toBe(2);
  expect(final.pending).toBeNull();
});

function fakeWindow() {
  const listeners = new Map();
  return {
    addEventListener(type, fn) {
      listeners.set(type, [...(listeners.get(type) ?? []), fn]);
    },
    fire(type, extra = {}) {
      return Promise.all((listeners.get(type) ?? []).map((fn) => fn({ type, ...extra })));
    },
  };
}

test('a page hidden after crash evidence leaves the attempt open, and the next launch counts it', async () => {
  const storage = memoryStorage();
  await tab(storage, 'tab-0').applySignedBundle(makeRelease({ seq: 2 }));
  const first = tab(storage, 'tab-1');
  expect((await first.launch()).sequence).toBe(2);
  await first.markFirstPixel(100);
  await first.markAbnormalExit(200);
  expect(await first.markCleanExit()).toBe(false);

  const second = tab(storage, 'tab-2');
  expect((await second.launch()).sequence).toBe(2);
  const win = fakeWindow();
  const boot = delivery.watchBoot(second, win, { onError: () => {} });
  // The window's events read the page's own clock, so first pixel is marked on it too.
  await second.markFirstPixel();
  await win.fire('error');
  await win.fire('pagehide');
  expect(stored(storage).pending.crashed).toBe(true);
  expect(stored(storage).pins['tab-2']).toBeUndefined();
  expect(typeof boot.firstPixel).toBe('function');

  const third = tab(storage, 'tab-3');
  const recovered = await third.launch();
  expect(recovered.kind).toBe('embedded');
  expect(recovered.quarantined.length).toBe(1);

  // Before first pixel a hidden page is no clean exit either.
  await tab(storage, 'tab-0').applySignedBundle(makeRelease({ seq: 4 }));
  const early = tab(storage, 'tab-4');
  await early.launch();
  expect(await early.markCleanExit()).toBe(false);
  expect(stored(storage).pending.stage).toBe('pre_first_pixel');
});

test('blob collection keeps the release a live tab renders until its pin is released or its session ends', async () => {
  const storage = memoryStorage();
  const live = new Set(['tab-u', 'tab-live', 'tab-old']);
  const open = (tabId, extra = {}) => tab(storage, tabId, { liveTabs: async () => live, ...extra });
  const updater = open('tab-u', { hasBootLease: () => false });
  await updater.applySignedBundle(makeRelease({ seq: 2 }));
  const reader = open('tab-live');
  expect((await reader.launch()).sequence).toBe(2);
  await updater.applySignedBundle(makeRelease({ seq: 3 }));
  await updater.applySignedBundle(makeRelease({ seq: 4 }));
  expect(dec.decode(await reader.openAsset('app.html'))).toBe('<h1>v2</h1>');
  const v2Digest = sha256hex(Buffer.from('<h1>v2</h1>'));
  await reader.unpin();
  await updater.applySignedBundle(makeRelease({ seq: 5 }));
  expect(stored(storage).blobs[v2Digest]).toBeUndefined();

  // A pin holds for as long as its tab's session is open, however old it is.
  const old = open('tab-old');
  expect((await old.launch()).sequence).toBe(5);
  edit(storage, (st) => {
    st.pins['tab-old'].at = NOW - 30 * 86_400;
  });
  await updater.applySignedBundle(makeRelease({ seq: 6 }));
  await updater.applySignedBundle(makeRelease({ seq: 7 }));
  expect(dec.decode(await old.openAsset('app.html'))).toBe('<h1>v5</h1>');

  // A tab whose session ended without unpinning holds nothing.
  live.delete('tab-old');
  await updater.applySignedBundle(makeRelease({ seq: 8 }));
  expect(stored(storage).pins['tab-old']).toBeUndefined();
  expect(stored(storage).blobs[sha256hex(Buffer.from('<h1>v5</h1>'))]).toBeUndefined();
});

test('a page kept in the back-forward cache keeps its pin through another tab\'s collection', async () => {
  const storage = memoryStorage();
  const live = async () => new Set(['tab-u', 'tab-cached']);
  const updater = tab(storage, 'tab-u', { hasBootLease: () => false, liveTabs: live });
  await updater.applySignedBundle(makeRelease({ seq: 2, payloads: { 'app.html': '<h1>v2</h1>', 'lazy.js': 'v2 lazy' } }));
  const cached = tab(storage, 'tab-cached', { liveTabs: live });
  expect((await cached.launch()).sequence).toBe(2);
  const win = fakeWindow();
  delivery.watchBoot(cached, win, { onError: (err) => { throw err; } });
  await win.fire('pagehide', { persisted: true });
  expect(stored(storage).pins['tab-cached'].manifest_sha256).toBe(cached.status().manifest_sha256);
  await updater.applySignedBundle(makeRelease({ seq: 3 }));
  await updater.applySignedBundle(makeRelease({ seq: 4 }));
  await win.fire('pageshow', { persisted: true });
  expect(dec.decode(await cached.openAsset('lazy.js'))).toBe('v2 lazy');

  // A page that is discarded releases its pin.
  await win.fire('pagehide', { persisted: false });
  expect(stored(storage).pins['tab-cached']).toBeUndefined();
});

test('the timestamp floor resets only when the timestamp keys share none with its epoch', async () => {
  // A binary upgrade whose embedded root keeps the timestamp key keeps the floor.
  const storage = memoryStorage();
  await tab(storage, 'tab-1').applySignedBundle(makeRelease({ seq: 2, tsSeq: 5 }));
  expect(stored(storage).timestampFloorKeys).toEqual([S1.kid]);
  const root2 = makeRoot({ version: 2, timestamp: [S1, S3], signers: [R1] });
  await tab(storage, 'tab-1', { bootstrap: bootstrapFor({ root_version: 2, root_text: root2 }) }).launch();
  const upgraded = stored(storage);
  expect(upgraded.rootVersion).toBe(2);
  expect(upgraded.timestampSeqFloor).toBe(5);
  expect(upgraded.timestampFloorKeys).toEqual([S1.kid, S3.kid].sort());

  // An online rotation to a disjoint timestamp key starts a fresh epoch.
  const disjoint = memoryStorage();
  await tab(disjoint, 'tab-1').applySignedBundle(makeRelease({ seq: 2, tsSeq: 5 }));
  const rootS2 = makeRoot({ version: 2, timestamp: [S2], signers: [R1] });
  const fresh = makeRelease({ seq: 3, tsSeq: 1, tsKey: S2, rootChain: [rootS2] });
  expect((await tab(disjoint, 'tab-1').applySignedBundle(fresh)).sequence).toBe(3);
  expect(stored(disjoint).timestampSeqFloor).toBe(1);
  expect(stored(disjoint).timestampFloorKeys).toEqual([S2.kid]);

  // A binary upgrade to a root whose timestamp keys are disjoint starts a fresh epoch too.
  const upgradedDisjoint = memoryStorage();
  await tab(upgradedDisjoint, 'tab-1').applySignedBundle(makeRelease({ seq: 2, tsSeq: 5 }));
  const bootS2 = bootstrapFor({ root_version: 2, root_text: makeRoot({ version: 2, timestamp: [S2], signers: [R1] }) });
  const afterUpgrade = tab(upgradedDisjoint, 'tab-1', { bootstrap: bootS2 });
  await afterUpgrade.launch();
  expect(stored(upgradedDisjoint).timestampFloorKeys).toEqual([S1.kid]);
  const restart = makeRelease({ seq: 3, tsSeq: 1, tsKey: S2 });
  expect((await afterUpgrade.applySignedBundle(restart)).sequence).toBe(3);
  expect(stored(upgradedDisjoint).timestampSeqFloor).toBe(1);
  expect(stored(upgradedDisjoint).timestampFloorKeys).toEqual([S2.kid]);

  // An online rotation that keeps a timestamp key keeps the floor.
  const shared = memoryStorage();
  await tab(shared, 'tab-1').applySignedBundle(makeRelease({ seq: 2, tsSeq: 5 }));
  const rootS13 = makeRoot({ version: 2, timestamp: [S1, S3], signers: [R1] });
  const replay = makeRelease({ seq: 3, tsSeq: 3, tsKey: S3, rootChain: [rootS13] });
  await expect(tab(shared, 'tab-1').applySignedBundle(replay)).rejects.toThrow(/timestamp: rollback refused/);
  expect(stored(shared).timestampFloorKeys).toEqual([S1.kid, S3.kid].sort());
});

test('a schema migration needs a recovery that reads both schemas, and demotion checks the persisted schema', async () => {
  const storage = memoryStorage();
  const t = tab(storage, 'tab-u', { hasBootLease: () => false });
  await t.applySignedBundle(makeRelease({ seq: 2 }));
  await bootHealthy(storage, 'tab-2');
  const migrate = { min_read: 1, max_read: 2, writes: 2 };
  await expect(t.applySignedBundle(makeRelease({ seq: 3, schema: migrate }))).rejects.toThrow(
    /install intact recovery that reads the current and migrated state/,
  );
  await t.applySignedBundle(makeRelease({ seq: 4, schema: { min_read: 1, max_read: 2, writes: 1 } }));
  await bootHealthy(storage, 'tab-4');
  await t.applySignedBundle(makeRelease({ seq: 5, schema: migrate }));
  expect(stored(storage).fallback.sequence).toBe(4);
  const running = tab(storage, 'tab-5');
  expect((await running.launch()).sequence).toBe(5);
  expect(stored(storage).persistedSchema).toBe(2);
  await running.markFirstPixel(100);
  expect((await running.reportUnhealthy('bad', 200)).sequence).toBe(4);

  // With no recovery that reads schema 2, demotion refuses and changes nothing.
  await t.applySignedBundle(makeRelease({ seq: 6, schema: { min_read: 2, max_read: 2, writes: 2 } }));
  edit(storage, (st) => {
    st.fallback = null;
  });
  const stuck = tab(storage, 'tab-6');
  expect((await stuck.launch()).sequence).toBe(6);
  await stuck.markFirstPixel(100);
  await expect(stuck.reportUnhealthy('bad', 200)).rejects.toThrow(/recovery cannot read on-disk state/);
  expect(stored(storage).active.sequence).toBe(6);
});

test('a recovery is verified by digest and length before a migration commits and before demotion', async () => {
  const storage = memoryStorage();
  const t = tab(storage, 'tab-u', { hasBootLease: () => false });
  const keep = { min_read: 1, max_read: 2, writes: 1 };
  const migrate = { min_read: 1, max_read: 2, writes: 2 };
  // Replaces a release's blob with other bytes of the same length.
  const corrupt = (seq) =>
    edit(storage, (st) => {
      const digest = sha256hex(Buffer.from(`<h1>v${seq}</h1>`));
      expect(st.blobs[digest]).toBeDefined();
      st.blobs[digest] = Buffer.from(`<h1>x${seq}</h1>`).toString('base64');
    });

  // Staging: the stable release a migration would fall back to is corrupt.
  await t.applySignedBundle(makeRelease({ seq: 2, schema: keep }));
  await bootHealthy(storage, 'tab-2');
  corrupt(2);
  await expect(t.applySignedBundle(makeRelease({ seq: 3, schema: migrate }))).rejects.toThrow(
    /install intact recovery that reads the current and migrated state/,
  );

  // Launch: the recovery chosen at staging is corrupted before the launch that migrates.
  await t.applySignedBundle(makeRelease({ seq: 4, schema: keep }));
  await bootHealthy(storage, 'tab-4');
  await t.applySignedBundle(makeRelease({ seq: 5, schema: migrate }));
  expect(stored(storage).fallback.sequence).toBe(4);
  corrupt(4);
  expect((await tab(storage, 'tab-5').launch()).kind).toBe('embedded');
  expect(stored(storage).persistedSchema).toBe(1);

  // Demotion: once the state is migrated, a corrupt recovery is not demoted to.
  await t.applySignedBundle(makeRelease({ seq: 6, schema: keep }));
  await bootHealthy(storage, 'tab-6');
  await t.applySignedBundle(makeRelease({ seq: 7, schema: migrate }));
  const running = tab(storage, 'tab-7');
  expect((await running.launch()).sequence).toBe(7);
  expect(stored(storage).persistedSchema).toBe(2);
  await running.markFirstPixel(100);
  corrupt(6);
  await expect(running.reportUnhealthy('bad', 200)).rejects.toThrow(/recovery cannot read on-disk state/);
  expect(stored(storage).active.sequence).toBe(7);
});

// The body yields decoded bytes, as `fetch` delivers them after any content decoding.
function streamResponse(chunks, contentLength = null, contentEncoding = null) {
  const body = new ReadableStream({
    start(controller) {
      for (const c of chunks) controller.enqueue(new Uint8Array(c));
      controller.close();
    },
  });
  const headers = new Headers();
  if (contentLength !== null) headers.set('content-length', String(contentLength));
  if (contentEncoding !== null) headers.set('content-encoding', contentEncoding);
  return new Response(body, { status: 200, headers });
}

test('a blob body is read into one buffer of its signed length', async () => {
  const saved = globalThis.fetch;
  try {
    const serve = (chunks, length) => {
      globalThis.fetch = async () => streamResponse(chunks, length);
    };
    serve([[1, 2], [3, 4]]);
    expect([...(await delivery.fetchBoundedBytes('https://cdn.example/b', 4, { exact: true }))]).toEqual([1, 2, 3, 4]);
    serve([[1, 2], [3, 4, 5]]);
    await expect(delivery.fetchBoundedBytes('https://cdn.example/b', 4, { exact: true })).rejects.toThrow(/exceeded 4 bytes/);
    serve([[1, 2], [3]]);
    await expect(delivery.fetchBoundedBytes('https://cdn.example/b', 4, { exact: true })).rejects.toThrow(/shorter than the signed length/);
    serve([[1, 2, 3]], 3);
    await expect(delivery.fetchBoundedBytes('https://cdn.example/b', 4, { exact: true })).rejects.toThrow(/disagrees with the signed length/);
    serve([[7, 8, 9]]);
    expect([...(await delivery.fetchBoundedBytes('https://cdn.example/m.json', 1024))]).toEqual([7, 8, 9]);
    await expect(delivery.fetchBoundedBytes('http://cdn.example/b', 4)).rejects.toThrow(/must use HTTPS/);
  } finally {
    globalThis.fetch = saved;
  }
});

test('a content-encoded body is bounded by its decoded bytes, not its wire length', async () => {
  const saved = globalThis.fetch;
  try {
    const serve = (chunks, length, encoding) => {
      globalThis.fetch = async () => streamResponse(chunks, length, encoding);
    };
    const decoded = [...Array(10).keys()];
    // gzip on the wire: 4 bytes declared, 10 decoded.
    serve([decoded.slice(0, 6), decoded.slice(6)], 4, 'gzip');
    expect([...(await delivery.fetchBoundedBytes('https://cdn.example/m.json', 1024))]).toEqual(decoded);
    serve([decoded], 4, 'gzip');
    expect([...(await delivery.fetchBoundedBytes('https://cdn.example/b', 10, { exact: true }))]).toEqual(decoded);
    serve([decoded], 4, 'gzip');
    await expect(delivery.fetchBoundedBytes('https://cdn.example/m.json', 8)).rejects.toThrow(/exceeded 8 bytes/);
    serve([decoded], 4, 'gzip');
    await expect(delivery.fetchBoundedBytes('https://cdn.example/b', 9, { exact: true })).rejects.toThrow(/exceeded 9 bytes/);
    // Without an encoding the declared length still refuses early.
    serve([decoded], 4, 'identity');
    await expect(delivery.fetchBoundedBytes('https://cdn.example/b', 10, { exact: true })).rejects.toThrow(/disagrees with the signed length/);
  } finally {
    globalThis.fetch = saved;
  }
});

test('a cross-origin body that hides its encoding is bounded by its decoded bytes alone', async () => {
  const saved = globalThis.fetch;
  try {
    // `Content-Length` counts 4 compressed bytes; `Content-Encoding` is not exposed.
    const serve = (chunks, type = 'cors') => {
      globalThis.fetch = async () => {
        const resp = streamResponse(chunks, 4);
        Object.defineProperty(resp, 'type', { value: type });
        return resp;
      };
    };
    const decoded = [...Array(10).keys()];
    serve([decoded.slice(0, 6), decoded.slice(6)]);
    expect([...(await delivery.fetchBoundedBytes('https://cdn.example/b', 10, { exact: true }))]).toEqual(decoded);
    serve([decoded.slice(0, 9)]);
    await expect(delivery.fetchBoundedBytes('https://cdn.example/b', 10, { exact: true })).rejects.toThrow(/shorter than the signed length/);
    serve([decoded, [10]]);
    await expect(delivery.fetchBoundedBytes('https://cdn.example/b', 10, { exact: true })).rejects.toThrow(/exceeded 10 bytes/);
    // A same-origin response shows its encoding, so the declared length refuses early.
    serve([decoded], 'basic');
    await expect(delivery.fetchBoundedBytes('https://cdn.example/b', 10, { exact: true })).rejects.toThrow(/disagrees with the signed length/);
  } finally {
    globalThis.fetch = saved;
  }
});

test('the page boot runs its embedded build, arms no staged attempt, and reports a failed update', async () => {
  const storage = memoryStorage();
  await tab(storage, 'tab-0').applySignedBundle(makeRelease({ seq: 2 }));
  const saved = { fetch: globalThis.fetch, window: globalThis.window, raf: globalThis.requestAnimationFrame };
  const errors = [];
  try {
    globalThis.window = { localStorage: storage, addEventListener() {} };
    globalThis.requestAnimationFrame = (cb) => cb();
    globalThis.fetch = async (url) => {
      if (url === './delivery.json') return { ok: true, json: async () => bootstrapFor() };
      return { ok: false, status: 503, headers: new Headers() };
    };
    const handle = await delivery.bootBrowserDelivery(
      { getAttribute: () => './delivery.json' },
      { onUpdateError: (err) => errors.push(err), lock: storage.lock },
    );
    await handle.checked;
    expect(handle.launched.kind).toBe('embedded');
    expect(handle.launched.boot_id).toBeNull();
    expect(handle.launched.selected.sequence).toBe(2);
    expect(stored(storage).pending).toBeNull();
    expect(errors.map((e) => e.message)).toEqual(['delivery fetch failed (503)']);
    expect(handle.status().update).toEqual({ state: 'failed', result: null, error: 'delivery fetch failed (503)' });
  } finally {
    globalThis.fetch = saved.fetch;
    globalThis.window = saved.window;
    globalThis.requestAnimationFrame = saved.raf;
  }
});

test('a page whose migrated release lost its cached blobs fetches it from the origin again and launches it', async () => {
  const storage = memoryStorage();
  const saved = {
    fetch: globalThis.fetch,
    window: globalThis.window,
    raf: globalThis.requestAnimationFrame,
    now: Date.now,
  };
  globalThis.caches = memoryCaches();
  try {
    const t = tab(storage, 'tab-u', { hasBootLease: () => false });
    await t.applySignedBundle(makeRelease({ seq: 4, schema: { min_read: 1, max_read: 2, writes: 1 } }));
    await bootHealthy(storage, 'tab-4');
    const release = makeRelease({ seq: 5, schema: { min_read: 1, max_read: 2, writes: 2 } });
    await t.applySignedBundle(release);
    expect((await tab(storage, 'tab-5').launch()).sequence).toBe(5);
    expect([stored(storage).persistedSchema, stored(storage).fallback.sequence]).toEqual([2, 4]);
    expect(Object.values(stored(storage).blobs).filter((blob) => blob.cached === undefined)).toEqual([]);
    // The browser drops the origin's CacheStorage: neither release is intact, and the embedded
    // build cannot read the migrated state.
    globalThis.caches = memoryCaches();
    await expect(tab(storage, 'tab-6').launch({ renders: false })).rejects.toThrow(/lost its cached blobs/);
    expect(stored(storage).active.sequence).toBe(5);

    const { blobs, ...metadata } = release;
    const fetched = [];
    globalThis.window = { localStorage: storage, addEventListener() {} };
    globalThis.requestAnimationFrame = () => {};
    Date.now = () => NOW * 1_000;
    globalThis.fetch = async (url) => {
      fetched.push(url);
      if (url === './delivery.json') return { ok: true, json: async () => bootstrapFor() };
      if (url === 'https://updates.example/update.json') return new Response(JSON.stringify(metadata));
      const digest = url.slice('https://updates.example/blobs/'.length);
      if (blobs[digest]) return new Response(Buffer.from(blobs[digest], 'base64'));
      return new Response('', { status: 404 });
    };
    const handle = await delivery.bootBrowserDelivery(
      { getAttribute: () => './delivery.json' },
      { lock: storage.lock },
    );
    expect([handle.launched.kind, handle.launched.selected.sequence]).toEqual(['embedded', 5]);
    expect(fetched.sort()).toEqual(
      ['./delivery.json', 'https://updates.example/update.json', ...Object.keys(blobs).map((d) => `https://updates.example/blobs/${d}`)].sort(),
    );
    Date.now = saved.now;
    const reader = tab(storage, 'tab-7');
    expect((await reader.launch()).sequence).toBe(5);
    expect(dec.decode(await reader.openAsset('app.html'))).toBe('<h1>v5</h1>');
  } finally {
    globalThis.fetch = saved.fetch;
    globalThis.window = saved.window;
    globalThis.requestAnimationFrame = saved.raf;
    Date.now = saved.now;
    delete globalThis.caches;
  }
});

test('web delivery cross-language Rust-signed vectors, persistent trust floors, forged Ed25519 refusal, and crash rollback', async () => {
  if (!vectorsPath) {
    // Standalone bun test runs the self-contained tests above; cross-language Rust vectors run via cargo test -p exact-static-web --test delivery.
    return;
  }
  const vectors = JSON.parse(fs.readFileSync(vectorsPath, 'utf8'));
  const { createDeliveryClient: createBuilt, storageKey: builtKey } = await import(vectors.modulePath);
  const storage = memoryStorage();
  const hostNow = () => vectors.nowSec;
  const open = (tabId) => createBuilt({ bootstrap: vectors.bootstrap, storage, lock: storage.lock, nowSec: hostNow, tabId });

  // 1. First launch runs embedded release and refuses genuine forged Ed25519 signature (key_id intact, 1 signature nibble flipped).
  const c1 = open('tab-1');
  const l1 = await c1.launch();
  expect(l1.kind).toBe('embedded');
  expect(dec.decode(await c1.openAsset('app.html', { 'app.html': new TextEncoder().encode('<h1>v1</h1>') }))).toBe(
    '<h1>v1</h1>',
  );

  await expect(c1.applySignedBundle(vectors.forged)).rejects.toThrow(/signature threshold not met/);

  // Fetch & verify real signed v2 over loopback HTTP.
  const staged2 = await c1.checkAndStageUpdate(vectors.v2Url);
  expect(staged2.sequence).toBe(2);

  // 2. Reload into staged v2 -> verify asset -> refuse non-monotonic & premature markHealthy -> mark healthy (>= 30s).
  const c2 = open('tab-2');
  const l2 = await c2.launch();
  expect(l2.kind).toBe('staged');
  expect(l2.sequence).toBe(2);
  expect(dec.decode(await c2.openAsset('app.html'))).toBe('<h1>web-v2</h1>');

  await c2.markFirstPixel(1_000);
  await expect(c2.markHealthy(500)).rejects.toThrow(/non-monotonic/);
  await expect(c2.markHealthy(5_000)).rejects.toThrow(/stability window/);
  await c2.markHealthy(31_000);

  // W1 seeded refusal: downgraded sequence floor refused; badBlob at sequence 4 persists floor 4 before blob refusal!
  await expect(c2.applySignedBundle(vectors.downgrade)).rejects.toThrow(/rollback refused/);
  await expect(c2.applySignedBundle(vectors.badBlob)).rejects.toThrow(/blob (length|SHA-256) mismatch/);
  // Because sequence 4's authenticated trust floor was persisted BEFORE blob check, sequence 3 MUST NOW BE REFUSED!
  await expect(c2.applySignedBundle(vectors.v3Stale)).rejects.toThrow(/rollback refused/);

  // Stage real signed v5 over loopback HTTP; the v2 tab then closes.
  const staged5 = await c2.checkAndStageUpdate(vectors.v5Url);
  expect(staged5.sequence).toBe(5);
  await c2.unpin();

  // 3. Simulate two crashes on v5 before healthy -> third launch automatically rolls back to stable v2!
  for (let i = 0; i < 2; i++) {
    const crashRun = open(`tab-crash-${i}`);
    const launch = await crashRun.launch();
    expect(launch.sequence).toBe(5);
    await crashRun.markFirstPixel(100);
    await crashRun.markAbnormalExit(200);
    expect(await crashRun.markCleanExit()).toBe(false);
    await crashRun.unpin();
  }

  const recovered = open('tab-3');
  const recLaunch = await recovered.launch();
  expect(recLaunch.kind).toBe('staged');
  expect(recLaunch.sequence).toBe(2);
  expect(recLaunch.stable).toBe(true);
  expect(recLaunch.quarantined.length).toBe(1);
  expect(dec.decode(await recovered.openAsset('app.html'))).toBe('<h1>web-v2</h1>');

  // 4. Explicit reportUnhealthy inside stability window rolls back immediately to embedded & updates active state.
  await recovered.markFirstPixel(2_000);
  const demoted = await recovered.reportUnhealthy('web-render-fault', 3_000);
  expect(demoted.kind).toBe('embedded');
  // Base64 storage check: no live tab pins a release, so collection removed every blob.
  const storedAfter = JSON.parse(storage.getItem(builtKey(vectors.bootstrap.domain, vectors.bootstrap.channel)));
  expect(Object.keys(storedAfter.blobs).length).toBe(0);
});

test('openAsset refuses inherited Object.prototype names in both embedded and staged modes', async () => {
  const storage = memoryStorage();
  const embedded = tab(storage, 'tab-proto-emb');
  await embedded.launch();
  for (const name of ['toString', 'constructor', 'valueOf']) {
    await expect(embedded.openAsset(name, {})).rejects.toThrow(`missing embedded asset ${name}`);
  }
  await tab(storage, 'tab-proto-stage').applySignedBundle(
    makeRelease({ seq: 2, payloads: { 'app.html': '<h1>ok</h1>' } }),
  );
  const staged = tab(storage, 'tab-proto-read');
  expect((await staged.launch()).kind).toBe('staged');
  for (const name of ['toString', 'constructor', 'valueOf']) {
    await expect(staged.openAsset(name)).rejects.toThrow(`missing staged asset ${name}`);
  }
  expect(dec.decode(await staged.openAsset('app.html'))).toBe('<h1>ok</h1>');
});
