// Runs in a real browser page under `script-src 'self'`: loads each Beta package's Web adapter,
// exercises it against the browser's own APIs, and posts every check to the loopback server.
// It imports no adapter statically, so the page's globals are read before any adapter loads.

const origin = location.origin;
const results = [];
const violations = [];
// Violations of eval are dispatched at the global, of elements at the document; both reach the window.
window.addEventListener("securitypolicyviolation", (e) => {
  violations.push(`${e.violatedDirective} ${e.blockedURI} ${e.sourceFile}:${e.lineNumber}`);
});

// Live listeners and intervals, counted from before any adapter loads.
const live = new Map();
const key = (target, type, fn, capture) => ({ target, type, fn, capture: Boolean(capture) });
const sameListener = (a, b) =>
  a.target === b.target && a.type === b.type && a.fn === b.fn && a.capture === b.capture;
const listeners = [];
const addListener = EventTarget.prototype.addEventListener;
const removeListener = EventTarget.prototype.removeEventListener;
EventTarget.prototype.addEventListener = function (type, fn, options) {
  const capture = typeof options === "boolean" ? options : options?.capture;
  const once = typeof options === "object" && options?.once;
  const entry = key(this, type, fn, capture);
  // Only an adapter's listeners count: the test driver's own input hooks are not the page's.
  const fromAdapter = /\/modules\/packages\//.test(new Error().stack ?? "");
  if (fn && fromAdapter && !listeners.some((l) => sameListener(l, entry))) {
    listeners.push(entry);
    // A once listener is live until it fires or is removed.
    const forget = () => {
      const at = listeners.indexOf(entry);
      if (at >= 0) listeners.splice(at, 1);
    };
    if (once) addListener.call(this, type, forget, { once: true, capture });
  }
  return addListener.call(this, type, fn, options);
};
EventTarget.prototype.removeEventListener = function (type, fn, options) {
  const capture = typeof options === "boolean" ? options : options?.capture;
  const entry = key(this, type, fn, capture);
  const at = listeners.findIndex((l) => sameListener(l, entry));
  if (at >= 0) listeners.splice(at, 1);
  return removeListener.call(this, type, fn, options);
};
const openChannels = new Set();
const NativeChannel = globalThis.BroadcastChannel;
const nativeClose = NativeChannel.prototype.close;
NativeChannel.prototype.close = function () {
  openChannels.delete(this);
  return nativeClose.call(this);
};
globalThis.BroadcastChannel = class BroadcastChannel extends NativeChannel {
  constructor(name) {
    super(name);
    openChannels.add(this);
  }
};
const intervals = new Set();
const nativeSetInterval = globalThis.setInterval;
const nativeClearInterval = globalThis.clearInterval;
globalThis.setInterval = function (...args) {
  const id = nativeSetInterval.apply(this, args);
  intervals.add(id);
  return id;
};
globalThis.clearInterval = function (id) {
  intervals.delete(id);
  return nativeClearInterval.call(this, id);
};
const footprint = () => ({ listeners: listeners.length, intervals: intervals.size });
const describe = (l) => `${l.target?.constructor?.name}:${l.type}`;
const baselineGlobals = new Set(Object.getOwnPropertyNames(globalThis));

