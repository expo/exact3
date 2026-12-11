// Live Web showcase driver for apps/sdui-demo (`LLP 1210.000`, `LLP 1020`).
// Delegates frame decode, DOM patching, and SPA surface lifecycle to `exact-sdui/surface-host`.
import {
  mountRemoteSurface,
  mountWidgetSurface,
  observeSduiSurfaces,
} from "exact-sdui/surface-host";
import { mountMath } from "exact-sdui/math";
import { mountDiagram } from "exact-sdui/diagram";
import { mountBridge } from "exact-sdui/webview-bridge";

let metaCache = null;

async function getMeta() {
  if (!metaCache) metaCache = await (await fetch("/api/meta")).json();
  return metaCache;
}

function activeSectionFromPath(pathname) {
  const m = pathname.match(/^\/section\/([^/?#]+)/);
  return m ? decodeURIComponent(m[1]) : "overview";
}

function markActiveLinks() {
  const path = window.location.pathname;
  for (const a of document.querySelectorAll("nav a")) {
    const href = a.getAttribute("href");
    if (href === path || (path.startsWith("/section/") && href === "/")) {
      a.setAttribute("aria-current", "page");
    } else {
      a.removeAttribute("aria-current");
    }
  }
}

async function setupRemoteFeed(host, entry) {
  let section = activeSectionFromPath(window.location.pathname);
  const badge = Object.assign(document.createElement("div"), { className: "sdui-meta" });
  badge.setAttribute("data-testid", "x3rs-meta");
  const content = document.createElement("div");
  content.setAttribute("data-testid", "x3rs-content");
  host.replaceChildren(badge, content);

  const islands = {
    NoteScratchpad(islandHost) {
      let localCount = 0;
      const box = Object.assign(document.createElement("div"), { className: "sdui-island" });
      const title = Object.assign(document.createElement("div"), {
        className: "sdui-island-title",
        textContent: "Client Island: NoteScratchpad (state survives X3RS server refreshes)",
      });
      const slot = document.createElement("div");
      slot.setAttribute("data-exact-island-slot", "scratch");
      const row = Object.assign(document.createElement("div"), { className: "sdui-island-row" });
      const input = Object.assign(document.createElement("input"), {
        type: "text",
        placeholder: "Type local notes — survives server refresh...",
      });
      input.setAttribute("aria-label", "Client island local scratchpad");
      input.setAttribute("data-testid", "island-draft");
      const btn = Object.assign(document.createElement("button"), {
        type: "button",
        className: "secondary",
        textContent: "Local clicks: 0",
      });
      btn.setAttribute("data-testid", "island-counter-btn");
      btn.addEventListener("click", () => {
        btn.textContent = `Local clicks: ${++localCount}`;
      });
      row.append(input, btn);
      box.append(title, slot, row);
      islandHost.appendChild(box);
    },
  };

  const meta = await getMeta().catch(() => ({}));
  if (entry.cancelled) return;
  const envelopeDigest = meta?.envelopeDigest ? BigInt(meta.envelopeDigest) : null;
  const ctrl = await mountRemoteSurface(content, `/api/screen?section=${encodeURIComponent(section)}`, {
    islands,
    envelopeDigest,
    allowedActions: ["bump_counter", "refresh_feed", "toggle_unknown"],
    pushUrl: `/api/stream?section=${encodeURIComponent(section)}`,
    onFrame: (frame, bytes) => {
      if (frame.tag === 2) {
        badge.textContent = `X3RS binary frame: ${bytes} bytes | section=${section} | version=v${frame.version}`;
      } else if (frame.tag === 3) {
        badge.textContent = `X3RS SlotDelta patch: ${bytes} bytes (seq=${frame.seq}, ${frame.patches.length} slots in-place) | section=${section}`;
      }
    },
    onAction: (name, _digest, ctx) =>
      fetch(`/api/action?name=${encodeURIComponent(name)}&section=${encodeURIComponent(section)}`, {
        method: "POST",
        headers: ctx?.headers || { Accept: "application/vnd.exact.x3rs+stream, application/vnd.exact.x3rs+bin" },
        signal: ctx?.signal,
      }),
  });

  if (entry.cancelled) {
    ctrl.cancel();
    return;
  }
  entry.cleanup = () => ctrl.cancel();
  entry.onRoute = () => {
    const next = activeSectionFromPath(window.location.pathname);
    if (next !== section) {
      section = next;
      ctrl.reload(`/api/screen?section=${encodeURIComponent(section)}`);
      ctrl.subscribePush(`/api/stream?section=${encodeURIComponent(section)}`);
    }
  };
}

async function setupMortgage(host) {
  const badge = Object.assign(document.createElement("div"), { className: "sdui-meta" });
  badge.setAttribute("data-testid", "mortgage-meta");
  const body = document.createElement("div");
  body.setAttribute("data-testid", "mortgage-body");
  host.replaceChildren(badge, body);
  await mountWidgetSurface(body, "/api/widget/mortgage", {
    arenaId: 100,
    onFrame: (_sk, bytes) => {
      badge.textContent = `X3WD binary frame: ${bytes} bytes | HTTP fetches: 1 (0 on slider drag / chart scrub)`;
    },
  });
}

async function setupQuiz(host) {
  const badge = Object.assign(document.createElement("div"), { className: "sdui-meta" });
  badge.setAttribute("data-testid", "quiz-meta");
  const body = document.createElement("div");
  body.setAttribute("data-testid", "quiz-body");
  const log = Object.assign(document.createElement("div"), {
    className: "sdui-log",
    textContent: "WidgetEvent channel idle (gesture-gated, <= 4 KiB).",
  });
  log.setAttribute("data-testid", "quiz-event-log");
  host.replaceChildren(badge, body, log);
  await mountWidgetSurface(body, "/api/widget/quiz", {
    arenaId: 200,
    onFrame: (_sk, bytes) => {
      badge.textContent = `X3WD binary frame: ${bytes} bytes | pure State Cell transitions`;
    },
    onEvent: (action, payload) => {
      log.textContent = `Received gesture-gated WidgetEvent: action=${action} payload=${payload}`;
    },
  });
}

async function setupMathDiagram(host) {
  const data = await (await fetch("/api/widget/math-diagram")).json();
  const badge = Object.assign(document.createElement("div"), {
    className: "sdui-meta",
    textContent: `Math AST wire: ${data.mathWireBytes} B | Native rule vector: ${data.mathRuleVectorBytes} B | Diagram vector: ${data.diagram.nativeVectorBytes} B`,
  });
  badge.setAttribute("data-testid", "math-diagram-meta");
  const mathBox = Object.assign(document.createElement("div"), { className: "sdui-math-box" });
  mathBox.setAttribute("data-testid", "math-rendered");
  mountMath(document, mathBox, data.mathAst, "block");
  const diagBox = document.createElement("div");
  diagBox.setAttribute("data-testid", "diagram-rendered");
  mountDiagram(document, diagBox, data.diagram);
  host.replaceChildren(badge, mathBox, diagBox);
}

async function setupArtifact(host, entry) {
  const meta = await getMeta();
  let activeFrame = null;
  let activeListener = null;

  const badge = Object.assign(document.createElement("div"), { className: "sdui-meta" });
  badge.setAttribute("data-testid", "artifact-status");
  const controls = document.createElement("div");
  const openBtn = Object.assign(document.createElement("button"), {
    type: "button",
    textContent: "Open Jailed Canvas Sandbox",
  });
  openBtn.setAttribute("data-testid", "artifact-open-btn");
  const probeBtn = Object.assign(document.createElement("button"), {
    type: "button",
    className: "secondary",
    textContent: "Verify mountBridge Origin Refusals",
  });
  probeBtn.setAttribute("data-testid", "artifact-origin-probe-btn");
  const closeBtn = Object.assign(document.createElement("button"), {
    type: "button",
    className: "secondary",
    textContent: "Dismiss Sandbox",
  });
  closeBtn.setAttribute("data-testid", "artifact-close-btn");
  const frameHost = document.createElement("div");
  frameHost.setAttribute("data-testid", "artifact-frame-host");
  const log = Object.assign(document.createElement("div"), {
    className: "sdui-log",
    textContent: "No sandbox mounted. Click 'Open Jailed Canvas Sandbox' to launch on separate origin.",
  });
  log.setAttribute("data-testid", "artifact-log");

  const updateStatus = () => {
    badge.textContent = `Live sandbox iframes: ${activeFrame ? 1 : 0} | Sandbox origin: ${meta.sandboxOrigin}`;
  };
  const dismiss = () => {
    if (activeListener) window.removeEventListener("message", activeListener);
    activeListener = null;
    frameHost.replaceChildren();
    activeFrame = null;
    updateStatus();
  };
  entry.cleanup = dismiss;

  openBtn.addEventListener("click", () => {
    dismiss();
    const allowedActions = ["artifact_checkpoint", "artifact_jail_probe"];
    if (meta.sandboxOrigin.startsWith("https://")) {
      activeFrame = mountBridge(document, window, frameHost, {
        parent: window.location.origin,
        origin: meta.sandboxOrigin,
        id: "artifact/pendulum",
        actions: allowedActions,
        on: (action, payload) => {
          log.textContent = `Host received verified WidgetEvent: action=${action} payload=${payload}`;
        },
      });
      activeFrame.className = "sdui-sandbox-frame";
    } else {
      const f = Object.assign(document.createElement("iframe"), {
        sandbox: "allow-scripts",
        referrerPolicy: "no-referrer",
        allow: "",
        src: `${meta.sandboxOrigin}/artifact/pendulum`,
        className: "sdui-sandbox-frame",
      });
      let t0 = -1e9;
      activeListener = (e) => {
        const m = e.source && e.source === f.contentWindow && e.data;
        if (!m) return;
        if (m.t === "r") {
          const now = Date.now();
          const maxH = window.innerHeight * 0.6 || 480;
          if (now - t0 >= 100 && m.h > 0 && m.h < 1e6) {
            t0 = now;
            f.style.height = `${m.h > maxH ? maxH : m.h < 48 ? 48 : m.h}px`;
          }
        } else if (m.t === "e" && m.g && allowedActions.includes(m.a)) {
          const body = JSON.stringify(m.p || {});
          if (body.length <= 4096) {
            log.textContent = `Host received verified WidgetEvent: action=${m.a} payload=${body}`;
          }
        }
      };
      window.addEventListener("message", activeListener);
      frameHost.appendChild(f);
      activeFrame = f;
    }
    updateStatus();
    log.textContent = `Mounted jailed iframe from ${meta.sandboxOrigin} with sandbox="allow-scripts", referrerpolicy="no-referrer", allow="".`;
  });

  probeBtn.addEventListener("click", () => {
    const results = [
      ["same-origin", window.location.origin],
      ["plaintext-http", "http://sandbox.example"],
      ["blob-url", "blob:https://sandbox.example/1"],
      ["about-blank", "about:blank"],
    ].map(([label, origin]) => {
      let refused = false;
      try {
        mountBridge(document, window, document.createElement("div"), {
          parent: window.location.origin,
          origin,
          id: "probe",
        });
      } catch (err) {
        refused = err && err.message === "origin";
      }
      return `${label}: ${refused ? "REFUSED" : "LEAKED"}`;
    });
    log.textContent = `exact-sdui/webview-bridge mountBridge guard -> ${results.join(" | ")}`;
  });

  closeBtn.addEventListener("click", () => {
    dismiss();
    log.textContent = "Sandbox dismissed (0 live iframes).";
  });

  controls.append(openBtn, probeBtn, closeBtn);
  host.replaceChildren(badge, controls, frameHost, log);
  updateStatus();
}

observeSduiSurfaces(
  document,
  [
    ["demo-remote-feed", setupRemoteFeed],
    ["demo-widget-mortgage", setupMortgage],
    ["demo-widget-quiz", setupQuiz],
    ["demo-widget-math-diagram", setupMathDiagram],
    ["demo-artifact-host", setupArtifact],
  ],
  markActiveLinks,
);
