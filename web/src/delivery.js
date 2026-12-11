// Opt-in signed web delivery verifier and crash-rollback runtime
// (LLP 1172.014 E1, E4, E5; LLP 1193 D1; P9, P11, P12). Zero external dependencies.

const ROOT_LIMIT = 8_192;
const TARGETS_LIMIT = 16_384;
const TIMESTAMP_LIMIT = 2_048;
const MANIFEST_LIMIT = 65_536;
const METADATA_LIMIT = 256 * 1024;
const MAX_ROLE_KEYS = 8;
const MAX_SIGS_PER_ROLE = MAX_ROLE_KEYS * 2;
const MAX_ROOT_STEPS = 16;
const SKEW_SECS = 300;
const DEFAULT_AUTOMATED_MAX_AGE = 86_400;
const MAX_SIGNED_HEAD_AGE = 90 * 86_400;
const STABILITY_MS = 30_000;
const MAX_FLOOR_KEYS = MAX_ROLE_KEYS * 4;
const ED25519_SPKI_PREFIX = new Uint8Array([
  0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
]);

const enc = new TextEncoder();

function parseU64(raw, role, label) {
  if (typeof raw !== 'string' || !/^(0|[1-9][0-9]*)$/.test(raw)) {
    throw new Error(`${role}: invalid integer for ${label}`);
  }
  const n = Number(raw);
  if (!Number.isSafeInteger(n) || n < 0) {
    throw new Error(`${role}: out-of-range integer for ${label}`);
  }
  return n;
}

function validIdent(s) {
  return typeof s === 'string' && s.length > 0 && s.length <= 128 && /^[A-Za-z0-9._/:-]+$/.test(s);
}

