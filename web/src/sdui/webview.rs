//! Tier 2b Web artifact iframe bridge Brotli ceiling & W1 security tests
//! (`LLP 1020`, `LLP 1210.000` D7, S5).

use crate::sdui::brotli_size;

/// Tier 2b hardened iframe bridge (`<= 0.4 KiB Br` = `410 B`).
pub const WEBVIEW_BRIDGE_MJS: &str = include_str!("webview-bridge.mjs");
pub const WEBVIEW_BRIDGE_MAX_BROTLI: usize = 410;

pub fn webview_bridge_brotli_bytes() -> usize {
    brotli_size(WEBVIEW_BRIDGE_MJS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdui::emit_module_js;
    use std::process::Command;

    #[test]
    fn seeded_webview_bridge_fits_410b_brotli_and_blocks_spoof_same_origin_and_resize_loops() {
        let br = webview_bridge_brotli_bytes();
        assert!(
            br <= WEBVIEW_BRIDGE_MAX_BROTLI,
            "webview-bridge.mjs is {br} B Br, ceiling {WEBVIEW_BRIDGE_MAX_BROTLI} B"
        );
        let emitted = emit_module_js(WEBVIEW_BRIDGE_MJS);
        for banned in [
            "allow-same-origin",
            "allow-top-navigation",
            "srcdoc",
            "innerHTML",
            "eval(",
        ] {
            assert!(
                !emitted.contains(banned),
                "webview-bridge.mjs must never emit `{banned}`"
            );
        }

        let script = r#"
import { mountBridge } from "./web/src/sdui/webview-bridge.mjs";

// Seeded same-origin or blob: sandbox origin must fail closed.
const dummyDoc = {
  createElement(tag) {
    return {
      tag, attrs: {}, style: {}, contentWindow: { id: "real-iframe" },
      setAttribute(k, v) { this.attrs[k] = v; },
      appendChild() {},
    };
  },
};
const listeners = [];
const win = {
  innerHeight: 1000,
  addEventListener(ev, fn) { listeners.push(fn); },
  removeEventListener() {},
};

for (const bad of ["https://app.example", "blob:https://sandbox.app.example/1", "about:blank", "http://sandbox.app.example"]) {
  let refused = false;
  try {
    mountBridge(dummyDoc, win, dummyDoc.createElement("div"), {
      parent: "https://app.example",
      origin: bad,
      id: "a1",
    });
  } catch (e) { refused = e.message === "origin"; }
  if (!refused) throw new Error(`Expected origin error for ${bad}`);
}

let t = 1000;
const received = [];
const iframe = mountBridge(dummyDoc, win, dummyDoc.createElement("div"), {
  parent: "https://app.example",
  origin: "https://sandbox.app.example",
  id: "sim1",
  actions: ["submit_answer"],
  now: () => t,
  on: (a, p) => received.push([a, p]),
});

// Verify hardened iframe attributes.
if (iframe.sandbox !== "allow-scripts") throw new Error("Bad sandbox attr");
if (iframe.referrerPolicy !== "no-referrer") throw new Error("Bad referrerpolicy");
if (iframe.allow !== "") throw new Error("Bad allow attr");

const onMsg = listeners[listeners.length - 1];
// Seeded postMessage spoofing (wrong e.source even with origin="null") must be ignored!
onMsg({ source: { id: "attacker" }, origin: "null", data: { t: "e", a: "submit_answer", g: true, p: { x: 1 } } });
// Seeded non-gesture on-mount/timer event must be ignored!
onMsg({ source: iframe.contentWindow, data: { t: "e", a: "submit_answer", g: false, p: { x: 2 } } });
// Seeded > 4 KiB payload must be ignored!
onMsg({ source: iframe.contentWindow, data: { t: "e", a: "submit_answer", g: true, p: { big: "a".repeat(5000) } } });
// Seeded disallowed action must be ignored!
onMsg({ source: iframe.contentWindow, data: { t: "e", a: "steal_cookie", g: true, p: {} } });
if (received.length !== 0) throw new Error(`Blocked events leaked: ${JSON.stringify(received)}`);

// Valid gesture-gated <= 4 KiB allowed event succeeds!
onMsg({ source: iframe.contentWindow, data: { t: "e", a: "submit_answer", g: true, p: { ok: 1 } } });
if (received.length !== 1) throw new Error("Valid event did not arrive");

// Unbounded resize loop: clamped strictly to <= 60% viewport (600px) and debounced (< 100 ms ignored)!
onMsg({ source: iframe.contentWindow, data: { t: "r", h: 99999 } });
if (iframe.style.height !== "600px") throw new Error(`Height not clamped to 60%: ${iframe.style.height}`);
t += 20;
onMsg({ source: iframe.contentWindow, data: { t: "r", h: 200 } });
if (iframe.style.height !== "600px") throw new Error("Resize debounce did not suppress rapid loop");
t += 120;
onMsg({ source: iframe.contentWindow, data: { t: "r", h: 250 } });
if (iframe.style.height !== "250px") throw new Error("Debounced resize after 120ms failed");
console.log("OK");
"#;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let out = Command::new("node")
            .args(["--input-type=module", "-e", script])
            .current_dir(&root)
            .output()
            .expect("node must run webview bridge verification");
        assert!(
            out.status.success(),
            "Webview bridge test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
