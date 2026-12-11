// Opt-in SDUI Web Surface Auto-Hydrator & Bounded Stream Demuxer
// (`LLP 1210.000` D5, `LLP 1219.001` D1 & D3, `LLP 1222.001` D2 & D3, `P9`: 0 B on non-SDUI apps).
import {
  MAGIC_X3RS,
  MAGIC_X3WD,
  applyRemoteSlotDelta,
  decodeFrame,
  patchRemoteDom,
  patchWidgetDom,
} from "exact-sdui/host-core";
import { WidgetCellGraph, formatNumber } from "exact-sdui/cell-graph";
import { mountChart } from "exact-sdui/chart";

const MAX_STREAM_FRAMES = 256;
const MAX_FIRST_PARTY_FRAME_BYTES = 1_048_576;
const MAX_FIRST_PARTY_STREAM_BYTES = 2_097_152;
const MAX_SANDBOXED_FRAME_BYTES = 131_072;
const MAX_SANDBOXED_STREAM_BYTES = 262_144;

function parseHeaderU64(raw) {
  if (raw == null) return 0n;
  const s = String(raw).trim();
  if (!/^[0-9]+$/.test(s)) throw new Error("InvalidTag");
  const v = BigInt(s);
  if (v === 0n || v > 0xffff_ffff_ffff_ffffn) throw new Error("InvalidTag");
  return v;
}

/// Bounded `[u32_le len][frame]` finite binary stream demuxer (`LLP 1219.001` D1, `LLP 1222.000` D4).
/// Refuses trailing bytes after `Frame::Done` and latches the original failure error.
export class StreamDecoder {
  constructor(expectedMagic = MAGIC_X3RS, maxStreamBytes = null) {
    this.expectedMagic = expectedMagic;
    const sandboxed = expectedMagic === MAGIC_X3WD;
    this.maxFrameBytes = sandboxed ? MAX_SANDBOXED_FRAME_BYTES : MAX_FIRST_PARTY_FRAME_BYTES;
    this.maxStreamBytes = maxStreamBytes ?? (sandboxed ? MAX_SANDBOXED_STREAM_BYTES : MAX_FIRST_PARTY_STREAM_BYTES);
    this.streamBytes = 0;
    this.framesDecoded = 0;
    this.hdr = new Uint8Array(4);
    this.hdrLen = 0;
    this.expectedLen = -1;
    this.payload = null;
    this.payloadLen = 0;
    this.sawDone = false;
    this.failErr = null;
  }

  _fail(err) {
    if (!this.failErr) this.failErr = err instanceof Error ? err : new Error(String(err));
    throw this.failErr;
  }

  push(chunk) {
    if (this.failErr) throw this.failErr;
    const u8 = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk);
    const out = [];
    let off = 0;
    while (off < u8.byteLength) {
      if (this.sawDone) this._fail(new Error("TrailingBytes"));
      if (this.expectedLen < 0) {
        const take = Math.min(4 - this.hdrLen, u8.byteLength - off);
        this.hdr.set(u8.subarray(off, off + take), this.hdrLen);
        this.hdrLen += take;
        off += take;
        if (this.hdrLen < 4) break;
        const len = (this.hdr[0] | (this.hdr[1] << 8) | (this.hdr[2] << 16) | (this.hdr[3] << 24)) >>> 0;
        this.hdrLen = 0;
        if (len === 0) this._fail(new Error("InvalidTag"));
        if (len > this.maxFrameBytes) this._fail(new Error("BudgetExceeded"));
        const nextTotal = this.streamBytes + 4 + len;
        if (nextTotal > this.maxStreamBytes || this.framesDecoded >= MAX_STREAM_FRAMES) {
          this._fail(new Error("BudgetExceeded"));
        }
        this.streamBytes = nextTotal;
        this.expectedLen = len;
        this.payload = new Uint8Array(len);
        this.payloadLen = 0;
      }
      if (this.expectedLen >= 0) {
        const take = Math.min(this.expectedLen - this.payloadLen, u8.byteLength - off);
        this.payload.set(u8.subarray(off, off + take), this.payloadLen);
        this.payloadLen += take;
        off += take;
        if (this.payloadLen === this.expectedLen) {
          const raw = this.payload;
          this.expectedLen = -1;
          this.payload = null;
          this.payloadLen = 0;
          try {
            const frame = decodeFrame(raw, this.expectedMagic);
            if (frame.tag === 7) this.sawDone = true;
            this.framesDecoded += 1;
            out.push({ frame, bytes: raw.byteLength });
          } catch (e) {
            this._fail(e);
          }
        }
      }
    }
    return out;
  }

  finish() {
    if (this.failErr) throw this.failErr;
    if (this.hdrLen !== 0 || this.expectedLen >= 0 || !this.sawDone) {
      this._fail(new Error("Truncated"));
    }
  }
}