function hexToBytes(hex, expectedBytes = null) {
  if (typeof hex !== 'string' || hex.length % 2 !== 0 || !/^[0-9a-f]+$/.test(hex)) {
    throw new Error('invalid lowercase hex encoding');
  }
  if (expectedBytes !== null && hex.length !== expectedBytes * 2) {
    throw new Error(`expected ${expectedBytes * 2} hex chars`);
  }
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function bytesToHex(bytes) {
  let s = '';
  for (let i = 0; i < bytes.length; i++) s += bytes[i].toString(16).padStart(2, '0');
  return s;
}

function bytesToBase64(bytes) {
  let bin = '';
  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
  return btoa(bin);
}

function base64ToBytes(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

async function sha256Hex(bytes) {
  const buf = await crypto.subtle.digest('SHA-256', bytes);
  return bytesToHex(new Uint8Array(buf));
}

async function verifyEd25519(pubHex, payloadBytes, sigHex) {
  try {
    const pub = hexToBytes(pubHex, 32);
    const sig = hexToBytes(sigHex, 64);
    const spki = new Uint8Array(ED25519_SPKI_PREFIX.length + 32);
    spki.set(ED25519_SPKI_PREFIX, 0);
    spki.set(pub, ED25519_SPKI_PREFIX.length);
    const key = await crypto.subtle.importKey('spki', spki, { name: 'Ed25519' }, false, ['verify']);
    return await crypto.subtle.verify('Ed25519', key, sig, payloadBytes);
  } catch {
    return false;
  }
}

function splitEnvelope(text, role, limit) {
  if (typeof text !== 'string') throw new Error(`${role}: envelope must be string`);
  if (enc.encode(text).length > limit) throw new Error(`${role}: envelope exceeds ${limit} bytes`);
  if (text.includes('\r')) throw new Error(`${role}: CR is forbidden; use LF`);
  const marker = '\n---\n';
  const idx = text.indexOf(marker);
  if (idx <= 0) throw new Error(`${role}: signed envelope missing signature separator`);
  const payload = text.slice(0, idx);
  let sigBlock = text.slice(idx + marker.length);
  if (sigBlock.endsWith('\n')) sigBlock = sigBlock.slice(0, -1);
  if (!sigBlock) throw new Error(`${role}: no signatures present`);
  const sigLines = sigBlock.split('\n');
  if (sigLines.length > MAX_SIGS_PER_ROLE) {
    throw new Error(`${role}: too many signature entries`);
  }
  const sigs = [];
  for (const line of sigLines) {
    const parts = line.split(' ');
    if (parts.length !== 3 || parts[0] !== 'sig') {
      throw new Error(`${role}: malformed signature line`);
    }
    hexToBytes(parts[1], 32);
    hexToBytes(parts[2], 64);
    sigs.push({ keyId: parts[1], sigHex: parts[2] });
  }
  return { payload, sigs };
}

async function verifyThreshold(payload, sigs, role, roleName) {
  const payloadBytes = enc.encode(payload);
  const seenPairs = new Set();
  const perKey = [];
  for (const [keyId, pubHex] of role.keys.entries()) {
    perKey.push({ keyId, pubHex, list: [] });
  }
  for (const { keyId, sigHex } of sigs) {
    const pairKey = `${keyId}:${sigHex}`;
    if (seenPairs.has(pairKey)) continue;
    seenPairs.add(pairKey);
    const entry = perKey.find((e) => e.keyId === keyId);
    if (entry) entry.list.push(sigHex);
  }
  const maxDepth = perKey.reduce((acc, e) => Math.max(acc, e.list.length), 0);
  const verifiedIds = new Set();
  let checks = 0;
  for (let round = 0; round < maxDepth; round++) {
    for (const entry of perKey) {
      if (verifiedIds.has(entry.keyId)) continue;
      if (round >= entry.list.length) continue;
      if (checks >= MAX_SIGS_PER_ROLE) {
        throw new Error(`${roleName}: signature work bound exceeded`);
      }
      checks += 1;
      if (await verifyEd25519(entry.pubHex, payloadBytes, entry.list[round])) {
        verifiedIds.add(entry.keyId);
        if (verifiedIds.size >= role.threshold) return;
      }
    }
  }
  throw new Error(`${roleName}: signature threshold not met (${verifiedIds.size}/${role.threshold})`);
}

async function parseRoleKeys(lines, cursor, thresholdKey, keysKey, allowEmpty) {
  const readField = (expectedKey) => {
    if (cursor.i >= lines.length) throw new Error(`root: truncated payload at ${expectedKey}`);
    const line = lines[cursor.i++];
    const sp = line.indexOf(' ');
    if (sp <= 0) throw new Error(`root: malformed field at ${expectedKey}`);
    const k = line.slice(0, sp);
    const v = line.slice(sp + 1);
    if (k !== expectedKey || !v) throw new Error(`root: expected ${expectedKey}`);
    return v;
  };
  const threshold = parseU64(readField(thresholdKey), 'root', thresholdKey);
  const count = parseU64(readField(keysKey), 'root', keysKey);
  if (count > MAX_ROLE_KEYS) throw new Error('root: key count exceeds MAX_ROLE_KEYS');
  if (!allowEmpty && (count === 0 || threshold === 0 || threshold > count)) {
    throw new Error('root: invalid role threshold or empty key set');
  }
  if (
    allowEmpty &&
    ((count === 0 && threshold !== 0) || (count > 0 && (threshold === 0 || threshold > count)))
  ) {
    throw new Error('root: inconsistent optional role threshold');
  }
  const keys = new Map();
  let prevId = null;
  for (let k = 0; k < count; k++) {
    if (cursor.i >= lines.length) throw new Error('root: truncated key list');
    const parts = lines[cursor.i++].split(' ');
    if (parts.length !== 2) throw new Error('root: malformed key entry');
    const [keyId, pubHex] = parts;
    const pub = hexToBytes(pubHex, 32);
    const derived = await sha256Hex(pub);
    if (derived !== keyId) throw new Error('root: key_id does not match pubkey sha256');
    if (prevId !== null && keyId <= prevId) {
      throw new Error('root: keys must be strictly sorted and unique');
    }
    prevId = keyId;
    keys.set(keyId, pubHex);
  }
  return { threshold, keys };
}

export async function parseRoot(text) {
  const { payload, sigs } = splitEnvelope(text, 'root', ROOT_LIMIT);
  const lines = payload.split('\n');
  const cursor = { i: 0 };
  if (lines[cursor.i++] !== 'exact-trust-v1:root') throw new Error('root: header mismatch');
  const field = (key) => {
    if (cursor.i >= lines.length) throw new Error(`root: truncated at ${key}`);
    const line = lines[cursor.i++];
    const sp = line.indexOf(' ');
    if (sp <= 0 || line.slice(0, sp) !== key) throw new Error(`root: expected ${key}`);
    const val = line.slice(sp + 1);
    if (!val) throw new Error(`root: empty ${key}`);
    return val;
  };
  const domain = field('domain');
  const channel = field('channel');
  if (!validIdent(domain) || !validIdent(channel)) throw new Error('root: invalid domain or channel');
  const version = parseU64(field('version'), 'root', 'version');
  if (version < 1) throw new Error('root: version must be >= 1');
  const issuedAt = parseU64(field('issued_at'), 'root', 'issued_at');
  const expiresAt = parseU64(field('expires_at'), 'root', 'expires_at');
  if (expiresAt <= issuedAt) throw new Error('root: expires_at must exceed issued_at');
  const freshnessRaw = field('freshness');
  let freshness;
  if (freshnessRaw.startsWith('automated:')) {
    const maxAge = parseU64(freshnessRaw.slice('automated:'.length), 'root', 'freshness');
    if (maxAge === 0 || maxAge > DEFAULT_AUTOMATED_MAX_AGE) {
      throw new Error('root: automated freshness max_age out of bounds');
    }
    freshness = { kind: 'automated', maxAge };
  } else if (freshnessRaw.startsWith('signed-head:')) {
    const maxAge = parseU64(freshnessRaw.slice('signed-head:'.length), 'root', 'freshness');
    if (maxAge === 0 || maxAge > MAX_SIGNED_HEAD_AGE) {
      throw new Error('root: signed-head freshness max_age out of bounds');
    }
    freshness = { kind: 'signed-head', maxAge };
  } else {
    throw new Error('root: unknown freshness policy');
  }
  const maxTargetsValidity = parseU64(field('max_targets_validity'), 'root', 'max_targets_validity');
  if (maxTargetsValidity === 0 || maxTargetsValidity > MAX_SIGNED_HEAD_AGE) {
    throw new Error('root: max_targets_validity out of bounds');
  }
  const rootRole = await parseRoleKeys(lines, cursor, 'root_threshold', 'root_keys', false);
  const targetsRole = await parseRoleKeys(lines, cursor, 'targets_threshold', 'targets_keys', false);
  const timestampRole = await parseRoleKeys(
    lines,
    cursor,
    'timestamp_threshold',
    'timestamp_keys',
    freshness.kind === 'signed-head',
  );
  if (cursor.i !== lines.length) throw new Error('root: unexpected trailing field');
  return {
    payload,
    sigs,
    domain,
    channel,
    version,
    issuedAt,
    expiresAt,
    freshness,
    maxTargetsValidity,
    root: rootRole,
    targets: targetsRole,
    timestamp: timestampRole,
  };
}

// Reads signed metadata fields in their fixed order, as the native parser does: a missing,
// reordered, renamed or empty field refuses the document.
function metadataFields(payload, header, role) {
  const lines = payload.split('\n');
  if (lines[0] !== header) throw new Error(`${role}: header mismatch`);
  let i = 1;
  return {
    field(key) {
      if (i >= lines.length) throw new Error(`${role}: truncated payload at ${key}`);
      const line = lines[i++];
      const sp = line.indexOf(' ');
      if (sp <= 0 || line.slice(0, sp) !== key || sp === line.length - 1) {
        throw new Error(`${role}: expected field ${key}`);
      }
      return line.slice(sp + 1);
    },
    u64(key) {
      return parseU64(this.field(key), role, key);
    },
    hex32(key) {
      const value = this.field(key);
      hexToBytes(value, 32);
      return value;
    },
    rest() {
      return lines.slice(i);
    },
  };
}

export function parseTargets(payload) {
  const f = metadataFields(payload, 'exact-trust-v1:targets', 'targets');
  const domain = f.field('domain');
  const channel = f.field('channel');
  if (!validIdent(domain) || !validIdent(channel)) {
    throw new Error('targets: invalid domain or channel');
  }
  const sequence = f.u64('sequence');
  const issuedAt = f.u64('issued_at');
  const expiresAt = f.u64('expires_at');
  if (expiresAt <= issuedAt) throw new Error('targets: expires_at must exceed issued_at');
  const target = f.field('target');
  const commit = f.field('commit');
  if (!validIdent(target) || !validIdent(commit)) throw new Error('targets: invalid target or commit');
  const manifestSha256 = f.hex32('manifest_sha256');
  const manifestBytes = f.u64('manifest_bytes');
  let core = null;
  let qualification = null;
  for (const extra of f.rest()) {
    if (extra.startsWith('core_sha256 ')) {
      if (core !== null || qualification !== null) {
        throw new Error('targets: duplicate or misordered core_sha256');
      }
      core = extra.slice('core_sha256 '.length);
      hexToBytes(core, 32);
    } else if (extra.startsWith('qualification_sha256 ')) {
      if (qualification !== null) throw new Error('targets: duplicate qualification_sha256');
      qualification = extra.slice('qualification_sha256 '.length);
      hexToBytes(qualification, 32);
    } else {
      throw new Error('targets: unknown critical field in targets');
    }
  }
  return { domain, channel, sequence, issuedAt, expiresAt, target, manifestSha256, manifestBytes };
}

export function parseTimestamp(payload) {
  const f = metadataFields(payload, 'exact-trust-v1:timestamp', 'timestamp');
  const domain = f.field('domain');
  const channel = f.field('channel');
  if (!validIdent(domain) || !validIdent(channel)) {
    throw new Error('timestamp: invalid domain or channel');
  }
  const timestampSeq = f.u64('timestamp_seq');
  const issuedAt = f.u64('issued_at');
  const expiresAt = f.u64('expires_at');
  if (expiresAt <= issuedAt) throw new Error('timestamp: expires_at must exceed issued_at');
  const targetsSequence = f.u64('targets_sequence');
  const targetsSha256 = f.hex32('targets_sha256');
  if (f.rest().length !== 0) throw new Error('timestamp: unexpected trailing field');
  return { domain, channel, timestampSeq, issuedAt, expiresAt, targetsSequence, targetsSha256 };
}

function checkAssetPath(name) {
  if (typeof name !== 'string' || !name) throw new Error('invalid empty asset path');
  if (name.includes('\\') || name.includes(':')) throw new Error(`invalid asset path ${name}`);
  for (let i = 0; i < name.length; i++) {
    const code = name.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) throw new Error(`control char in asset path ${name}`);
  }
  const parts = name.split('/');
  for (const part of parts) {
    if (part === '' || part === '.' || part === '..') {
      throw new Error(`path traversal rejected in asset path ${name}`);
    }
  }
}

function normalizeDigestHex(sha256) {
  if (Array.isArray(sha256)) {
    if (sha256.length !== 32) throw new Error('invalid blob sha256 array length');
    return bytesToHex(new Uint8Array(sha256));
  }
  hexToBytes(sha256, 32);
  return sha256;
}


function schemaReads(schema, version) {
  return schema.min_read <= version && version <= schema.max_read;
}

function readsBoth(schema, current, migrated) {
  return schemaReads(schema, current) && schemaReads(schema, migrated);
}

function embeddedSchema(bootstrap) {
  const version = bootstrap.schema_version;
  return { min_read: bootstrap.min_schema_version ?? version, max_read: version, writes: version };
}

function checkManifestCompatibility(manifest, bootstrap) {
  if (!manifest || typeof manifest !== 'object') throw new Error('invalid manifest JSON');
  if (
    manifest.target !== bootstrap.target ||
    manifest.runtime_abi !== bootstrap.runtime_abi ||
    manifest.plan_format !== bootstrap.plan_format
  ) {
    throw new Error('manifest outside binary envelope');
  }
  const allowedGrants = new Set(bootstrap.grants || []);
  for (const grant of manifest.grants || []) {
    if (!allowedGrants.has(grant)) throw new Error(`manifest grant ${grant} outside binary envelope`);
  }
  const allowedCaps = new Set(bootstrap.linked_capabilities || []);
  for (const cap of manifest.linked_capabilities || []) {
    if (!allowedCaps.has(cap)) {
      throw new Error(`manifest capability ${cap} outside binary envelope`);
    }
  }
  const schema = manifest.schema;
  if (
    !schema ||
    !Number.isSafeInteger(schema.min_read) ||
    !Number.isSafeInteger(schema.max_read) ||
    !Number.isSafeInteger(schema.writes) ||
    schema.min_read > schema.max_read ||
    schema.writes < schema.min_read ||
    schema.writes > schema.max_read
  ) {
    throw new Error('invalid manifest schema range');
  }
  if (!manifest.assets || typeof manifest.assets !== 'object') {
    throw new Error('manifest missing assets map');
  }
  const lengths = new Map();
  for (const [name, blob] of Object.entries(manifest.assets)) {
    checkAssetPath(name);
    if (!blob || !Number.isSafeInteger(blob.bytes) || blob.bytes < 0) {
      throw new Error(`invalid blob declaration for ${name}`);
    }
    const digest = normalizeDigestHex(blob.sha256);
    if (lengths.has(digest) && lengths.get(digest) !== blob.bytes) {
      throw new Error(`manifest declares blob ${digest} with two lengths`);
    }
    lengths.set(digest, blob.bytes);
  }
  return lengths;
}

// `current` is the schema the stored app state was last written with.
function checkCandidateSchema(bootstrap, schema, current) {
  const minSchema = bootstrap.min_schema_version ?? bootstrap.schema_version;
  if (current < minSchema || !schemaReads(schema, current) || schema.writes < current) {
    throw new Error('manifest schema incompatible with persisted state');
  }
}

function checkClock(now, timeFloor, issuedAt, expiresAt, role) {
  if (!Number.isSafeInteger(now) || now <= 0) throw new Error('host clock unavailable');
  if (now + SKEW_SECS < timeFloor) throw new Error('clock rolled back below persisted time floor');
  if (issuedAt > now + SKEW_SECS) throw new Error(`${role}: issued in the future`);
  if (now >= expiresAt) throw new Error(`${role}: metadata expired`);
}

function validateOriginUrl(urlStr) {
  const u = new URL(urlStr);
  if (u.username || u.password || u.search || u.hash) {
    throw new Error('delivery origin URL must not contain credentials, query, or fragment');
  }
  if (u.protocol === 'https:') return u;
  if (u.protocol === 'http:' && (u.hostname === '127.0.0.1' || u.hostname === '[::1]' || u.hostname === '::1')) {
    return u;
  }
  throw new Error('delivery origin URL must use HTTPS (or literal loopback HTTP for local testing)');
}

// Reads a response body into one buffer sized before the first chunk arrives: the signed
// length with `exact`, otherwise `maxBytes`. The limit holds on the decoded bytes the body
// yields. `Content-Length` counts the bytes on the wire, so it rejects early only when the
// response shows that no `Content-Encoding` transforms the length. A cross-origin response
// exposes `Content-Length` but not `Content-Encoding`, so there only the decoded bytes count.
export async function fetchBoundedBytes(urlStr, maxBytes, { exact = false } = {}) {
  validateOriginUrl(urlStr);
  const resp = await fetch(urlStr, { redirect: 'error', cache: 'no-store' });
  if (!resp.ok) throw new Error(`delivery fetch failed (${resp.status})`);
  const encoding = (resp.headers?.get('content-encoding') ?? '').trim().toLowerCase();
  const wireKnown = encoding === 'identity' || (encoding === '' && resp.type !== 'cors');
  const lenHeader = wireKnown ? resp.headers?.get('content-length') : null;
  if (lenHeader !== null && lenHeader !== undefined && /^[0-9]+$/.test(lenHeader)) {
    const declared = Number(lenHeader);
    if (declared > maxBytes) throw new Error(`delivery response exceeds ${maxBytes} bytes`);
    if (exact && declared !== maxBytes) {
      throw new Error('delivery response length disagrees with the signed length');
    }
  }
  let out;
  let total = 0;
  if (resp.body && typeof resp.body.getReader === 'function') {
    out = new Uint8Array(maxBytes);
    const reader = resp.body.getReader();
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (total + value.byteLength > maxBytes) {
        await reader.cancel();
        throw new Error(`delivery response body exceeded ${maxBytes} bytes`);
      }
      out.set(value, total);
      total += value.byteLength;
    }
  } else {
    out = new Uint8Array(await resp.arrayBuffer());
    total = out.byteLength;
    if (total > maxBytes) throw new Error(`delivery response body exceeded ${maxBytes} bytes`);
  }
  if (exact && total !== maxBytes) throw new Error('delivery response shorter than the signed length');
  return total === out.byteLength ? out : out.subarray(0, total);
}

