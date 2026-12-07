// Opt-in SDUI Web Surface Auto-Hydrator (`LLP 1210.000` D5, `P9`: 0 B on non-SDUI apps).
import { MAGIC_X3RS, MAGIC_X3WD, decodeFrame, patchRemoteDom, patchWidgetDom } from "exact-sdui/host-core";
import { WidgetCellGraph, formatNumber } from "exact-sdui/cell-graph";
import { mountChart } from "exact-sdui/chart";

export async function mountRemoteSurface(host, url, opts = {}) {
  const apply = async (res) => {
    const buf = new Uint8Array(await res.arrayBuffer());
    const frame = decodeFrame(buf, MAGIC_X3RS);
    opts.onFrame?.(frame, buf.byteLength);
    patchRemoteDom(host, frame, opts.islands || {}, async (name, digest) => {
      if (!opts.onAction) return;
      const next = await opts.onAction(name, digest);
      if (next) await apply(next);
    });
  };
  const r = await fetch(url, { headers: { Accept: "application/vnd.exact.x3rs+bin" } });
  await apply(r);
  return { reload: async (nextUrl) => apply(await fetch(nextUrl, { headers: { Accept: "application/vnd.exact.x3rs+bin" } })) };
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