async function readChunkWithTimeout(reader, timeoutMs) {
  if (!timeoutMs || timeoutMs <= 0) return reader.read();
  let timer = null;
  try {
    return await Promise.race([
      reader.read(),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error("StreamTimeout")), timeoutMs);
      }),
    ]);
  } finally {
    if (timer) clearTimeout(timer);
  }
}

async function readResponseBounded(res, maxBytes) {
  const cl = res.headers?.get?.("content-length");
  if (cl != null && Number(cl) > maxBytes) {
    await res.body?.cancel?.().catch(() => {});
    throw new Error("BudgetExceeded");
  }
  if (res.body && typeof res.body.getReader === "function") {
    const reader = res.body.getReader();
    const chunks = [];
    let total = 0;
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        if (!value || !value.byteLength) continue;
        total += value.byteLength;
        if (total > maxBytes) {
          await reader.cancel().catch(() => {});
          throw new Error("BudgetExceeded");
        }
        chunks.push(value);
      }
    } finally {
      reader.releaseLock();
    }
    const out = new Uint8Array(total);
    let off = 0;
    for (const c of chunks) {
      out.set(c, off);
      off += c.byteLength;
    }
    return out;
  }
  const buf = new Uint8Array(await res.arrayBuffer());
  if (buf.byteLength > maxBytes) throw new Error("BudgetExceeded");
  return buf;
}

function validateStagedDeltas(deltas, target) {
  for (const d of deltas) {
    if (d.frame.patches.length > 64) throw new Error("BudgetExceeded");
    for (const [idx] of d.frame.patches) {
      const nd = Array.isArray(target) ? target[idx] : target?.get?.(idx);
      if (!nd || ![4, 5, 6, 129].includes(nd.kind)) throw new Error("InvalidTag");
    }
  }
}