// The storage key names its `(domain, channel)` as a JSON pair, so no two owners share one.
export function storageKey(domain, channel) {
  return `exact.delivery.v2:${JSON.stringify([domain, channel])}`;
}

function leaseName(domain, channel) {
  return `exact.delivery.boot.v2:${JSON.stringify([domain, channel])}`;
}

function stateLockName(domain, channel) {
  return `exact.delivery.state.v2:${JSON.stringify([domain, channel])}`;
}

function tabLockPrefix(domain, channel) {
  return `exact.delivery.tab.v2:${JSON.stringify([domain, channel])}:`;
}

function webLocks() {
  return typeof navigator !== 'undefined' && navigator.locks?.request ? navigator.locks : null;
}

// The origin's exclusive lock, shared by every tab of the origin.
function browserLock() {
  const locks = webLocks();
  return locks ? (name, fn) => locks.request(name, { mode: 'exclusive' }, fn) : null;
}

function unionKeys(base, extra) {
  const keys = [...new Set([...base, ...extra])].sort();
  return keys.length > MAX_FLOOR_KEYS ? null : keys;
}

// Reads the timestamp key IDs of a root that was verified when it was stored or built.
function timestampKeyIds(rootText) {
  const lines = rootText.slice(0, rootText.indexOf('\n---\n')).split('\n');
  const at = lines.findIndex((line) => line.startsWith('timestamp_keys '));
  if (at < 0) throw new Error('root: missing timestamp_keys');
  const count = parseU64(lines[at].slice('timestamp_keys '.length), 'root', 'timestamp_keys');
  return lines.slice(at + 1, at + 1 + count).map((line) => line.split(' ')[0]);
}

