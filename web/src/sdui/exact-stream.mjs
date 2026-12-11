// Strict-CSP streaming slot swapper & early-island loader (<= 0.5 KiB Br).
export function startStream(doc = document, load = (s) => import(s)) {
  const root = doc.documentElement;
  const scan = () => {
    for (const tpl of root.querySelectorAll("template[data-exact-swap]")) {
      const slot = root.querySelector(`exact-slot[data-exact-slot="${tpl.getAttribute("data-exact-swap")}"]`);
      if (!slot) continue;
      if (slot._log?.length) {
        slot._coldLog = slot._log.slice();
        slot._log = null;
      }
      slot.replaceChildren(tpl.content.cloneNode(true));
      tpl.remove();
    }
    for (const el of root.querySelectorAll("[data-exact-island]")) {
      if (el.dataset.exactLoaded) continue;
      el.dataset.exactLoaded = "1";
      const s = el.getAttribute("data-exact-island");
      const log = el._coldLog || el.closest?.("exact-slot")?._coldLog || [];
      if (s) load(s).then((m) => m?.mount?.(el, log));
    }
  };
  scan();
  const Obs = doc.defaultView?.MutationObserver ?? globalThis.MutationObserver;
  const obs = Obs ? new Obs(scan) : null;
  obs?.observe(root, { childList: true, subtree: true });
  const done = () => {
    scan();
    obs?.disconnect();
  };
  if (doc.readyState === "loading") doc.addEventListener("DOMContentLoaded", done, { once: true });
  else done();
  return { scan, done };
}
if (typeof document !== "undefined" && document.documentElement) startStream(document);