export async function mountRemoteSurface(host, url, opts = {}) {
  let streamGen = 0;
  let activeAbort = null;
  let actionCounter = 0;
  let inFlightAction = null;
  const chunkTimeoutMs = opts.chunkTimeoutMs ?? 15000;
  const actionOpts = {
    envelopeDigest: opts.envelopeDigest ?? null,
    allowedActions: opts.allowedActions ?? null,
  };

  const makeHeaders = (extra = {}) => {
    const h = {
      Accept: "application/vnd.exact.x3rs+stream, application/vnd.exact.x3rs+bin",
      ...extra,
    };
    if (opts.envelopeDigest != null) {
      h["Accept-Exact-Envelope"] = String(opts.envelopeDigest);
    }
    if (host._x3state?.hasSkeleton) {
      h["X-Exact-Skeleton-Id"] = String(host._x3state.skeletonId);
      if (host._x3state.pushEpoch) h["X-Exact-Push-Epoch"] = String(host._x3state.pushEpoch);
      h["X-Exact-Last-Seq"] = String(host._x3state.lastSeq ?? 0n);
    }
    return h;
  };

  const handleAction = async (name, digest, btn) => {
    if (!opts.onAction || inFlightAction) return;
    const key = `x3-act-${++actionCounter}`;
    const gen = ++streamGen;
    if (activeAbort) activeAbort.abort();
    const abort = new AbortController();
    activeAbort = abort;
    inFlightAction = { key, btn, streamGen: gen };
    if (btn) {
      btn.setAttribute("aria-busy", "true");
      btn.disabled = true;
    }
    try {
      const next = await opts.onAction(name, digest, {
        idempotencyKey: key,
        skeletonId: host._x3state?.hasSkeleton ? String(host._x3state.skeletonId) : null,
        signal: abort.signal,
        headers: makeHeaders({ "Idempotency-Key": key }),
      });
      if (next && gen === streamGen) {
        await applyResponse(next, gen);
      }
    } finally {
      if (btn) {
        btn.removeAttribute("aria-busy");
        btn.disabled = false;
      }
      if (inFlightAction?.key === key) inFlightAction = null;
    }
  };

  const applyFrame = (frame, bytes, epoch = 0n) => {
    if (frame.tag === 1) {
      if (opts.envelopeDigest != null && frame.digest !== BigInt(opts.envelopeDigest)) {
        throw new Error("ProfileMismatch");
      }
      opts.onFrame?.(frame, bytes);
      return false;
    }
    if (frame.tag === 2) {
      opts.onFrame?.(frame, bytes);
      patchRemoteDom(host, frame, opts.islands || {}, handleAction, actionOpts);
      if (host._x3state) {
        host._x3state.lastSeq = 0n;
        if (epoch) host._x3state.pushEpoch = epoch;
      }
      return true;
    }
    if (frame.tag === 3) {
      const changed = applyRemoteSlotDelta(host, frame);
      if (changed) opts.onFrame?.(frame, bytes);
      return changed;
    }
    if (frame.tag === 7) {
      if (!host._x3state?.hasSkeleton || host._x3state.skeletonId !== frame.skeletonId) {
        throw new Error("InvalidTag");
      }
      opts.onFrame?.(frame, bytes);
      return false;
    }
    return false;
  };

  const applyResponse = async (res, gen) => {
    const ct = (res.headers?.get?.("content-type") || "").toLowerCase();
    const respEpoch = res.headers?.get?.("x-exact-push-epoch")
      ? parseHeaderU64(res.headers.get("x-exact-push-epoch"))
      : 0n;
    if (ct.includes("application/vnd.exact.x3rs+stream")) {
      const dec = new StreamDecoder(MAGIC_X3RS);
      let stagedInit = null;
      let stagedSkel = null;
      const stagedDeltas = [];
      let doneItem = null;
      const stageItem = (item) => {
        const { frame } = item;
        if (frame.tag === 1) {
          if (opts.envelopeDigest != null && frame.digest !== BigInt(opts.envelopeDigest)) {
            throw new Error("ProfileMismatch");
          }
          stagedInit = item;
        } else if (frame.tag === 2) {
          stagedSkel = item;
          stagedDeltas.length = 0;
        } else if (frame.tag === 3) {
          const targetId = stagedSkel
            ? stagedSkel.frame.skeletonId
            : (host._x3state?.hasSkeleton ? host._x3state.skeletonId : null);
          if (targetId == null || frame.skeletonId !== targetId) {
            throw new Error("InvalidTag");
          }
          if (stagedDeltas.length >= MAX_STREAM_FRAMES) throw new Error("BudgetExceeded");
          stagedDeltas.push(item);
        } else if (frame.tag === 7) {
          const targetId = stagedSkel
            ? stagedSkel.frame.skeletonId
            : (host._x3state?.hasSkeleton ? host._x3state.skeletonId : null);
          if (targetId == null || frame.skeletonId !== targetId) {
            throw new Error("InvalidTag");
          }
          doneItem = item;
        }
      };
      if (res.body && typeof res.body.getReader === "function") {
        const reader = res.body.getReader();
        try {
          for (;;) {
            const { value, done } = await readChunkWithTimeout(reader, chunkTimeoutMs);
            if (gen !== streamGen) {
              await reader.cancel().catch(() => {});
              return;
            }
            if (done) break;
            if (value) {
              for (const item of dec.push(value)) stageItem(item);
            }
          }
          dec.finish();
        } finally {
          reader.releaseLock();
        }
      } else {
        const buf = await readResponseBounded(res, MAX_FIRST_PARTY_STREAM_BYTES);
        if (gen !== streamGen) return;
        for (const item of dec.push(buf)) stageItem(item);
        dec.finish();
      }
      if (gen !== streamGen) return;
      if (!doneItem) throw new Error("Truncated");
      // Pre-validate every staged delta against the target skeleton BEFORE mutating DOM or epoch.
      const deltaTarget = stagedSkel ? stagedSkel.frame.nodes : host._x3state?.nodes;
      validateStagedDeltas(stagedDeltas, deltaTarget);
      if (stagedInit) opts.onFrame?.(stagedInit.frame, stagedInit.bytes);
      if (stagedSkel) {
        opts.onFrame?.(stagedSkel.frame, stagedSkel.bytes);
        patchRemoteDom(host, stagedSkel.frame, opts.islands || {}, handleAction, actionOpts);
        if (host._x3state) {
          host._x3state.lastSeq = 0n;
          if (respEpoch) host._x3state.pushEpoch = respEpoch;
        }
      }
      for (const d of stagedDeltas) {
        const changed = applyRemoteSlotDelta(host, d.frame);
        if (changed) opts.onFrame?.(d.frame, d.bytes);
      }
      if (!stagedSkel && respEpoch && host._x3state) {
        host._x3state.pushEpoch = respEpoch;
      }
      opts.onFrame?.(doneItem.frame, doneItem.bytes);
      return;
    }
    const buf = await readResponseBounded(res, MAX_FIRST_PARTY_FRAME_BYTES);
    if (gen !== streamGen) return;
    const frame = decodeFrame(buf, MAGIC_X3RS);
    applyFrame(frame, buf.byteLength, respEpoch);
  };

  const load = async (targetUrl) => {
    const gen = ++streamGen;
    if (activeAbort) activeAbort.abort();
    const abort = new AbortController();
    activeAbort = abort;
    const fetchFn = opts.fetch || fetch;
    const r = await fetchFn(targetUrl, {
      headers: makeHeaders(),
      signal: abort.signal,
    });
    if (gen === streamGen) await applyResponse(r, gen);
  };

  await load(url);
  let pushHandle = null;
  if (opts.pushUrl) {
    pushHandle = subscribeRemotePush(host, opts.pushUrl, {
      ...opts,
      handleAction,
    });
  }
  return {
    reload: (nextUrl) => load(nextUrl),
    subscribePush: (nextPushUrl) => {
      pushHandle?.cancel();
      pushHandle = subscribeRemotePush(host, nextPushUrl, {
        ...opts,
        handleAction,
      });
      return pushHandle;
    },
    cancel: () => {
      streamGen += 1;
      if (activeAbort) activeAbort.abort();
      activeAbort = null;
      pushHandle?.cancel();
      pushHandle = null;
    },
  };
}