// A root that shares a timestamp key with the current epoch joins it; a disjoint root
// leaves the epoch for the release check to reset. Online rotation and a binary upgrade
// both compare the key sets before any union.
function chainFloorKeys(st, ids) {
  const epoch = st.timestampFloorKeys;
  if (st.timestampSeqFloor > 0 && ids.length > 0 && Array.isArray(epoch) && epoch.length > 0) {
    if (ids.some((id) => epoch.includes(id))) return unionKeys(epoch, ids);
  }
  return epoch;
}

// The timestamp floor resets only when the root's timestamp keys share none with the epoch.
function timestampAdvance(st, root, tsSeq, tsSha) {
  const ids = [...root.timestamp.keys.keys()];
  const epoch = st.timestampFloorKeys;
  const disjoint =
    st.timestampSeqFloor > 0 &&
    ids.length > 0 &&
    Array.isArray(epoch) &&
    epoch.length > 0 &&
    ids.every((id) => !epoch.includes(id));
  const floor = disjoint ? 0 : st.timestampSeqFloor;
  const pinned = disjoint ? null : st.timestampSha256;
  if (tsSeq < floor) throw new Error('timestamp: rollback refused');
  if (tsSeq === floor && pinned && pinned !== tsSha) {
    throw new Error('timestamp: conflicting metadata at equal sequence');
  }
  const legacy = !disjoint && st.timestampSeqFloor > 0 && !Array.isArray(epoch);
  const base = disjoint || st.timestampSeqFloor === 0 ? [] : epoch;
  return { seq: tsSeq, sha: tsSha, keys: legacy ? null : unionKeys(base, ids) };
}

function checkTargetsFloor(st, seq, targetsSha) {
  if (seq < st.targetsSeqFloor) throw new Error('targets: sequence rollback refused');
  const initialized = st.targetsSeqFloor > 0 || Boolean(st.targetsSha256);
  if (initialized && seq === st.targetsSeqFloor && st.targetsSha256 !== targetsSha) {
    throw new Error('targets: conflicting metadata at equal sequence');
  }
}

function checkTrustSnapshot(st, root, rootText) {
  if (st.rootVersion !== root.version || st.rootText !== rootText) {
    throw new Error('trust root changed during verification; retry the update');
  }
}

function decodeStored(stored) {
  return typeof stored === 'string' ? base64ToBytes(stored) : new Uint8Array(stored);
}

async function blobIntact(stored, digestHex, bytes) {
  if (stored === undefined || stored === null) return false;
  let data;
  try {
    data = decodeStored(stored);
  } catch {
    return false;
  }
  return data.length === bytes && (await sha256Hex(data)) === digestHex;
}

// With CacheStorage, a page keeps each release blob in one cache per (domain, channel) under a
// key named by its digest, and the stored state names the blob by its length alone: a
// multi-megabyte release does not fit the origin's 5 MiB `localStorage`. Without it, the
// state holds each blob inline, as it does when the cache refuses to open (a private window
// may). Blobs are written and swept only under the state lock, around the state's commit, so
// the cache holds what the committed state names.
const BLOB_KEY = 'https://exact-delivery.invalid/blob/';

async function cacheBlobs(domain, channel) {
  if (typeof caches === 'undefined' || typeof caches?.open !== 'function') return null;
  const name = `exact.delivery.blobs.v2:${JSON.stringify([domain, channel])}`;
  let cache;
  try {
    cache = await caches.open(name);
  } catch {
    return null;
  }
  return {
    async get(digest) {
      const hit = await cache.match(BLOB_KEY + digest);
      return hit ? new Uint8Array(await hit.arrayBuffer()) : undefined;
    },
    async has(digest) {
      return Boolean(await cache.match(BLOB_KEY + digest));
    },
    async put(blobs) {
      for (const [digest, bytes] of blobs) await cache.put(BLOB_KEY + digest, new Response(bytes));
    },
    async sweep(held) {
      for (const request of await cache.keys()) {
        if (!held(request.url.slice(BLOB_KEY.length))) await cache.delete(request);
      }
    },
  };
}

// A release's manifest is stored as the text its targets signed.
function parseManifest(stored) {
  if (typeof stored !== 'string') return stored;
  try {
    return JSON.parse(stored);
  } catch {
    return undefined;
  }
}

function nextActivation(st) {
  st.activationEpoch += 1;
  st.pending = null;
  st.abnormal = 0;
}

// Keeps the active and recovery releases and every release a live tab renders. A pin is
// released when its tab unpins or its document's session is gone, never on a timer; `live`
// is null when sessions cannot be observed, and then every pin holds.
function gcBlobs(st, live, self) {
  const keepReleases = new Set();
  if (st.active?.manifest_sha256) keepReleases.add(st.active.manifest_sha256);
  if (st.fallback?.manifest_sha256) keepReleases.add(st.fallback.manifest_sha256);
  for (const [tab, pin] of Object.entries(st.pins)) {
    if (live && tab !== self && !live.has(tab)) {
      delete st.pins[tab];
      continue;
    }
    keepReleases.add(pin.manifest_sha256);
  }
  for (const k of Object.keys(st.releases)) {
    if (!keepReleases.has(k)) delete st.releases[k];
  }
  const keepBlobs = new Set();
  for (const sha of keepReleases) {
    const manifest = parseManifest(st.releases[sha]);
    if (!manifest?.assets) continue;
    for (const blob of Object.values(manifest.assets)) {
      keepBlobs.add(normalizeDigestHex(blob.sha256));
    }
  }
  for (const digest of Object.keys(st.blobs)) {
    if (!keepBlobs.has(digest)) delete st.blobs[digest];
  }
}

function releaseView(rel) {
  return rel ? { kind: 'staged', sequence: rel.sequence, manifest_sha256: rel.manifest_sha256 } : null;
}

