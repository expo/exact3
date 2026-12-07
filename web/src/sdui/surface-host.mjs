// Opt-in SDUI Web Surface Auto-Hydrator & Bounded Stream Demuxer
// (`LLP 1210.000` D5, `LLP 1219.001` D1 & D3, `P9`: 0 B on non-SDUI apps).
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

/// Bounded `[u32_le len][frame]` binary stream demuxer (`LLP 1219.001` D1).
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
    this.failed = false;
  }

  push(chunk) {
    if (this.failed) throw new Error("ProfileMismatch");
    const u8 = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk);
    const out = [];
    let off = 0;
    while (off < u8.byteLength) {
      if (this.expectedLen < 0) {
        const take = Math.min(4 - this.hdrLen, u8.byteLength - off);
        this.hdr.set(u8.subarray(off, off + take), this.hdrLen);
        this.hdrLen += take;
        off += take;
        if (this.hdrLen < 4) break;
        const len = (this.hdr[0] | (this.hdr[1] << 8) | (this.hdr[2] << 16) | (this.hdr[3] << 24)) >>> 0;
        this.hdrLen = 0;
        if (len === 0) {
          this.failed = true;
          throw new Error("InvalidTag");
        }
        if (len > this.maxFrameBytes) {
          this.failed = true;
          throw new Error("BudgetExceeded");
        }
        const nextTotal = this.streamBytes + 4 + len;
        if (nextTotal > this.maxStreamBytes || this.framesDecoded >= MAX_STREAM_FRAMES) {
          this.failed = true;
          throw new Error("BudgetExceeded");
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
            this.failed = true;
            throw e;
          }
        }
      }
    }
    return out;
  }

  finish() {
    if (this.failed) throw new Error("ProfileMismatch");
    if (this.hdrLen !== 0 || this.expectedLen >= 0 || !this.sawDone) {
      this.failed = true;
      throw new Error("Truncated");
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

  const applyFrame = (frame, bytes) => {
    if (frame.tag === 1) {
      if (opts.envelopeDigest != null && frame.digest !== BigInt(opts.envelopeDigest)) {
        throw new Error("ProfileMismatch");
      }
      opts.onFrame?.(frame, bytes);
      return;
    }
    if (frame.tag === 2) {
      opts.onFrame?.(frame, bytes);
      patchRemoteDom(host, frame, opts.islands || {}, handleAction, actionOpts);
      if (host._x3state) host._x3state.lastSeq = 0;
      return;
    }
    if (frame.tag === 3) {
      const seq = Number(frame.seq ?? 0);
      if (host._x3state?.hasSkeleton && host._x3state.skeletonId === frame.skeletonId) {
        if (seq > 0 && seq <= (host._x3state.lastSeq || 0)) return;
      }
      applyRemoteSlotDelta(host, frame);
      if (host._x3state && seq > 0) host._x3state.lastSeq = seq;
      opts.onFrame?.(frame, bytes);
      return;
    }
    if (frame.tag === 7) {
      if (!host._x3state?.hasSkeleton || host._x3state.skeletonId !== frame.skeletonId) {
        throw new Error("InvalidTag");
      }
      opts.onFrame?.(frame, bytes);
    }
  };

  const applyResponse = async (res, gen) => {
    const ct = (res.headers?.get?.("content-type") || "").toLowerCase();
    if (ct.includes("application/vnd.exact.x3rs+stream")) {
      const dec = new StreamDecoder(MAGIC_X3RS);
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
              for (const item of dec.push(value)) applyFrame(item.frame, item.bytes);
            }
          }
          dec.finish();
        } finally {
          reader.releaseLock();
        }
      } else {
        const buf = new Uint8Array(await res.arrayBuffer());
        if (gen !== streamGen) return;
        for (const item of dec.push(buf)) applyFrame(item.frame, item.bytes);
        dec.finish();
      }
      return;
    }
    const buf = new Uint8Array(await res.arrayBuffer());
    if (gen !== streamGen) return;
    const frame = decodeFrame(buf, MAGIC_X3RS);
    applyFrame(frame, buf.byteLength);
  };

  const load = async (targetUrl) => {
    const gen = ++streamGen;
    if (activeAbort) activeAbort.abort();
    const abort = new AbortController();
    activeAbort = abort;
    const r = await fetch(targetUrl, {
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
      onFrame: opts.onFrame,
      onAction: opts.onAction,
      handleAction,
      applyFrame,
    });
  }
  return {
    reload: (nextUrl) => load(nextUrl),
    subscribePush: (nextPushUrl) => {
      pushHandle?.cancel();
      pushHandle = subscribeRemotePush(host, nextPushUrl, {
        ...opts,
        handleAction,
        applyFrame,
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

/// Persistent binary `[u32_le len][frame]` `X3RS` push subscriber with 4-byte `0x0000_0000`
/// keepalives, `X-Exact-Skeleton-Id` + `X-Exact-Last-Seq` resume headers, and bounded
/// exponential reconnect backoff (`LLP 1220.000` D2).
export function subscribeRemotePush(host, pushUrl, opts = {}) {
  let closed = false;
  let activeAbort = null;
  let reconnectTimer = null;
  let backoffMs = 250;
  const maxBackoffMs = opts.maxBackoffMs ?? 8000;
  const actionOpts = {
    envelopeDigest: opts.envelopeDigest ?? null,
    allowedActions: opts.allowedActions ?? null,
  };

  const applyPushFrame =
    opts.applyFrame ||
    ((frame, bytes) => {
      if (frame.tag === 1) {
        if (opts.envelopeDigest != null && frame.digest !== BigInt(opts.envelopeDigest)) {
          throw new Error("ProfileMismatch");
        }
        opts.onFrame?.(frame, bytes);
      } else if (frame.tag === 2) {
        opts.onFrame?.(frame, bytes);
        patchRemoteDom(host, frame, opts.islands || {}, opts.handleAction || null, actionOpts);
        if (host._x3state) host._x3state.lastSeq = 0;
      } else if (frame.tag === 3) {
        const seq = Number(frame.seq ?? 0);
        if (host._x3state?.hasSkeleton && host._x3state.skeletonId === frame.skeletonId) {
          if (seq > 0 && seq <= (host._x3state.lastSeq || 0)) return;
        }
        applyRemoteSlotDelta(host, frame);
        if (host._x3state && seq > 0) host._x3state.lastSeq = seq;
        opts.onFrame?.(frame, bytes);
      }
    });

  const connect = async () => {
    if (closed) return;
    const abort = new AbortController();
    activeAbort = abort;
    const headers = { Accept: "application/vnd.exact.x3rs+stream" };
    if (opts.envelopeDigest != null) headers["Accept-Exact-Envelope"] = String(opts.envelopeDigest);
    if (host._x3state?.hasSkeleton) {
      headers["X-Exact-Skeleton-Id"] = String(host._x3state.skeletonId);
      if (host._x3state.lastSeq) headers["X-Exact-Last-Seq"] = String(host._x3state.lastSeq);
    }
    try {
      const res = await fetch(pushUrl, { headers, signal: abort.signal });
      if (!res.ok || !res.body || typeof res.body.getReader !== "function") {
        throw new Error(`PushStatus:${res.status}`);
      }
      backoffMs = 250;
      opts.onPushConnect?.();
      const reader = res.body.getReader();
      let hdr = new Uint8Array(4);
      let hdrLen = 0;
      let expected = -1;
      let payload = null;
      let payloadLen = 0;
      try {
        for (;;) {
          const { value, done } = await reader.read();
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
                applyPushFrame(frame, raw.byteLength);
              }
            }
          }
        }
      } finally {
        reader.releaseLock();
      }
    } catch (e) {
      if (!closed) opts.onPushError?.(e);
    } finally {
      if (activeAbort === abort) activeAbort = null;
    }
    if (!closed) {
      const wait = backoffMs;
      backoffMs = Math.min(backoffMs * 2, maxBackoffMs);
      reconnectTimer = setTimeout(connect, wait);
    }
  };

  void connect();
  return {
    cancel: () => {
      closed = true;
      if (reconnectTimer) clearTimeout(reconnectTimer);
      reconnectTimer = null;
      if (activeAbort) activeAbort.abort();
      activeAbort = null;
    },
  };
}

export async function mountWidgetSurface(host, url, opts = {}) {
  const r = await fetch(url, { headers: { Accept: "application/vnd.exact.x3wd+bin" } });
  const buf = new Uint8Array(await r.arrayBuffer());
  const sk = decodeFrame(buf, MAGIC_X3WD);
  const graph = new WidgetCellGraph(sk);
  host._x3arena = opts.arenaId || 100;
  opts.onFrame?.(sk, buf.byteLength);
  patchWidgetDom(host, sk, graph, opts.onEvent || null, { mountChart, formatNumber });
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
          entry.cleanup?.();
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
          const entry = { surface, host, cleanup: null, onRoute: null };
          mounts.set(key, entry);
          Promise.resolve(fn(host, entry)).catch((e) => console.error(`SDUI mount failed (${key}):`, e));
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
