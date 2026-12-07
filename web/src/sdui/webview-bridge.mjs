// Tier 2b hardened Web artifact iframe bridge (<= 0.4 KiB Br, `LLP 1020`, `LLP 1210.000` D7).
export function mountBridge(d, w, h, c) {
  const s = c.origin || "";
  if (s.slice(0, 8) !== "https://" || s === c.parent) throw Error("origin");
  const f = Object.assign(d.createElement("iframe"), {
    sandbox: "allow-scripts",
    referrerPolicy: "no-referrer",
    allow: "",
    src: `${s}/${c.id || ""}`,
  });
  let t0 = -1e9;
  w.addEventListener("message", (e) => {
    const m = e.source && e.source === f.contentWindow && e.data;
    if (!m) return;
    if (m.t === "r") {
      const t = (c.now || Date.now)();
      const n = w.innerHeight * 0.6 || 480;
      if (t - t0 >= 100 && m.h > 0 && m.h < 1e6) {
        t0 = t;
        f.style.height = `${m.h > n ? n : m.h < 48 ? 48 : m.h}px`;
      }
    } else if (m.t === "e" && m.g && c.actions?.includes(m.a)) {
      const b = JSON.stringify(m.p || {});
      if (b.length <= 4096) c.on?.(m.a, b);
    }
  });
  h.appendChild(f);
  return f;
}