// Every writer of the stored state runs under `lock(name, fn)`, the origin's exclusive lock
// for this (domain, channel), and reads the state inside it: no tab's write rests on a read
// another tab's commit has overtaken. `liveTabs()` names the tabs whose session is open.
export function createDeliveryClient({
  bootstrap,
  storage,
  fetcher = async (url) => {
    const raw = await fetchBoundedBytes(url, METADATA_LIMIT);
    return JSON.parse(new TextDecoder().decode(raw));
  },
  blobFetcher = async (url, bytes) => fetchBoundedBytes(url, bytes, { exact: true }),
  nowSec = () => Math.floor(Date.now() / 1000),
  nowMs = () => (typeof performance !== 'undefined' ? performance.now() : Date.now()),
  tabId = `tab-${Math.random().toString(36).slice(2)}`,
  hasBootLease = () => true,
  lock = browserLock(),
  liveTabs = null,
}) {
  if (typeof lock !== 'function') throw new Error('delivery needs the Web Locks API');
  const key = storageKey(bootstrap.domain, bootstrap.channel);
  const stateLock = stateLockName(bootstrap.domain, bootstrap.channel);
  const locked = (fn) => lock(stateLock, fn);
  const sessions = sessionWatch(liveTabs, tabLockPrefix(bootstrap.domain, bootstrap.channel), tabId);
  const openedBlobs = cacheBlobs(bootstrap.domain, bootstrap.channel);
  // A blob the state names by `{ cached }` is read from the cache; any other is inline.
  const blobData = async (stored, digest) =>
    stored?.cached === undefined ? stored : (await openedBlobs)?.get(digest);
  const cachedIn = (blobs) => (digest) => blobs?.[digest]?.cached !== undefined;
  const storedBlobIntact = async (stored, digest, bytes) =>
    blobIntact(await blobData(stored, digest), digest, bytes);

  function freshState() {
    return {
      owner: [bootstrap.domain, bootstrap.channel],
      rootVersion: bootstrap.root_version,
      rootText: bootstrap.root_text,
      targetsSeqFloor: bootstrap.targets_seq_floor || 0,
      targetsSha256: null,
      timestampSeqFloor: 0,
      timestampSha256: null,
      timestampFloorKeys: null,
      timeFloor: bootstrap.time_floor || 0,
      activationEpoch: 0,
      persistedSchema: bootstrap.schema_version,
      active: null,
      stable: false,
      fallback: null,
      quarantined: {},
      abnormal: 0,
      lastBootId: 0,
      pending: null,
      releases: {},
      blobs: {},
      pins: {},
    };
  }

  async function loadState() {
    const raw = await storage.getItem(key);
    const st = raw ? JSON.parse(raw) : freshState();
    const owner = st.owner;
    if (!Array.isArray(owner) || owner[0] !== bootstrap.domain || owner[1] !== bootstrap.channel) {
      throw new Error('stored delivery state belongs to another (domain, channel); clear it or fix delivery.json');
    }
    // A binary upgrade moves into the embedded root's timestamp epoch as a rotation would.
    if (bootstrap.root_version > st.rootVersion) {
      st.rootVersion = bootstrap.root_version;
      st.rootText = bootstrap.root_text;
      st.timestampFloorKeys = chainFloorKeys(st, timestampKeyIds(bootstrap.root_text));
    }
    st.targetsSeqFloor = Math.max(st.targetsSeqFloor || 0, bootstrap.targets_seq_floor || 0);
    st.timeFloor = Math.max(st.timeFloor || 0, bootstrap.time_floor || 0);
    st.persistedSchema = Math.max(st.persistedSchema ?? 0, bootstrap.schema_version);
    st.activationEpoch ??= 0;
    st.timestampFloorKeys ??= null;
    st.quarantined ??= {};
    st.releases ??= {};
    st.blobs ??= {};
    st.pins ??= {};
    return st;
  }

  // Writes the blobs `cached` adds, runs `check` once they are written, and commits the state.
  // A failure before the commit leaves the cache holding what the committed state names, as far
  // as the cache allows; the sweep after a commit is retried by the next save if it fails.
  async function saveState(st, cached = [], check = () => {}) {
    const blobStore = await openedBlobs;
    try {
      if (blobStore && cached.length) await blobStore.put(cached);
      const serialized = JSON.stringify(st);
      check();
      await storage.setItem(key, serialized);
    } catch (error) {
      if (blobStore) {
        await (async () => {
          const raw = await storage.getItem(key);
          await blobStore.sweep(cachedIn(raw ? JSON.parse(raw).blobs : {}));
        })().catch(() => {});
      }
      throw error;
    }
    await blobStore?.sweep(cachedIn(st.blobs)).catch(() => {});
  }

  async function collect(st) {
    gcBlobs(st, await sessions.live(), tabId);
  }

  function manifestOf(st, rel) {
    return rel ? parseManifest(st.releases[rel.manifest_sha256]) : undefined;
  }

  function canUseRelease(st, rel) {
    if (!rel || st.quarantined[rel.manifest_sha256]) return false;
    const manifest = manifestOf(st, rel);
    if (!manifest) return false;
    try {
      checkManifestCompatibility(manifest, bootstrap);
    } catch {
      return false;
    }
    return schemaReads(manifest.schema, st.persistedSchema);
  }

  // A recovery is intact when its manifest text hashes to its signed digest and every blob
  // it names has its signed digest and length.
  async function releaseIntact(st, rel) {
    if (!canUseRelease(st, rel)) return false;
    const text = st.releases[rel.manifest_sha256];
    if (typeof text !== 'string' || (await sha256Hex(enc.encode(text))) !== rel.manifest_sha256) {
      return false;
    }
    for (const blob of Object.values(JSON.parse(text).assets)) {
      const digest = normalizeDigestHex(blob.sha256);
      if (!(await storedBlobIntact(st.blobs[digest], digest, blob.bytes))) return false;
    }
    return true;
  }

  // A candidate reads the state as last written and never regresses it; the recovery it falls
  // back to must be intact and read both the current and the migrated state.
  async function chooseRecovery(st, schema) {
    const current = st.persistedSchema;
    checkCandidateSchema(bootstrap, schema, current);
    for (const rel of [st.stable ? st.active : null, st.fallback]) {
      if (rel && (await releaseIntact(st, rel)) && readsBoth(manifestOf(st, rel).schema, current, schema.writes)) {
        return rel;
      }
    }
    if (readsBoth(embeddedSchema(bootstrap), current, schema.writes)) return null;
    throw new Error('install intact recovery that reads the current and migrated state');
  }

  // Whether the active release may migrate the state to `writes` now: its recovery is checked
  // again, since a blob can change between staging and the launch that migrates.
  async function migrationRecoverable(st, writes) {
    const rel = st.fallback;
    const current = st.persistedSchema;
    if (rel && (await releaseIntact(st, rel)) && readsBoth(manifestOf(st, rel).schema, current, writes)) {
      return true;
    }
    return readsBoth(embeddedSchema(bootstrap), current, writes);
  }

  // Whether every blob of `rel` the state keeps in the cache is still there. A browser can drop
  // the origin's CacheStorage and keep its localStorage, as a private window does on reload.
  async function cachedBlobsHeld(st, rel) {
    const blobStore = await openedBlobs;
    for (const blob of Object.values(manifestOf(st, rel)?.assets ?? {})) {
      const digest = normalizeDigestHex(blob.sha256);
      if (st.blobs[digest]?.cached !== undefined && !(await blobStore?.has(digest))) return false;
    }
    return true;
  }

  // Returns false, changing nothing, when no intact recovery can read the persisted state.
  // A null `reason` quarantines nothing. The caller collects blobs once this tab's pin names
  // what it now runs.
  async function demoteActive(st, reason) {
    const release = st.active;
    const candidate =
      st.fallback && st.fallback.manifest_sha256 !== release?.manifest_sha256 ? st.fallback : null;
    const fallback = candidate && (await releaseIntact(st, candidate)) ? candidate : null;
    if (!fallback && !schemaReads(embeddedSchema(bootstrap), st.persistedSchema)) return false;
    if (release && reason) st.quarantined[release.manifest_sha256] = reason;
    st.active = fallback;
    st.stable = Boolean(fallback);
    st.fallback = null;
    nextActivation(st);
    return true;
  }

  function pinTab(st, rel) {
    if (rel) {
      st.pins[tabId] = { manifest_sha256: rel.manifest_sha256 };
    } else {
      delete st.pins[tabId];
    }
  }

  let currentLaunch = null;

  function describe(st, running, bootId) {
    currentLaunch = {
      kind: running ? 'staged' : 'embedded',
      sequence: running ? running.sequence : null,
      manifest_sha256: running ? running.manifest_sha256 : null,
      stable: running ? Boolean(st.stable) : true,
      boot_id: bootId,
      activationEpoch: st.activationEpoch,
      selected: releaseView(st.active),
      quarantined: Object.keys(st.quarantined),
    };
    return { ...currentLaunch };
  }

  // The boot attempt this tab armed, if it is still the current one.
  function ownAttempt(st) {
    const p = st.pending;
    if (!currentLaunch?.boot_id || !p || p.id !== currentLaunch.boot_id) return null;
    if (p.activationEpoch !== currentLaunch.activationEpoch) return null;
    if (st.activationEpoch !== currentLaunch.activationEpoch) return null;
    return p;
  }

  // Runs `change` on this tab's current attempt and saves; false when the tab owns none.
  function attempt(change) {
    return locked(async () => {
      const st = await loadState();
      const p = ownAttempt(st);
      if (!p) return false;
      if (change(p, st) === false) return false;
      await saveState(st);
      return true;
    });
  }

  return {
    // `renders` says whether the caller runs the selected generation. A page that runs its
    // embedded build passes false: it arms no boot attempt and reads embedded assets.
    async launch({ renders = true } = {}) {
      await sessions.held;
      return locked(async () => {
        const st = await loadState();
        if (st.active && !canUseRelease(st, st.active) && !(await demoteActive(st, 'incompatible-envelope'))) {
          throw new Error('selected release cannot read on-disk state and no recovery can');
        }
        // A release whose cached blobs are gone is not at fault: it is deselected, not
        // quarantined, and the next check stages it again.
        if (st.active && !(await cachedBlobsHeld(st, st.active)) && !(await demoteActive(st, null))) {
          const error = new Error('selected release lost its cached blobs and no recovery can read on-disk state');
          throw Object.assign(error, { evicted: true });
        }
        const ownsLease = hasBootLease();
        if (ownsLease && st.pending && st.pending.stage !== 'closed') {
          const p = st.pending;
          const abnormal = p.crashed || p.stage === 'pre_first_pixel';
          st.abnormal = abnormal ? st.abnormal + 1 : 0;
          st.pending = null;
        }
        if (ownsLease && st.active && st.abnormal >= 2 && !(await demoteActive(st, 'abnormal-exits'))) {
          st.abnormal = 0;
        }
        const writes = st.active ? manifestOf(st, st.active).schema.writes : 0;
        if (renders && writes > st.persistedSchema && !(await migrationRecoverable(st, writes))) {
          if (!(await demoteActive(st, 'recovery-not-intact'))) {
            throw new Error('selected release cannot migrate without an intact recovery');
          }
        }
        const running = renders ? st.active : null;
        let bootId = null;
        if (running) {
          const writes = manifestOf(st, running).schema.writes;
          st.persistedSchema = Math.max(st.persistedSchema, writes);
          if (ownsLease) {
            st.lastBootId += 1;
            bootId = st.lastBootId;
            st.pending = {
              id: bootId,
              owner: tabId,
              activationEpoch: st.activationEpoch,
              stage: 'pre_first_pixel',
              firstPixelMs: null,
              crashed: false,
            };
          }
        }
        pinTab(st, running);
        await collect(st);
        await saveState(st);
        return describe(st, running, bootId);
      });
    },

    status() {
      return currentLaunch ? { ...currentLaunch } : null;
    },

    async openAsset(name, embeddedAssets = {}) {
      checkAssetPath(name);
      if (!currentLaunch || currentLaunch.kind === 'embedded') {
        if (!embeddedAssets || typeof embeddedAssets !== 'object' || !Object.hasOwn(embeddedAssets, name)) {
          throw new Error(`missing embedded asset ${name}`);
        }
        return embeddedAssets[name];
      }
      const launched = currentLaunch;
      const stored = await locked(async () => {
        const st = await loadState();
        const assets = manifestOf(st, launched)?.assets;
        const blobDecl = assets && Object.hasOwn(assets, name) ? assets[name] : null;
        if (!blobDecl) throw new Error(`missing staged asset ${name}`);
        if (st.pins[tabId]?.manifest_sha256 !== launched.manifest_sha256) {
          pinTab(st, launched);
          await saveState(st);
        }
        const digest = normalizeDigestHex(blobDecl.sha256);
        return { blobDecl, data: await blobData(st.blobs[digest], digest) };
      });
      const expectedHex = normalizeDigestHex(stored.blobDecl.sha256);
      if (stored.data === undefined) throw new Error(`missing blob ${expectedHex}`);
      const bytes = decodeStored(stored.data);
      if (bytes.length !== stored.blobDecl.bytes) throw new Error('blob length mismatch');
      if ((await sha256Hex(bytes)) !== expectedHex) throw new Error('blob SHA-256 mismatch');
      return bytes;
    },

    // Releases this tab's hold on its release's assets (page closed).
    unpin() {
      return locked(async () => {
        const st = await loadState();
        delete st.pins[tabId];
        await saveState(st);
      });
    },

    // Restores the hold when a page is shown again.
    async pin() {
      if (currentLaunch?.kind !== 'staged') return;
      const launched = currentLaunch;
      await locked(async () => {
        const st = await loadState();
        pinTab(st, launched);
        await saveState(st);
      });
    },

    async markFirstPixel(tMs = nowMs()) {
      if (!Number.isFinite(tMs) || tMs < 0) throw new Error('invalid monotonic clock');
      return attempt((p) => {
        if (p.stage !== 'pre_first_pixel') throw new Error('invalid boot stage');
        p.stage = 'post_first_pixel';
        p.firstPixelMs = tMs;
      });
    },

    async markHealthy(tMs = nowMs()) {
      const healthy = await attempt((p, st) => {
        if (p.stage !== 'post_first_pixel' || p.crashed) {
          throw new Error('boot attempt cannot be marked healthy');
        }
        if (!Number.isFinite(tMs) || tMs < p.firstPixelMs) {
          throw new Error('non-monotonic boot clock');
        }
        if (tMs - p.firstPixelMs < STABILITY_MS) {
          throw new Error('stability window (30000ms) has not elapsed');
        }
        st.stable = true;
        st.abnormal = 0;
        p.stage = 'closed';
      });
      if (healthy) currentLaunch.stable = true;
      return healthy;
    },

    markAbnormalExit(tMs = nowMs()) {
      return attempt((p) => {
        if (p.stage === 'pre_first_pixel') {
          p.crashed = true;
        } else if (p.stage === 'post_first_pixel') {
          if (!Number.isFinite(tMs) || tMs < p.firstPixelMs) {
            throw new Error('non-monotonic boot clock');
          }
          if (tMs - p.firstPixelMs < STABILITY_MS) p.crashed = true;
        }
      });
    },

    // Closes only an attempt that reached first pixel without crash evidence; a crashed or
    // pre-first-pixel attempt stays open for the next launch to count.
    markCleanExit() {
      return attempt((p, st) => {
        if (p.stage !== 'post_first_pixel' || p.crashed) return false;
        p.stage = 'closed';
        st.abnormal = 0;
      });
    },

    reportUnhealthy(reason, tMs = nowMs()) {
      return locked(async () => {
        const st = await loadState();
        const p = ownAttempt(st);
        if (!p) {
          if (!currentLaunch || currentLaunch.kind === 'embedded') {
            return { kind: 'embedded', sequence: null };
          }
          throw new Error('stale boot attempt cannot report unhealthy');
        }
        if (
          p.stage !== 'post_first_pixel' ||
          !Number.isFinite(tMs) ||
          tMs < p.firstPixelMs ||
          tMs - p.firstPixelMs >= STABILITY_MS
        ) {
          throw new Error('reportUnhealthy requires an open post-first-pixel stability window');
        }
        if (!(await demoteActive(st, reason))) throw new Error('recovery cannot read on-disk state');
        pinTab(st, st.active);
        await collect(st);
        await saveState(st);
        return describe(st, st.active, null);
      });
    },

    async applySignedBundle(bundle, { blobsBaseUrl = null } = {}) {
      if (!bundle || typeof bundle !== 'object') throw new Error('invalid signed bundle');
      if (Object.prototype.hasOwnProperty.call(bundle, 'now')) {
        throw new Error('attacker-controlled bundle.now is forbidden');
      }
      // Signed metadata texts are read once so what is verified is what is persisted.
      const targetsText = bundle.targets;
      const timestampText = bundle.timestamp;
      const now = nowSec();
      if (!Number.isSafeInteger(now) || now <= 0) throw new Error('host clock unavailable');

      let st = await loadState();
      if (now + SKEW_SECS < st.timeFloor) {
        throw new Error('clock rolled back below persisted time floor');
      }

      let rootText = st.rootText;
      let root = await parseRoot(rootText);
      if (
        root.domain !== bootstrap.domain ||
        root.channel !== bootstrap.channel ||
        root.version !== st.rootVersion
      ) {
        throw new Error('stored root disagrees with delivery.json owner or stored version');
      }
      const chain = bundle.root_chain || [];
      if (!Array.isArray(chain) || chain.length > MAX_ROOT_STEPS) {
        throw new Error('root chain exceeds maximum steps');
      }
      for (const nextText of chain) {
        const nextRoot = await parseRoot(nextText);
        if (nextRoot.version !== root.version + 1) throw new Error('root version jump');
        if (nextRoot.domain !== root.domain || nextRoot.channel !== root.channel) {
          throw new Error('root owner mismatch');
        }
        if (nextRoot.issuedAt > now + SKEW_SECS) throw new Error('root: issued in the future');
        await verifyThreshold(nextRoot.payload, nextRoot.sigs, root.root, 'root-old');
        await verifyThreshold(nextRoot.payload, nextRoot.sigs, nextRoot.root, 'root-new');
        // Persist every authenticated root step at once, extending only the root it verified.
        st = await locked(async () => {
          const current = await loadState();
          if (current.rootVersion === root.version && current.rootText === rootText) {
            current.rootVersion = nextRoot.version;
            current.rootText = nextText;
            current.timeFloor = Math.max(current.timeFloor, Math.min(nextRoot.issuedAt, now));
            current.timestampFloorKeys = chainFloorKeys(current, [...nextRoot.timestamp.keys.keys()]);
            await saveState(current);
          } else if (current.rootVersion !== nextRoot.version || current.rootText !== nextText) {
            throw new Error('trust root changed during verification; retry the update');
          }
          return current;
        });
        root = nextRoot;
        rootText = nextText;
      }
      checkClock(now, st.timeFloor, root.issuedAt, root.expiresAt, 'root');

      const { payload: targetsPayload, sigs: targetsSigs } = splitEnvelope(
        targetsText,
        'targets',
        TARGETS_LIMIT,
      );
      await verifyThreshold(targetsPayload, targetsSigs, root.targets, 'targets');
      const targets = parseTargets(targetsPayload);
      const seq = targets.sequence;
      if (targets.domain !== root.domain || targets.channel !== root.channel) {
        throw new Error('targets: owner mismatch');
      }
      if (targets.target !== bootstrap.target) throw new Error('targets: target mismatch');
      checkClock(now, st.timeFloor, targets.issuedAt, targets.expiresAt, 'targets');
      const span = targets.expiresAt - targets.issuedAt;
      if (span > root.maxTargetsValidity) throw new Error('targets: validity exceeds cap');
      if (root.freshness.kind === 'signed-head' && span > root.freshness.maxAge) {
        throw new Error('targets: signed-head validity exceeds cap');
      }
      const targetsSha = await sha256Hex(enc.encode(targetsText));
      let nextTimeFloor = Math.max(st.timeFloor, Math.min(targets.issuedAt, now));

      let ts = null;
      let tsSha = null;
      if (root.freshness.kind === 'automated') {
        if (!timestampText) throw new Error('automated freshness requires signed timestamp');
        const { payload: tsPayload, sigs: tsSigs } = splitEnvelope(
          timestampText,
          'timestamp',
          TIMESTAMP_LIMIT,
        );
        await verifyThreshold(tsPayload, tsSigs, root.timestamp, 'timestamp');
        ts = parseTimestamp(tsPayload);
        if (ts.domain !== root.domain || ts.channel !== root.channel) {
          throw new Error('timestamp: owner mismatch');
        }
        checkClock(now, nextTimeFloor, ts.issuedAt, ts.expiresAt, 'timestamp');
        if (ts.expiresAt - ts.issuedAt > root.freshness.maxAge) {
          throw new Error('timestamp: validity exceeds cap');
        }
        tsSha = await sha256Hex(enc.encode(timestampText));
        if (ts.targetsSequence !== seq || ts.targetsSha256 !== targetsSha) {
          throw new Error('timestamp: does not bind targets');
        }
        nextTimeFloor = Math.max(nextTimeFloor, Math.min(ts.issuedAt, now));
      }

      // Publish the authenticated floors together, checked against the state as it is now,
      // before any manifest or blob work.
      st = await locked(async () => {
        const current = await loadState();
        checkTrustSnapshot(current, root, rootText);
        checkTargetsFloor(current, seq, targetsSha);
        const tsNext = ts ? timestampAdvance(current, root, ts.timestampSeq, tsSha) : null;
        current.targetsSeqFloor = seq;
        current.targetsSha256 = targetsSha;
        if (tsNext) {
          current.timestampSeqFloor = tsNext.seq;
          current.timestampSha256 = tsNext.sha;
          current.timestampFloorKeys = tsNext.keys;
        }
        current.timeFloor = Math.max(current.timeFloor, nextTimeFloor);
        await saveState(current);
        return current;
      });

      const manifestText = String(bundle.manifest);
      const manifestBytes = enc.encode(manifestText);
      if (manifestBytes.length > MANIFEST_LIMIT) throw new Error('manifest exceeds byte cap');
      if (manifestBytes.length !== targets.manifestBytes) throw new Error('manifest length mismatch');
      const manifestSha = await sha256Hex(manifestBytes);
      if (manifestSha !== targets.manifestSha256) throw new Error('manifest digest mismatch');
      if (st.quarantined[manifestSha]) throw new Error('release was quarantined');

      const manifest = JSON.parse(manifestText);
      const lengths = checkManifestCompatibility(manifest, bootstrap);
      checkCandidateSchema(bootstrap, manifest.schema, st.persistedSchema);

      const blobStore = await openedBlobs;
      const verifiedBlobs = {};
      for (const [digestHex, bytesLen] of lengths) {
        if (await storedBlobIntact(st.blobs[digestHex], digestHex, bytesLen)) continue;
        let bytes;
        if (bundle.blobs && Object.prototype.hasOwnProperty.call(bundle.blobs, digestHex)) {
          bytes = decodeStored(bundle.blobs[digestHex]);
        } else if (blobsBaseUrl) {
          const base = blobsBaseUrl.endsWith('/') ? blobsBaseUrl : `${blobsBaseUrl}/`;
          bytes = await blobFetcher(new URL(digestHex, base).toString(), bytesLen);
        } else {
          throw new Error(`missing blob ${digestHex}`);
        }
        if (bytes.length !== bytesLen) throw new Error('blob length mismatch');
        if ((await sha256Hex(bytes)) !== digestHex) throw new Error('blob SHA-256 mismatch');
        verifiedBlobs[digestHex] = blobStore ? bytes : bytesToBase64(bytes);
      }
      if (bundle.blobs && typeof bundle.blobs === 'object') {
        for (const digestHex of Object.keys(bundle.blobs)) {
          if (!lengths.has(digestHex)) throw new Error(`unexpected undeclared blob ${digestHex}`);
        }
      }

      // Activation reads the state under the lock and checks trust and the floors. It reads the
      // clock once the recovery is verified and the blobs are written, checks every signed expiry
      // against it, and commits before releasing the lock.
      return locked(async () => {
        const current = await loadState();
        checkTrustSnapshot(current, root, rootText);
        if (ts && (current.timestampSeqFloor !== ts.timestampSeq || current.timestampSha256 !== tsSha)) {
          throw new Error('staged release predates newer accepted timestamp metadata');
        }
        if (seq !== current.targetsSeqFloor || current.targetsSha256 !== targetsSha) {
          throw new Error('staged release predates newer accepted trust metadata');
        }
        if (current.quarantined[manifestSha]) throw new Error('release was quarantined');
        for (const digestHex of lengths.keys()) {
          if (verifiedBlobs[digestHex] === undefined && current.blobs[digestHex] === undefined) {
            throw new Error(`blob ${digestHex} was removed during staging; retry the update`);
          }
        }
        const result = { sequence: seq, manifest_sha256: manifestSha };
        const cached = blobStore ? Object.entries(verifiedBlobs) : [];
        for (const [digestHex, data] of Object.entries(verifiedBlobs)) {
          current.blobs[digestHex] = blobStore ? { cached: data.length } : data;
        }
        current.releases[manifestSha] = manifestText;
        if (current.active?.manifest_sha256 !== manifestSha) {
          current.fallback = await chooseRecovery(current, manifest.schema);
          current.active = result;
          current.stable = false;
          nextActivation(current);
        }
        await collect(current);
        const fresh = () => {
          const activateNow = nowSec();
          if (!Number.isSafeInteger(activateNow) || activateNow <= 0) {
            throw new Error('host clock unavailable at activation');
          }
          checkClock(activateNow, current.timeFloor, root.issuedAt, root.expiresAt, 'root');
          checkClock(activateNow, current.timeFloor, targets.issuedAt, targets.expiresAt, 'targets');
          if (ts) checkClock(activateNow, current.timeFloor, ts.issuedAt, ts.expiresAt, 'timestamp');
        };
        await saveState(current, cached.filter(([digestHex]) => current.blobs[digestHex]), fresh);
        return { ...result };
      });
    },

    async checkAndStageUpdate(url = bootstrap.origin) {
      const bundle = await fetcher(url);
      const base = new URL('./blobs/', url).toString();
      return this.applySignedBundle(bundle, { blobsBaseUrl: base });
    },
  };
}