function check(pkg, name, ok, detail = "") {
  results.push({ pkg, name, ok: Boolean(ok), detail: ok ? "" : String(detail) });
}
function skip(pkg, name, why) {
  results.push({ pkg, name, ok: true, skipped: why });
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const codeOf = async (run) => {
  try {
    await run();
    return "resolved";
  } catch (err) {
    return err?.code ?? err?.name ?? String(err?.message ?? err);
  }
};
const messageOf = async (run) => {
  try {
    await run();
    return "resolved";
  } catch (err) {
    return String(err?.message ?? err);
  }
};
async function action(name, arg = "") {
  const r = await fetch(`/action?name=${encodeURIComponent(name)}&arg=${encodeURIComponent(arg)}`);
  return r.json();
}
/** Runs `fn` inside a trusted click the test performs, so it holds transient user activation. */
function gesture(fn) {
  const button = document.getElementById("gesture");
  const ran = new Promise((resolve, reject) => {
    const onClick = () => {
      removeListener.call(button, "click", onClick);
      try {
        resolve(fn());
      } catch (err) {
        reject(err);
      }
    };
    addListener.call(button, "click", onClick);
  });
  return action("click", "#gesture").then(() => ran);
}
// Each package's listeners and intervals before its first module was imported.
const beforeImport = new Map();
async function load(pkg, file) {
  const before = new Set(Object.getOwnPropertyNames(globalThis));
  if (!beforeImport.has(pkg)) beforeImport.set(pkg, footprint());
  const mod = await import(`/modules/packages/${pkg}/web/${file}`);
  const added = Object.getOwnPropertyNames(globalThis).filter((n) => !before.has(n));
  check(pkg, `${file} loads with no global added`, added.length === 0, added.join(","));
  return mod;
}
/** Asserts the package's module and sessions leave the page's listeners and intervals as they
 * were before the module was imported. */
async function leavesNothing(pkg) {
  await sleep(0);
  const before = beforeImport.get(pkg);
  const after = footprint();
  check(pkg, "destroy leaves no listener or interval", after.listeners === before.listeners && after.intervals === before.intervals, `${JSON.stringify(before)} -> ${JSON.stringify(after)} ${listeners.slice(before.listeners).map(describe).join(",")}`);
}
/** The top-level box types of an ISO base media file, until the bytes stop being boxes. */
function topLevelBoxes(buffer) {
  const view = new DataView(buffer);
  const types = [];
  for (let at = 0; at + 8 <= view.byteLength; ) {
    let size = view.getUint32(at);
    if (size === 1 && at + 16 <= view.byteLength) size = Number(view.getBigUint64(at + 8));
    else if (size === 0) size = view.byteLength - at;
    if (size < 8 || size > view.byteLength - at) break;
    types.push(String.fromCharCode(...new Uint8Array(buffer, at + 4, 4)));
    at += size;
  }
  return types;
}
const engine = new URL(location.href).searchParams.get("engine");

const checks = {
  // First: an earlier check's click would leave transient activation for the unactivated read.
  async clipboard() {
    const m = await load("clipboard", "clipboard.mjs");
    const host = m.implementation({ grants: "clipboard.read\nclipboard.write", foreground: () => true });
    const bare = m.implementation({ grants: "", foreground: () => true });
    check("clipboard", "a read without user activation is refused", (await host.readText())?.error === "USER_ACTIVATION_REQUIRED");
    check("clipboard", "a write without its grant is refused", (await bare.writeText({ text: "x" }))?.error === "GRANT_DENIED");
    const text = `exact-${Math.random().toString(36).slice(2)}`;
    const wrote = await gesture(() => host.writeText({ text }));
    check("clipboard", "a write inside a click reaches the clipboard", wrote === null, JSON.stringify(wrote));
    if (engine === "chromium") {
      const read = await gesture(() => host.readText());
      check("clipboard", "a read inside a click returns what was written", read?.text === text, JSON.stringify(read));
    } else {
      skip("clipboard", "a read inside a click returns what was written", "the engine asks the user before a read");
    }
    const html = await gesture(() => host.writeHtml({ html: '<b onclick="steal()">hi</b><script>steal()</script>' }));
    check("clipboard", "written HTML loses its script and handlers", typeof html === "string" && !/script|onclick/i.test(html) && html.includes("hi"), JSON.stringify(html));
    if (engine === "chromium") {
      const pasted = await gesture(() => host.readText());
      check("clipboard", "HTML pastes as plain text", pasted?.text === "hi", JSON.stringify(pasted));
    } else {
      skip("clipboard", "HTML pastes as plain text", "the engine asks the user before a read");
    }
    host.destroy();
    bare.destroy();
    check("clipboard", "a destroyed session refuses", (await host.writeText({ text: "x" }))?.error === "SESSION_DESTROYED");
  },

  async oauth() {
    const m = await load("oauth", "oauth.mjs");
    const challenge = await m.pkceS256Challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
    check("oauth", "WebCrypto S256 challenge matches RFC 7636", challenge === "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM", challenge);
    const a = m.generateRandomToken();
    const b = m.generateRandomToken();
    check("oauth", "state tokens are 43 base64url characters and distinct", /^[A-Za-z0-9_-]{43}$/.test(a) && a !== b, `${a} ${b}`);
    check("oauth", "a short verifier is refused", (await codeOf(() => m.pkceS256Challenge("short"))) === "InvalidPkce");
    const config = (mode) => ({
      clientId: "exact-client",
      redirectUri: `${origin}/callback.html`,
      authorizationEndpoint: `${origin}/idp/authorize?mode=${mode}`,
      tokenEndpoint: `${origin}/idp/token`,
    });
    const grants = `net.fetch ${origin}\nauth.callback ${origin}/callback.html`;
    const session = m.createOAuthSession({ grants, config: config("ok") });
    const signed = await gesture(() => session.signIn({ issuer: origin }));
    const idp = await (await fetch("/idp/last")).json();
    check("oauth", "a popup sign-in redeems the code with the verifier of its S256 challenge", signed?.accessToken === "at-1" && idp.verified === true && idp.stateLength >= 43, JSON.stringify({ signed, idp }));
    session.destroy();
    check("oauth", "a destroyed session refuses sign-in", (await codeOf(() => session.signIn({ issuer: origin }))) === "SESSION_DESTROYED");
    const wrong = m.createOAuthSession({ grants, config: config("wrong-state") });
    const code = await gesture(() => codeOf(() => wrong.signIn({ issuer: origin })));
    const after = await (await fetch("/idp/last")).json();
    check("oauth", "a callback with another state is refused before the token exchange", code === "StateMismatch" && after.tokenCalls === idp.tokenCalls, `${code} ${JSON.stringify(after)}`);
    wrong.destroy();
  },

  async "auth-session"() {
    const m = await load("auth-session", "auth-session.mjs");
    check("auth-session", "https and strict loopback auth URLs pass", Boolean(m.validateAuthUrl("https://idp.example/a") && m.validateAuthUrl("http://127.0.0.1:9/a")));
    check("auth-session", "plain http and userinfo auth URLs are refused", (await codeOf(() => m.validateAuthUrl("http://idp.example/a"))) === "InvalidUrl" && (await codeOf(() => m.validateAuthUrl("https://u:p@idp.example/"))) === "InvalidUrl");
    const callback = `${origin}/callback.html`;
    const session = m.createAuthSession({ grants: `auth.callback ${callback}` });
    const state = "s".repeat(20) + Math.random().toString(36).slice(2);
    const done = await gesture(() =>
      session.openAuthSession({ url: `${origin}/idp/auth-session?state=${state}`, callback, state }),
    );
    check("auth-session", "the popup's callback resolves the sheet with its state", typeof done?.callbackUrl === "string" && done.callbackUrl.includes(`state=${state}`), JSON.stringify(done));
    const held = await gesture(() => {
      const p = session.openAuthSession({ url: `${origin}/idp/hold`, callback, state: "held-state" });
      return { p };
    });
    await sleep(200);
    session.destroy();
    const code = await Promise.race([codeOf(() => held.p), sleep(1500).then(() => "still pending")]);
    check("auth-session", "destroy ends an open sheet", code === "SESSION_DESTROYED", code);
    check("auth-session", "destroy closes the session's channel", openChannels.size === 0, openChannels.size);
    const other = m.createAuthSession({ grants: `auth.callback ${callback}` });
    check("auth-session", "a callback without its grant is refused", (await codeOf(() => other.openAuthSession({ url: `${origin}/idp/hold`, callback: `${origin}/elsewhere`, state: "x" }))) === "GrantDenied");
    other.destroy();
  },

  async "sign-in"() {
    const m = await load("sign-in", "sign-in.mjs");
    const nonce = "exact-nonce-0123456789";
    const hashed = await m.hashNonceSha256Hex(nonce);
    check("sign-in", "the nonce is hashed with WebCrypto SHA-256", hashed === "eeca764860b59420a6508a325c08b1a8d89f7e25961891c1854fe0521e08a2d3", hashed);
    const jwt = (claims) => `e30.${btoa(JSON.stringify(claims)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "")}.sig`;
    const bridge = (response) => ({ authenticate: async () => response });
    const apple = (providerBridge) => m.createAppleSignInSession({ appleClientId: "exact.app", providerBridge });
    const ok = apple(bridge({ origin, identityToken: jwt({ nonce: hashed, sub: "user-1" }) }));
    const signed = await ok.signInWithApple({ nonce });
    check("sign-in", "a token bound to the hashed nonce signs in", signed.userId === "user-1", JSON.stringify(signed));
    const spoof = apple(bridge({ origin, identityToken: jwt({ nonce: "other", sub: "user-1" }) }));
    check("sign-in", "a token with another nonce is refused", (await codeOf(() => spoof.signInWithApple({ nonce }))) === "NonceMismatch");
    const foreign = apple(bridge({ origin: "https://evil.example", identityToken: jwt({ nonce: hashed, sub: "u" }) }));
    check("sign-in", "a response from another origin is refused", (await codeOf(() => foreign.signInWithApple({ nonce }))) === "OriginMismatch");
    const hung = apple({ authenticate: () => new Promise(() => {}) });
    const pending = hung.signInWithApple({ nonce });
    await sleep(50);
    hung.destroy();
    const settled = await Promise.race([codeOf(() => pending), sleep(1000).then(() => "still pending")]);
    check("sign-in", "destroy ends an Apple sign-in the provider never answers", settled === "SESSION_DESTROYED", settled);
    for (const s of [ok, spoof, foreign]) s.destroy();
    check("sign-in", "a destroyed session refuses sign-in", (await codeOf(() => ok.signInWithApple({ nonce }))) === "SESSION_DESTROYED");

    // destroy() a growing number of microtask hops after the digest settles, so one run lands
    // between the digest's answer and the provider call.
    let lateSheets = 0;
    let destroyedRuns = 0;
    for (let hops = 0; hops < 12; hops += 1) {
      let session;
      const subtle = {
        digest(algorithm, bytes) {
          const digest = crypto.subtle.digest(algorithm, bytes);
          digest.then(() => {
            let hop = Promise.resolve();
            for (let i = 0; i < hops; i += 1) hop = hop.then(() => {});
            hop.then(() => session.destroy());
          });
          return digest;
        },
      };
      session = m.createAppleSignInSession({
        appleClientId: "exact.app",
        subtle,
        providerBridge: { authenticate: () => { if (session.isDestroyed()) lateSheets += 1; return new Promise(() => {}); } },
      });
      const ended = await Promise.race([codeOf(() => session.signInWithApple({ nonce })), sleep(1000).then(() => "still pending")]);
      if (ended === "SESSION_DESTROYED") destroyedRuns += 1;
    }
    check("sign-in", "an Apple destroy after the nonce digest settles opens no sheet", lateSheets === 0 && destroyedRuns === 12, `${lateSheets} late sheets, ${destroyedRuns} of 12 ended`);

    // Google, through its own Identity Services bridge, with the page's script double of the SDK.
    const gis = (answer) => {
      const calls = { prompts: 0, cancels: 0 };
      let callback = null;
      const id = {
        initialize: (config) => { callback = config.callback; calls.nonce = config.nonce; },
        prompt: (onMoment) => { calls.prompts += 1; answer({ callback: (r) => callback(r), onMoment, nonce: calls.nonce }); },
        cancel: () => { calls.cancels += 1; },
      };
      return { calls, window: { location, google: { accounts: { id } } } };
    };
    const google = (double, extra = {}) => m.createGoogleSignInSession({ googleClientId: "exact.web", window: double.window, ...extra });
    const answered = gis(({ callback, nonce: n }) => setTimeout(() => callback({ credential: jwt({ nonce: n, sub: "g-1" }) }), 10));
    const g = google(answered);
    const gSigned = await g.signInWithGoogle({ nonce });
    check("sign-in", "a Google token bound to the hashed nonce signs in through Identity Services", gSigned?.userId === "g-1" && answered.calls.nonce === hashed, JSON.stringify(gSigned));
    const gSpoof = google(gis(({ callback }) => setTimeout(() => callback({ credential: jwt({ nonce: "other", sub: "g-1" }) }), 10)));
    check("sign-in", "a Google token with another nonce is refused", (await codeOf(() => gSpoof.signInWithGoogle({ nonce }))) === "NonceMismatch");
    let dismissals = 1;
    const dismissing = gis(({ callback, onMoment, nonce: n }) => setTimeout(() => {
      if (dismissals-- > 0) onMoment({ isNotDisplayed: () => false, isSkippedMoment: () => false, isDismissedMoment: () => true, getDismissedReason: () => "cancel_called" });
      else callback({ credential: jwt({ nonce: n, sub: "g-2" }) });
    }, 10));
    const gRetry = google(dismissing);
    const dismissed = await codeOf(() => gRetry.signInWithGoogle({ nonce }));
    const retried = await gRetry.signInWithGoogle({ nonce }).catch((e) => e);
    check("sign-in", "a dismissed Google prompt settles and a retry signs in", dismissed === "Cancelled" && retried?.userId === "g-2", `${dismissed} ${JSON.stringify(retried?.userId ?? retried?.code)}`);
    const silent = gis(() => {});
    const gHung = google(silent);
    const gPending = gHung.signInWithGoogle({ nonce });
    await sleep(50);
    gHung.destroy();
    const gSettled = await Promise.race([codeOf(() => gPending), sleep(1000).then(() => "still pending")]);
    check("sign-in", "destroy ends a Google sign-in the prompt never answers", gSettled === "SESSION_DESTROYED" && silent.calls.cancels === 1, `${gSettled} cancels=${silent.calls.cancels}`);
    const gTimed = google(gis(() => {}), { signInTimeoutMs: 100 });
    check("sign-in", "a Google sign-in nobody answers ends at its timeout", (await Promise.race([codeOf(() => gTimed.signInWithGoogle({ nonce })), sleep(1500).then(() => "still pending")])) === "Timeout");
    for (const s of [g, gSpoof, gRetry, gTimed]) s.destroy();
    check("sign-in", "a destroyed Google session refuses sign-in", (await codeOf(() => g.signInWithGoogle({ nonce }))) === "SESSION_DESTROYED");
  },

  async "local-auth"() {
    const m = await load("local-auth", "local-auth.mjs");
    const s = m.createLocalAuthSession();
    const err = await (async () => { try { await s.authenticate(); } catch (e) { return e; } })();
    check("local-auth", "authenticate is the declared Web refusal", err?.code === "DECLARED_REFUSAL" && err.reason === m.WEB_DECLARED_REFUSAL_REASON, err?.message);
    check("local-auth", "availability is not callable", s.availability().callable === false);
    s.destroy();
    check("local-auth", "destroy marks the session", s.isDestroyed());
  },

  async "local-server"() {
    const m = await load("local-server", "local-server.mjs");
    const s = m.createLocalServerSession();
    const err = await (async () => { try { await s.bindLoopback({ host: "127.0.0.1", port: 0 }); } catch (e) { return e; } })();
    check("local-server", "bindLoopback is the declared Web refusal", err?.code === "DECLARED_REFUSAL" && err.reason === m.WEB_DECLARED_REFUSAL_REASON, err?.message);
    s.destroy();
    check("local-server", "destroy marks the session", s.isDestroyed());
  },

  async background() {
    const m = await load("background", "background.mjs");
    const s = m.createBackgroundSession({ sessionId: 3 });
    check("background", "registerSync is the declared Web refusal", (await codeOf(() => s.registerSync())) === "declared.refusal");
    check("background", "availability says unsupported", m.queryAvailability().supported === false);
    s.destroy();
    check("background", "a destroyed session says so", (await messageOf(() => s.registerSync())).includes("destroyed"));
  },

  async device() {
    const m = await load("device", "device.mjs");
    const s = m.implementation({});
    const info = await s.getInfo();
    check("device", "logical CPUs are the browser's", info.os === "web" && info.logicalCpus === navigator.hardwareConcurrency, JSON.stringify(info));
    const net = await s.getNetwork();
    check("device", "the network is the browser's", net.isInternetReachable === navigator.onLine, JSON.stringify(net));
    const seen = [];
    s.subscribeNetworkChanges((n) => seen.push(n));
    await action("offline-blip");
    await sleep(800);
    const offline = seen.findIndex((n) => n.connection === "none" && n.isInternetReachable === false);
    check("device", "going offline and back is delivered once each, coalesced", seen.length === 2 && offline === 0 && seen[1].isInternetReachable === true, JSON.stringify(seen));
    s.destroy();
    await action("offline-blip");
    await sleep(800);
    check("device", "a destroyed session hears nothing", seen.length === 2, JSON.stringify(seen));
    check("device", "a destroyed session refuses reads", (await codeOf(() => s.getInfo())) === "SESSION_DESTROYED");
  },

  async keyboard() {
    const m = await load("keyboard", "keyboard.mjs");
    const rootA = document.getElementById("root-a");
    const rootB = document.getElementById("root-b");
    const a = m.implementation({ root: rootA, foreground: () => true });
    const b = m.implementation({ root: rootB, foreground: () => true });
    await action("click", "#input-a");
    const input = document.getElementById("input-a");
    await b.dismiss();
    check("keyboard", "another session's dismiss leaves the focus", document.activeElement === input, document.activeElement?.id);
    await a.dismiss();
    check("keyboard", "the session's dismiss blurs its own input", document.activeElement !== input, document.activeElement?.id);
    const seen = [];
    a.subscribeMetrics((x) => seen.push(x));
    await action("resize", "900x500");
    await sleep(300);
    check("keyboard", "a viewport resize is delivered", seen.length >= 1, JSON.stringify(seen));
    a.destroy();
    b.destroy();
    const count = seen.length;
    await action("resize", "1000x700");
    await sleep(300);
    check("keyboard", "a destroyed session hears no resize", seen.length === count, JSON.stringify(seen));
    check("keyboard", "a destroyed session refuses", (await codeOf(() => a.dismiss())) === "SESSION_DESTROYED");
  },

  async notifications() {
    const m = await load("notifications", "notifications.mjs");
    check("notifications", "a javascript tap URL is refused", (await messageOf(() => m.validateTapUrl("javascript:alert(1)"))).includes("forbidden scheme"));
    check("notifications", "credentials in a tap URL are refused", (await messageOf(() => m.validateTapUrl("https://u:p@example.com/"))).includes("credentials"));
    let created = 0;
    class Counting extends Notification {
      constructor(...args) {
        super(...args);
        created += 1;
      }
    }
    const denied = m.createNotificationsSession({ sessionId: 1, notificationCtor: Counting });
    check("notifications", "the page starts without the notification permission", Notification.permission !== "granted", Notification.permission);
    const code = await codeOf(() => denied.scheduleLocal({ id: "r1", title: "t" }));
    check("notifications", "a reminder without the permission is refused and leaves no record", code === "PermissionDenied" && denied.scheduledIds().length === 0 && created === 0, `${code} ${JSON.stringify(denied.scheduledIds())} ${created}`);
    denied.destroy();
    await action("grant", "notifications");
    if (Notification.permission !== "granted") {
      skip("notifications", "a granted reminder is shown", `permission stays ${Notification.permission}`);
      skip("notifications", "destroy cancels a pending reminder", `permission stays ${Notification.permission}`);
    } else {
      const s = m.createNotificationsSession({ sessionId: 2, notificationCtor: Counting });
      await s.scheduleLocal({ id: "r1", title: "t", tapUrl: "https://example.com/item" });
      check("notifications", "a granted reminder is shown", created === 1 && s.scheduledIds().join() === "r1", `${created} ${s.scheduledIds()}`);
      await s.scheduleLocal({ id: "r2", title: "later", delayMs: 150 });
      s.destroy();
      await sleep(400);
      check("notifications", "destroy cancels a pending reminder", created === 1 && s.scheduledIds().length === 0, `${created}`);
    }
    // A repeating reminder that fires while the permission is revoked stops; a later grant
    // shows nothing. Its interval runs every 20 ms here.
    const repeating = m.createNotificationsSession({ sessionId: 4, notificationCtor: Counting });
    const counted = globalThis.setInterval;
    globalThis.setInterval = (fn) => counted(fn, 20);
    let scheduled;
    try {
      scheduled = await codeOf(() => repeating.scheduleLocal({ id: "rep", title: "again", delayMs: 60_000, repeats: true }));
    } finally {
      globalThis.setInterval = counted;
    }
    if (scheduled !== "resolved") {
      skip("notifications", "a repeating reminder that fires after a revoke stops and a later grant shows nothing", `permission stays ${Notification.permission}`);
    } else {
      const shownBefore = created;
      await action("revoke");
      await sleep(150);
      const stopped = repeating.scheduledIds().length === 0 && intervals.size === 0;
      await action("grant", "notifications");
      await sleep(150);
      check("notifications", "a repeating reminder that fires after a revoke stops and a later grant shows nothing", stopped && created === shownBefore && Notification.permission === "granted", `stopped=${stopped} shown ${shownBefore}->${created} ${Notification.permission}`);
    }
    repeating.destroy();
    const unable = m.createNotificationsSession({ sessionId: 5, notificationCtor: null });
    const unableCode = await codeOf(() => unable.scheduleLocal({ id: "r1", title: "t" }));
    check("notifications", "a page with neither the Notification API nor a service worker refuses a reminder", unableCode === "Unavailable" && unable.scheduledIds().length === 0, `${unableCode} ${JSON.stringify(unable.scheduledIds())}`);
    unable.destroy();
  },

  async webview() {
    const m = await load("webview", "webview.mjs");
    const allowed = ["https://frame.exact.test"];
    check("webview", "an allowlisted https URL passes", m.validateNavigationUrl("https://frame.exact.test/a", { allowedOrigins: allowed }) === "https://frame.exact.test/a");
    check("webview", "http and other origins are refused", (await messageOf(() => m.validateNavigationUrl("http://frame.exact.test/", { allowedOrigins: allowed }))).includes("require https") && (await messageOf(() => m.validateNavigationUrl("https://evil.example/", { allowedOrigins: allowed }))).includes("outside allowlist"));
    check("webview", "a top-navigation sandbox token is refused", (await messageOf(() => m.validateSandboxAttribute("allow-scripts allow-top-navigation"))).includes("refused"));
    const impl = m.implementation({ config: { allowedOrigins: allowed } });
    const refused = [];
    for (const op of ["listPartitions", "clearPartition", "deletePartition"]) {
      try { impl[op](); } catch (e) { if (e.capability === "webview.partition.admin" && e.reason === m.PARTITION_ADMIN_REFUSAL) refused.push(op); }
    }
    check("webview", "partition administration is the declared Web refusal", refused.length === 3, refused.join());
    check("webview", "a partitioned mount is refused", (await codeOf(() => impl.mount({ src: "https://frame.exact.test/a.html", partition: "p" }))) === "declared.refusal");
    const container = document.getElementById("frames");
    const loads = [];
    const frameMessage = new Promise((resolve) => {
      const onMessage = (e) => { if (e.data?.frame) { removeListener.call(window, "message", onMessage); resolve(e.data); } };
      addListener.call(window, "message", onMessage);
    });
    const view = new m.ExactWebViewElement({ implementation: impl, element: container, props: { src: "https://frame.exact.test/a.html" }, events: { emit: (n, v) => loads.push([n, v]) } });
    const frame = container.querySelector("iframe");
    check("webview", "the frame is sandboxed without same-origin", frame?.getAttribute("sandbox") === m.DEFAULT_SANDBOX && frame.getAttribute("referrerpolicy") === "no-referrer", frame?.outerHTML);
    const report = await Promise.race([frameMessage, sleep(5000).then(() => null)]);
    check("webview", "the framed page runs in an opaque origin and cannot navigate the top", report?.origin === "null" && report.topNavigation === "blocked", JSON.stringify(report));
    await sleep(100);
    check("webview", "load is emitted when the frame loads", loads.length >= 1 && loads[0][0] === "load", JSON.stringify(loads));
    check("webview", "a partitioned prop is refused", (await codeOf(() => view.setProps({ src: "https://frame.exact.test/b.html", partition: "p" }))) === "declared.refusal");
    view.destroy();
    check("webview", "destroying the view removes its frame", container.querySelectorAll("iframe").length === 0);
    impl.destroy();
    check("webview", "a destroyed session refuses mounts", (await messageOf(() => impl.mount({ src: "https://frame.exact.test/a.html" }))).includes("destroyed"));
  },

  async photos() {
    const m = await load("photos", "photos.mjs");
    const png = new File([new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10, 0])], "a.png", { type: "image/png" });
    check("photos", "a PNG file is an image", m.validatePickedFile(png).kind === "image");
    check("photos", "SVG and empty files are refused", (await messageOf(() => m.validatePickedFile(new File(["<svg/>"], "a.svg", { type: "image/svg+xml" })))).includes("unsupported") && (await messageOf(() => m.validatePickedFile(new File([], "a.png", { type: "image/png" })))).includes("outside"));
    const s = m.createPhotosSession({
      sessionId: 1,
      createInput: () => document.createElement("input"),
      createObjectURL: (f) => URL.createObjectURL(f),
      revokeObjectURL: (u) => URL.revokeObjectURL(u),
    });
    const items = await gesture(() => s.pickMedia());
    const url = items?.[0]?.objectUrl;
    const readable = url ? (await (await fetch(url)).arrayBuffer()).byteLength : -1;
    check("photos", "a picked file is staged as a readable object URL", items?.length === 1 && items[0].mimeType === "image/png" && readable === items[0].byteLength, JSON.stringify(items));
    const waiting = await gesture(() => ({ p: s.pickMedia() }));
    await sleep(100);
    s.destroy();
    check("photos", "destroy ends an open picker", (await messageOf(() => waiting.p)).includes("destroyed"));
    const revoked = await codeOf(() => fetch(url));
    check("photos", "destroy revokes the staged object URLs", revoked !== "resolved", revoked);
  },

  async media() {
    const m = await load("media", "media.mjs");
    const streams = [];
    const realGetUserMedia = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
    const mediaDevices = { getUserMedia: async (c) => { const s = await realGetUserMedia(c); streams.push(s); return s; } };
    // The browser's recorder, writing MP4 where the engine can; the driver keeps a copy of
    // each chunk it delivers.
    let recorderType = null;
    const recorded = [];
    class Recorder extends MediaRecorder {
      constructor(stream, options) {
        super(stream, MediaRecorder.isTypeSupported("audio/mp4") ? { mimeType: "audio/mp4" } : options);
        recorderType = this.mimeType;
      }
      get ondataavailable() {
        return super.ondataavailable;
      }
      set ondataavailable(fn) {
        super.ondataavailable = (e) => {
          recorded.push(e.data);
          fn?.(e);
        };
      }
    }
    const s = m.createAudioMediaSession({ mediaDevices, MediaRecorder: Recorder });
    await s.startAudioRecording();
    await sleep(300);
    const out = await s.stopAudioRecording();
    check("media", "a recording records from the browser's microphone", streams.length === 1 && out.durationMs > 0, JSON.stringify(out));
    const types = topLevelBoxes(await new Blob(recorded).arrayBuffer());
    check("media", "a recording's fragmentedMp4 agrees with the boxes the recorder wrote", recorded.length > 0 && out.fragmentedMp4 === types.includes("moof"), `${recorderType} [${types}] ${JSON.stringify(out)}`);
    check("media", "stop ends the microphone tracks", streams[0].getTracks().every((t) => t.readyState === "ended"));
    await s.startAudioRecording();
    s.destroy();
    check("media", "destroy during a recording ends its tracks", streams.length === 2 && streams[1].getTracks().every((t) => t.readyState === "ended"));
    check("media", "a destroyed session refuses", (await codeOf(() => s.startAudioRecording())) === "SESSION_DESTROYED");

    // A recorder double that writes the given MP4 boxes, read by the adapter in the page.
    const framing = async (...boxTypes) => {
      const bytes = new Uint8Array(boxTypes.length * 8);
      boxTypes.forEach((type, i) => {
        bytes[i * 8 + 3] = 8;
        for (let c = 0; c < 4; c += 1) bytes[i * 8 + 4 + c] = type.charCodeAt(c);
      });
      class Writing {
        constructor() {
          this.state = "inactive";
          this.mimeType = "audio/mp4";
        }
        start() {
          this.state = "recording";
        }
        stop() {
          this.state = "inactive";
          setTimeout(() => {
            this.ondataavailable?.({ data: new Blob([bytes.slice(0, 12)], { type: this.mimeType }) });
            this.ondataavailable?.({ data: new Blob([bytes.slice(12)], { type: this.mimeType }) });
            this.onstop?.();
          }, 0);
        }
      }
      const session = m.createAudioMediaSession({ mediaDevices, MediaRecorder: Writing });
      await session.startAudioRecording();
      const output = await session.stopAudioRecording();
      session.destroy();
      return output.fragmentedMp4;
    };
    check("media", "an MP4 recording with one moov and no moof is not fragmented MP4", (await framing("ftyp", "moov", "mdat")) === false);
    check("media", "an MP4 recording with a moof box is fragmented MP4", (await framing("ftyp", "moov", "moof", "mdat")) === true);

    // The camera slice: a photo from the browser's camera, as an object URL the session revokes.
    const camera = m.createCameraMediaSession({ mediaDevices });
    const cameraStream = streams.length;
    const photo = await camera.takePhoto().catch((e) => e);
    const photoBlob = typeof photo === "string" ? await (await fetch(photo)).blob() : null;
    check("media", "a photo from the browser's camera is a readable image", photoBlob !== null && photoBlob.size > 0 && /^image\//.test(photoBlob.type), photoBlob ? `${photoBlob.type} ${photoBlob.size}` : `${photo?.code} ${photo?.message}`);
    check("media", "the camera's tracks end after the photo", streams.length === cameraStream + 1 && streams[cameraStream].getTracks().every((t) => t.readyState === "ended"));
    const busy = camera.takePhoto();
    check("media", "a second photo while one is being taken is refused", (await codeOf(() => camera.takePhoto())) === "Busy");
    await busy.catch(() => {});
    camera.destroy();
    check("media", "destroy revokes the photo's object URL", (await codeOf(() => fetch(photo))) !== "resolved");
    // destroy() as the camera opens: the capture ends with its tracks stopped and no URL made.
    let ending = null;
    const opening = { getUserMedia: async (c) => { const st = await mediaDevices.getUserMedia(c); ending?.destroy(); return st; } };
    ending = m.createCameraMediaSession({ mediaDevices: opening });
    const ended = await codeOf(() => ending.takePhoto());
    check("media", "destroy as the camera opens ends the capture and its tracks", ended === "SESSION_DESTROYED" && ending.trackedObjectUrlCount() === 0 && streams.at(-1).getTracks().every((t) => t.readyState === "ended"), ended);
    check("media", "a destroyed camera session refuses", (await codeOf(() => camera.takePhoto())) === "SESSION_DESTROYED");
  },
};

const only = new URL(location.href).searchParams.get("only");
for (const [pkg, run] of Object.entries(checks)) {
  if (only && only !== pkg) continue;
  try {
    await run();
    await leavesNothing(pkg);
  } catch (err) {
    check(pkg, "runs to the end", false, `${err?.name}: ${err?.message}`);
  }
}
await sleep(100);
const leaked = Object.getOwnPropertyNames(globalThis).filter((n) => !baselineGlobals.has(n));
check("page", "no adapter added a global", leaked.length === 0, leaked.join(","));
check("page", "no script was refused by the page's policy (no eval)", violations.length === 0, violations.join("; "));
await fetch("/report", { method: "POST", body: JSON.stringify(results) });
