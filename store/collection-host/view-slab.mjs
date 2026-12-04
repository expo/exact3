// Unified `IBSL` v1 `TypedSlab` viewport bridge for `store/collection-host` (LLP 1208 D6).
//
// Bridges `viewFrame` collection receipts and Transferable `ArrayBuffer` worker slabs
// onto `host/web-js/typed-slab.js`, preserving `(keyHash, rowRev, flags)` in the 24-byte
// `IBSL` v1 row directory so viewport consumers skip unchanged rows in O(1) without
// materializing row objects or requiring `COOP`/`COEP`.

import {
  TypedSlabView,
  compileSlabLayout,
  compileSlabSchema,
  decodeSlabObjects,
  encodeSlabObjects,
} from '../../host/web-js/typed-slab.js';
import {viewFrame} from './view-frame.mjs';

const FNV_OFFSET_64 = 0xcbf29ce484222325n;
const FNV_PRIME_64 = 0x00000100000001b3n;
const U64_MASK = 0xffffffffffffffffn;

export {compileSlabLayout, compileSlabSchema, TypedSlabView};

/**
 * Deterministic FNV-1a 64-bit hash over a collection row's wire identity bytes.
 * Matches `exact_collection_host::slab::identity_key_hash`.
 */
export function identityKeyHash(identity) {
  let h = FNV_OFFSET_64;
  for (let i = 0; i < identity.length; i++) {
    h = ((h ^ BigInt(identity[i])) * FNV_PRIME_64) & U64_MASK;
  }
  return h;
}

/**
 * Read the leading big-endian `u64` revision from a `viewFrame` wire row body.
 */
export function bodyRowRev(body) {
  if (!(body instanceof Uint8Array) || body.byteLength < 8) {
    throw new TypeError('collection row body must be at least 8 bytes');
  }
  return new DataView(body.buffer, body.byteOffset, 8).getBigUint64(0, false);
}

/**
 * Project a `viewFrame` snapshot (`{next, rows: [{identity, body}]}`) into a Transferable
 * `IBSL` v1 `TypedSlab` `ArrayBuffer`, preserving `(keyHash, rowRev, flags)` in the row directory.
 */
export function projectSnapshotToSlab(snapshot, layout, projectRow, options = null) {
  const srcRows = snapshot?.rows ?? [];
  const projected = new Array(srcRows.length);
  const metas = new Array(srcRows.length);
  for (let i = 0; i < srcRows.length; i++) {
    const src = srcRows[i];
    const rowRev = bodyRowRev(src.body);
    const keyHash = identityKeyHash(src.identity);
    projected[i] = projectRow(src, i, {keyHash, rowRev});
    metas[i] = {keyHash, rowRev, flags: 0};
  }
  const slabId = options?.slabId ?? snapshot?.next ?? 0n;
  return encodeSlabObjects(projected, layout, null, 0, 0, {slabId, metas});
}

/**
 * Open an `IBSL` v1 `ArrayBuffer` or `Uint8Array` as a zero-materialization `TypedSlabView`.
 */
export function openViewportSlab(slabBytes, layout) {
  if (slabBytes instanceof Uint8Array) {
    return new TypedSlabView(slabBytes.buffer, layout, slabBytes.byteOffset, slabBytes.byteLength);
  }
  if (slabBytes instanceof ArrayBuffer) {
    return new TypedSlabView(slabBytes, layout, 0, slabBytes.byteLength);
  }
  throw new TypeError('expected an ArrayBuffer or Uint8Array containing an IBSL v1 slab');
}

/**
 * Incrementally materialize a `TypedSlabView`, reusing cached JS objects whenever a row's
 * `(keyHash, rowRev)` directory entry is unchanged from `previousCache`.
 *
 * Returns `{rows, cache, reused, decoded}` where `reused + decoded === view.rowCount`.
 */
export function materializeViewportSlab(view, previousCache = null) {
  const nextCache = new Map();
  const rows = new Array(view.rowCount);
  let reused = 0;
  let decoded = 0;
  for (let i = 0; i < view.rowCount; i++) {
    const meta = view.rowMeta(i);
    const hit = previousCache?.get(meta.keyHash);
    if (hit && hit.rowRev === meta.rowRev && hit.flags === meta.flags) {
      rows[i] = hit.value;
      nextCache.set(meta.keyHash, hit);
      reused++;
    } else {
      const value = view.getRowObject(i);
      rows[i] = value;
      nextCache.set(meta.keyHash, {rowRev: meta.rowRev, flags: meta.flags, value});
      decoded++;
    }
  }
  return {rows, cache: nextCache, reused, decoded};
}

/**
 * Wrap a `viewFrame(source)` viewport so every accepted snapshot is projected into an
 * `IBSL` v1 `TypedSlab` (Transferable `ArrayBuffer`) with O(changed) row materialization.
 */
export function viewSlabFrame(source, layout, projectRow) {
  const frame = viewFrame(source);
  let lastSnapshot = null;
  let lastBuffer = null;
  let lastView = null;
  let cache = null;

  function sync() {
    const snap = frame.current();
    if (!snap) {
      lastSnapshot = lastBuffer = lastView = cache = null;
      return null;
    }
    if (snap !== lastSnapshot) {
      lastSnapshot = snap;
      lastBuffer = projectSnapshotToSlab(snap, layout, projectRow, {slabId: snap.next});
      lastView = new TypedSlabView(lastBuffer, layout, 0, lastBuffer.byteLength);
    }
    return lastView;
  }

  return {
    frame,
    async open(demand) {
      const receipt = await frame.open(demand);
      sync();
      return receipt;
    },
    async moveTo(demand) {
      const receipt = await frame.moveTo(demand);
      sync();
      return receipt;
    },
    async returnCredit(presentedBase) {
      const receipt = await frame.returnCredit(presentedBase);
      sync();
      return receipt;
    },
    async close() {
      lastSnapshot = lastBuffer = lastView = cache = null;
      return frame.close();
    },
    currentSlab() {
      return sync();
    },
    currentBuffer() {
      sync();
      return lastBuffer;
    },
    materialize() {
      const view = sync();
      if (!view) return {rows: [], reused: 0, decoded: 0};
      const out = materializeViewportSlab(view, cache);
      cache = out.cache;
      return {rows: out.rows, reused: out.reused, decoded: out.decoded};
    },
    decodeAll() {
      const buf = this.currentBuffer();
      return buf ? decodeSlabObjects(buf, layout) : [];
    },
  };
}