// A tab holds a lock named for it while its document lives, so another tab's collection sees
// which pins belong to open sessions. With `liveTabs` given, the caller observes sessions.
function sessionWatch(liveTabs, prefix, tabId) {
  if (liveTabs) return { held: Promise.resolve(), live: liveTabs };
  const locks = webLocks();
  if (!locks?.query) return { held: Promise.resolve(), live: async () => null };
  const held = new Promise((resolve) => {
    locks.request(`${prefix}${tabId}`, () => {
      resolve();
      return new Promise(() => {});
    });
  });
  const live = async () => {
    const { held: names = [] } = await locks.query();
    return new Set(names.map((l) => l.name).filter((n) => n?.startsWith(prefix)).map((n) => n.slice(prefix.length)));
  };
  return { held, live };
}

// For a loader that renders the selected generation after `launch()`: errors before or within
// the stability window are crash evidence, and `firstPixel()` starts the stability window that
// ends in `markHealthy`. A page leaving for the back-forward cache keeps its attempt and its
// pin, since it may be shown again; a page that is discarded releases its pin.
export function watchBoot(client, win, { onError = (err) => console.error('ExactDelivery:', err) } = {}) {
  const guarded = (op) => (event) => {
    try {
      return Promise.resolve(op(event)).catch(onError);
    } catch (err) {
      onError(err);
      return Promise.resolve();
    }
  };
  win.addEventListener('error', guarded(() => client.markAbnormalExit()));
  win.addEventListener('unhandledrejection', guarded(() => client.markAbnormalExit()));
  win.addEventListener(
    'pagehide',
    guarded(async (event) => {
      if (event?.persisted) return;
      await client.markCleanExit();
      await client.unpin();
    }),
  );
  win.addEventListener(
    'pageshow',
    guarded(() => client.pin()),
  );
  return {
    firstPixel() {
      return guarded(async () => {
        await client.markFirstPixel();
        setTimeout(guarded(() => client.markHealthy()), STABILITY_MS);
      })();
    },
  };
}