/// Persistent binary `[u32_le len][frame]` `X3RS` push subscriber with:
/// - `X-Exact-Push-Epoch` + `X-Exact-Skeleton-Id` + `BigInt` `X-Exact-Last-Seq` resume headers
/// - `Frame::Done`-delimited staged cold-sync transactions (interrupted checkpoints never advance state)
/// - Complete-record stall watchdog (`stallTimeoutMs = 30000`, reset ONLY on complete frame or 4-byte keepalive)
/// - Progress-gated exponential reconnect backoff (`250..maxBackoffMs`, `LLP 1222.001` D2 & D3).
export function subscribeRemotePush(host, pushUrl, opts = {}) {
  let closed = false;
  let activeAbort = null;
  let reconnectTimer = null;
  let backoffMs = opts.initialBackoffMs ?? 250;
  const baseBackoffMs = opts.initialBackoffMs ?? 250;
  const maxBackoffMs = opts.maxBackoffMs ?? 8000;
  const stallTimeoutMs = opts.stallTimeoutMs ?? 30000;
  const fetchFn = opts.fetch || fetch;
  const setT = opts.setTimer || setTimeout;
  const clearT = opts.clearTimer || clearTimeout;
  const actionOpts = {
    envelopeDigest: opts.envelopeDigest ?? null,
    allowedActions: opts.allowedActions ?? null,
  };
  let highest = {
    epoch: host._x3state?.pushEpoch ?? 0n,
    skeletonId: host._x3state?.hasSkeleton ? host._x3state.skeletonId : 0n,
    seq: host._x3state?.hasSkeleton ? (host._x3state.lastSeq ?? 0n) : 0n,
  };

  const recordProgress = (epoch, skeletonId, seq) => {
    if (epoch !== highest.epoch || skeletonId !== highest.skeletonId || seq > highest.seq) {
      highest = { epoch, skeletonId, seq };
      backoffMs = baseBackoffMs;
    }
  };

  const connect = async () => {
    if (closed) return;
    const abort = new AbortController();
    activeAbort = abort;
    const headers = { Accept: "application/vnd.exact.x3rs+stream" };
    if (opts.envelopeDigest != null) headers["Accept-Exact-Envelope"] = String(opts.envelopeDigest);
    if (host._x3state?.hasSkeleton) {
      headers["X-Exact-Skeleton-Id"] = String(host._x3state.skeletonId);
      if (host._x3state.pushEpoch) headers["X-Exact-Push-Epoch"] = String(host._x3state.pushEpoch);
      headers["X-Exact-Last-Seq"] = String(host._x3state.lastSeq ?? 0n);
    }
    let stallTimer = null;
    let activeReader = null;
    let stalled = false;
    const clearStall = () => {
      if (stallTimer != null) {
        clearT(stallTimer);
        stallTimer = null;
      }
    };
    const triggerStall = () => {
      stalled = true;
      abort.abort();
      activeReader?.cancel?.().catch(() => {});
    };
    const armStall = () => {
      clearStall();
      if (stallTimeoutMs > 0) {
        stallTimer = setT(() => {
          stallTimer = null;
          triggerStall();
        }, stallTimeoutMs);
      }
    };
    try {
      // Arm the stall watchdog before fetch() so stalled HTTP headers are also bounded.
      armStall();
      const res = await fetchFn(pushUrl, { headers, signal: abort.signal });
      if (stalled) throw new Error("StreamTimeout");
      if (!res.ok || !res.body || typeof res.body.getReader !== "function") {
        throw new Error(`PushStatus:${res.status}`);
      }
      const rawEpoch = res.headers?.get?.("x-exact-push-epoch");
      const connEpoch = rawEpoch ? parseHeaderU64(rawEpoch) : (host._x3state?.pushEpoch ?? 0n);
      opts.onPushConnect?.();
      const reader = res.body.getReader();
      activeReader = reader;
      armStall();

      let hdr = new Uint8Array(4);
      let hdrLen = 0;
      let expected = -1;
      let payload = null;
      let payloadLen = 0;
      let staged = null;

      try {
        for (;;) {
          const { value, done } = await reader.read();
          if (stalled) throw new Error("StreamTimeout");
          if (closed || done) break;
          if (!value) continue;
          let off = 0;
          while (off < value.byteLength) {
            if (expected < 0) {
              const take = Math.min(4 - hdrLen, value.byteLength - off);
              hdr.set(value.subarray(off, off + take), hdrLen);
              hdrLen += take;
              off += take;
              if (hdrLen < 4) break;
              const len = (hdr[0] | (hdr[1] << 8) | (hdr[2] << 16) | (hdr[3] << 24)) >>> 0;
              hdrLen = 0;
              if (len === 0) {
                // 4-byte keepalive ping: reset stall watchdog & backoff cleanly.
                armStall();
                backoffMs = baseBackoffMs;
                opts.onKeepalive?.();
                continue;
              }
              if (len > MAX_FIRST_PARTY_FRAME_BYTES) throw new Error("BudgetExceeded");
              expected = len;
              payload = new Uint8Array(len);
              payloadLen = 0;
            }
            if (expected >= 0) {
              const take = Math.min(expected - payloadLen, value.byteLength - off);
              payload.set(value.subarray(off, off + take), payloadLen);
              payloadLen += take;
              off += take;
              if (payloadLen === expected) {
                const raw = payload;
                expected = -1;
                payload = null;
                payloadLen = 0;
                const frame = decodeFrame(raw, MAGIC_X3RS);
                // Complete valid frame decoded -> reset stall watchdog.
                armStall();
                if (frame.tag === 1) {
                  if (opts.envelopeDigest != null && frame.digest !== BigInt(opts.envelopeDigest)) {
                    throw new Error("ProfileMismatch");
                  }
                  staged = { init: { frame, bytes: raw.byteLength }, skeleton: null, deltas: [], epoch: connEpoch };
                } else if (frame.tag === 2) {
                  staged = {
                    init: staged?.init ?? null,
                    skeleton: { frame, bytes: raw.byteLength },
                    deltas: [],
                    epoch: connEpoch,
                  };
                } else if (frame.tag === 3) {
                  if (staged) {
                    if (!staged.skeleton || staged.skeleton.frame.skeletonId !== frame.skeletonId) {
                      throw new Error("InvalidTag");
                    }
                    if (staged.deltas.length >= 256) throw new Error("BudgetExceeded");
                    staged.deltas.push({ frame, bytes: raw.byteLength });
                  } else {
                    const changed = applyRemoteSlotDelta(host, frame);
                    if (changed && host._x3state) {
                      if (connEpoch) host._x3state.pushEpoch = connEpoch;
                      recordProgress(host._x3state.pushEpoch, host._x3state.skeletonId, host._x3state.lastSeq);
                      opts.onFrame?.(frame, raw.byteLength);
                    }
                  }
                } else if (frame.tag === 7) {
                  if (!staged?.skeleton || staged.skeleton.frame.skeletonId !== frame.skeletonId) {
                    throw new Error("InvalidTag");
                  }
                  // Pre-validate every staged delta against the staged skeleton before mutating DOM
                  // or advancing pushEpoch so a failing checkpoint never leaves partial state.
                  validateStagedDeltas(staged.deltas, staged.skeleton.frame.nodes);
                  if (staged.init) opts.onFrame?.(staged.init.frame, staged.init.bytes);
                  opts.onFrame?.(staged.skeleton.frame, staged.skeleton.bytes);
                  patchRemoteDom(
                    host,
                    staged.skeleton.frame,
                    opts.islands || {},
                    opts.handleAction || null,
                    actionOpts,
                  );
                  if (host._x3state) {
                    host._x3state.lastSeq = 0n;
                  }
                  for (const d of staged.deltas) {
                    const changed = applyRemoteSlotDelta(host, d.frame);
                    if (changed) opts.onFrame?.(d.frame, d.bytes);
                  }
                  if (host._x3state) {
                    host._x3state.pushEpoch = staged.epoch;
                    recordProgress(host._x3state.pushEpoch, host._x3state.skeletonId, host._x3state.lastSeq);
                  }
                  opts.onFrame?.(frame, raw.byteLength);
                  staged = null;
                }
              }
            }
          }
        }
        if (stalled) throw new Error("StreamTimeout");
      } finally {
        clearStall();
        activeReader = null;
        reader.releaseLock();
      }
    } catch (e) {
      clearStall();
      if (!closed) opts.onPushError?.(e);
    } finally {
      clearStall();
      if (activeAbort === abort) activeAbort = null;
      if (activeReader) {
        try { activeReader.releaseLock(); } catch {}
        activeReader = null;
      }
    }
    if (!closed) {
      const wait = backoffMs;
      backoffMs = Math.min(backoffMs * 2, maxBackoffMs);
      opts.onBackoffScheduled?.(wait);
      reconnectTimer = setT(connect, wait);
    }
  };

  void connect();
  return {
    cancel: () => {
      closed = true;
      if (reconnectTimer != null) clearT(reconnectTimer);
      reconnectTimer = null;
      if (activeAbort) activeAbort.abort();
      activeAbort = null;
    },
  };
}