// The page this script is attached to runs its embedded build. It selects the release and
// stages updates, and arms no staged boot attempt: no loader here runs a staged generation.
// Without the Web Locks API it stages nothing, since tabs could not serialize their writes.
export async function bootBrowserDelivery(scriptEl, { onUpdateError, lock = browserLock() } = {}) {
  const configAttr = scriptEl?.getAttribute?.('data-exact-delivery');
  if (!configAttr || !lock) return null;
  const bootstrapResp = await fetch(configAttr, { cache: 'no-store' });
  if (!bootstrapResp.ok) throw new Error(`failed to load ${configAttr}`);
  const bootstrap = await bootstrapResp.json();
  let leaseHeld = true;
  const locks = webLocks();
  if (locks) {
    await new Promise((resolve) => {
      locks.request(leaseName(bootstrap.domain, bootstrap.channel), { ifAvailable: true }, (held) => {
        leaseHeld = held !== null;
        resolve();
        if (!held) return;
        return new Promise(() => {});
      });
    });
  }
  const client = createDeliveryClient({
    bootstrap,
    storage: window.localStorage,
    hasBootLease: () => leaseHeld,
    lock,
  });
  let launched;
  try {
    launched = await client.launch({ renders: false });
  } catch (error) {
    // The browser dropped the cached blobs of a release that migrated the state past what this
    // build reads: the signed release is fetched from the origin again before the page goes on.
    if (!error?.evicted || !bootstrap.origin) throw error;
    await client.checkAndStageUpdate(bootstrap.origin);
    launched = await client.launch({ renders: false });
  }
  const update = { state: 'idle', result: null, error: null };
  const report =
    onUpdateError ?? ((err) => console.error('ExactDelivery update failed:', err));
  let checked = Promise.resolve(null);
  if (bootstrap.origin && typeof requestAnimationFrame === 'function') {
    checked = new Promise((resolve) => {
      requestAnimationFrame(() => {
        update.state = 'checking';
        client.checkAndStageUpdate(bootstrap.origin).then(
          (result) => {
            update.state = 'staged';
            update.result = result;
            resolve(result);
          },
          (err) => {
            update.state = 'failed';
            update.error = err instanceof Error ? err.message : String(err);
            report(err);
            resolve(null);
          },
        );
      });
    });
  }
  return {
    client,
    launched,
    checked,
    status() {
      return { launch: client.status(), update: { ...update } };
    },
  };
}

if (typeof document !== 'undefined') {
  const script = document.querySelector('script[data-exact-delivery]');
  if (script) {
    script.exactDelivery = bootBrowserDelivery(script).catch((err) => {
      console.error('ExactDelivery boot failed:', err);
      return null;
    });
  }
}