export async function mountWidgetSurface(host, url, opts = {}) {
  const fetchFn = opts.fetch || fetch;
  const r = await fetchFn(url, { headers: { Accept: "application/vnd.exact.x3wd+bin" } });
  const buf = await readResponseBounded(r, MAX_SANDBOXED_FRAME_BYTES);
  const sk = decodeFrame(buf, MAGIC_X3WD);
  const graph = new WidgetCellGraph(sk);
  host._x3arena = opts.arenaId || 100;
  opts.onFrame?.(sk, buf.byteLength);
  patchWidgetDom(host, sk, graph, opts.onEvent || null, {
    mountChart,
    formatNumber,
    onError: opts.onError,
  });
  return { skeleton: sk, graph };
}

export function observeSduiSurfaces(doc, handlers, onRoute) {
  const mounts = new Map();
  let syncing = false;
  const sync = () => {
    if (syncing) return;
    syncing = true;
    try {
      onRoute?.();
      for (const [key, entry] of [...mounts.entries()]) {
        if (!entry.surface.isConnected) {
          entry.cancelled = true;
          entry.cleanup?.();
          entry.cleanup = null;
          entry.host.remove();
          mounts.delete(key);
        } else {
          entry.onRoute?.();
        }
      }
      for (const [key, fn] of handlers) {
        const surface = doc.querySelector(`[data-testid="${key}"]`);
        if (surface && !mounts.has(key)) {
          const host = doc.createElement("div");
          host.className = "sdui-mount";
          host.setAttribute("data-sdui-mount", key);
          surface.hidden = true;
          surface.insertAdjacentElement("afterend", host);
          const entry = { surface, host, cleanup: null, onRoute: null, cancelled: false };
          mounts.set(key, entry);
          Promise.resolve()
            .then(() => fn(host, entry))
            .then(
              (ret) => {
                if (typeof ret === "function" && !entry.cleanup) entry.cleanup = ret;
                if (entry.cancelled) {
                  const clean = entry.cleanup;
                  entry.cleanup = null;
                  clean?.();
                }
              },
              (e) => console.error(`SDUI mount failed (${key}):`, e),
            );
        }
      }
    } finally {
      syncing = false;
    }
  };
  new MutationObserver(sync).observe(doc.body, { childList: true, subtree: true });
  window.addEventListener("popstate", sync);
  window.navigation?.addEventListener("navigatesuccess", sync);
  sync();
}
