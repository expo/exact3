import { describe, expect, test } from "bun:test";
import { createOAuthSession, fetchGrantAdmits, parseGrants, pkceS256Challenge } from "./oauth.mjs";

const RFC7636_VERIFIER = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const RFC7636_CHALLENGE = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

describe("@exact/oauth web adapter", () => {
  test("generates CSPRNG verifier/state automatically, hands codeVerifier to redemption, coalesces refresh, and clears on signOut/destroy", async () => {
    expect(await pkceS256Challenge(RFC7636_VERIFIER)).toBe(RFC7636_CHALLENGE);

    let refreshCalls = 0;
    let revokedTokens = [];
    let releaseRefresh;
    let observedSignIn = null;
    const transport = {
      async signIn({ codeChallenge, codeVerifier, state }) {
        observedSignIn = { codeChallenge, codeVerifier, state };
        expect(codeVerifier.length).toBe(43);
        expect(state.length).toBe(43);
        expect(codeVerifier).not.toBe(state);
        expect(await pkceS256Challenge(codeVerifier)).toBe(codeChallenge);
        return {
          accessToken: "acc-1",
          refreshToken: "rt-1",
          expiresAtSecs: 1_700_003_600,
          returnedState: state,
        };
      },
      async refresh({ refreshToken }) {
        refreshCalls += 1;
        await new Promise((r) => {
          releaseRefresh = r;
        });
        return {
          accessToken: `acc-rot-${refreshCalls}`,
          refreshToken: `${refreshToken}-next`,
          expiresAtSecs: 1_700_007_200,
        };
      },
      async revoke({ token }) {
        revokedTokens.push(token);
      },
    };

    const session = createOAuthSession({ transport });
    // Caller only passes { issuer }; adapter generates CSPRNG codeVerifier & state automatically.
    const initial = await session.signIn({ issuer: "https://idp.exact.example" });
    expect(initial.accessToken).toBe("acc-1");
    expect(observedSignIn).not.toBeNull();
    expect(session.getRotationEpoch()).toBe(1);

    // Fire 3 concurrent refreshes: single-flight MUST invoke transport.refresh only ONCE.
    const p1 = session.refresh();
    const p2 = session.refresh();
    const p3 = session.refresh();
    releaseRefresh();
    const [r1, r2, r3] = await Promise.all([p1, p2, p3]);
    expect(refreshCalls).toBe(1);
    expect(r1).toEqual(r2);
    expect(r2).toEqual(r3);
    expect(r1.accessToken).toBe("acc-rot-1");
    expect(session.getRotationEpoch()).toBe(2);

    await session.signOut();
    expect(revokedTokens).toEqual(["rt-1-next"]);
    await expect(session.refresh()).rejects.toMatchObject({ code: "NoRefreshToken" });

    session.destroy();
    await expect(session.refresh()).rejects.toMatchObject({ code: "SESSION_DESTROYED" });
  });

  test("seeded: in-flight refresh completing after signOut CANNOT resurrect credentials (authEpoch fence)", async () => {
    let releaseSlowRefresh;
    const session = createOAuthSession({
      transport: {
        async signIn({ state }) {
          return {
            accessToken: "acc-init",
            refreshToken: "rt-init",
            expiresAtSecs: 1_700_003_600,
            returnedState: state,
          };
        },
        async refresh() {
          await new Promise((r) => {
            releaseSlowRefresh = r;
          });
          return {
            accessToken: "acc-resurrected",
            refreshToken: "rt-resurrected",
            expiresAtSecs: 1_700_099_999,
          };
        },
        async revoke() {},
      },
    });

    await session.signIn({ issuer: "https://idp.exact.example" });
    const epochBefore = session.getRotationEpoch();

    // Start slow refresh, then signOut BEFORE it resolves.
    const inFlight = session.refresh();
    await session.signOut();
    releaseSlowRefresh();

    await expect(inFlight).rejects.toMatchObject({ code: "AuthEpochStale" });
    // Tokens MUST NOT be resurrected!
    expect(session.getRotationEpoch()).toBe(epochBefore);
    await expect(session.refresh()).rejects.toMatchObject({ code: "NoRefreshToken" });
    session.destroy();
  });

  test("seeded: missing or mismatched returnedState and invalid PKCE verifier are refused and two sessions stay isolated", async () => {
    await expect(pkceS256Challenge("too-short")).rejects.toMatchObject({ code: "InvalidPkce" });

    const sMissingState = createOAuthSession({
      transport: {
        async signIn() {
          // Omitting returnedState MUST fail closed with StateMismatch!
          return { accessToken: "a", refreshToken: "ra", expiresAtSecs: 100 };
        },
        async refresh() {
          throw new Error("unused");
        },
      },
    });
    await expect(
      sMissingState.signIn({ issuer: "https://idp.exact.example" })
    ).rejects.toMatchObject({ code: "StateMismatch" });

    const sA = createOAuthSession({
      transport: {
        async signIn() {
          return { accessToken: "a", refreshToken: "ra", expiresAtSecs: 100, returnedState: "wrong" };
        },
        async refresh() {
          throw new Error("unused");
        },
      },
    });
    const sB = createOAuthSession({
      transport: {
        async signIn({ state }) {
          return { accessToken: "b", refreshToken: "rb", expiresAtSecs: 200, returnedState: state };
        },
        async refresh() {
          return { accessToken: "b2", refreshToken: "rb2", expiresAtSecs: 300 };
        },
      },
    });

    await expect(
      sA.signIn({ issuer: "https://idp.exact.example", state: "expected" })
    ).rejects.toMatchObject({ code: "StateMismatch" });

    // A caller-supplied state or verifier is ignored: the adapter mints both.
    const b1 = await sB.signIn({
      issuer: "https://idp.exact.example",
      codeVerifier: RFC7636_VERIFIER,
      state: "",
    });
    expect(b1.accessToken).toBe("b");
    sA.destroy();
    expect((await sB.refresh()).accessToken).toBe("b2");
    sB.destroy();
  });

  test("caller-supplied state and verifier never reach the transport", async () => {
    let seen = null;
    const s = createOAuthSession({
      transport: {
        async signIn(req) {
          seen = req;
          return { accessToken: "a", refreshToken: "r", expiresAtSecs: 1, returnedState: req.state };
        },
        async refresh() {
          throw new Error("unused");
        },
      },
    });
    await s.signIn({ issuer: "https://idp.exact.example", state: "", codeVerifier: RFC7636_VERIFIER });
    expect(seen.state.length).toBe(43);
    expect(seen.codeVerifier).not.toBe(RFC7636_VERIFIER);
    s.destroy();
  });

  test("seeded: a delayed signIn resolving after signOut cannot commit (authEpoch advanced at signIn start)", async () => {
    let releaseSignIn;
    const session = createOAuthSession({
      transport: {
        async signIn({ state }) {
          await new Promise((r) => {
            releaseSignIn = r;
          });
          return { accessToken: "late", refreshToken: "rt-late", expiresAtSecs: 1, returnedState: state };
        },
        async refresh() {
          return { accessToken: "x", refreshToken: "y", expiresAtSecs: 2 };
        },
        async revoke() {},
      },
    });
    const epoch0 = session.getAuthEpoch();
    const pending = session.signIn({ issuer: "https://idp.exact.example" });
    expect(session.getAuthEpoch()).toBe(epoch0 + 1);
    while (!releaseSignIn) await new Promise((r) => setTimeout(r, 0));
    await session.signOut();
    releaseSignIn();
    await expect(pending).rejects.toMatchObject({ code: "AuthEpochStale" });
    await expect(session.refresh()).rejects.toMatchObject({ code: "NoRefreshToken" });
    session.destroy();
  });

  test("seeded: starting signIn supersedes an in-flight refresh", async () => {
    let releaseRefresh;
    let signIns = 0;
    const session = createOAuthSession({
      transport: {
        async signIn({ state }) {
          signIns += 1;
          return { accessToken: `a${signIns}`, refreshToken: `rt${signIns}`, expiresAtSecs: 1, returnedState: state };
        },
        async refresh() {
          await new Promise((r) => {
            releaseRefresh = r;
          });
          return { accessToken: "stale", refreshToken: "rt-stale", expiresAtSecs: 2 };
        },
      },
    });
    await session.signIn({ issuer: "https://idp.exact.example" });
    const inFlight = session.refresh();
    const second = session.signIn({ issuer: "https://idp.exact.example" });
    releaseRefresh();
    await expect(inFlight).rejects.toMatchObject({ code: "AuthEpochStale" });
    expect((await second).accessToken).toBe("a2");
    session.destroy();
  });

  test("grants parse from grant lines, arrays of lines, and structured objects", () => {
    const text = "net.fetch https://idp.test\nauth.callback https://app.test/cb\nsecret.keep k";
    expect(parseGrants(text)).toEqual({ fetch: ["https://idp.test"], callbacks: ["https://app.test/cb"] });
    expect(parseGrants(text.split("\n"))).toEqual(parseGrants(text));
    expect(parseGrants({ origins: ["https://idp.test"], callbacks: ["https://app.test/cb"] })).toEqual(
      parseGrants(text)
    );
  });
});

// A fake browser for the default transport: records every fetch and popup, and lets a test
// deliver the shipped callback page's `{ type: "exact-auth", url }` message from the popup, or
// on the same-origin channel. `fetchMode: "stall"` holds every fetch until its signal aborts.
function fakeBrowser({ reply = "callback", fetchMode = "ok" } = {}) {
  const calls = [];
  const opened = [];
  const popups = [];
  const listeners = new Set();
  const channels = [];
  class Channel {
    constructor(name) {
      this.name = name;
      this.listeners = new Set();
      this.closed = false;
      channels.push(this);
    }
    addEventListener(type, fn) {
      if (type === "message") this.listeners.add(fn);
    }
    removeEventListener(type, fn) {
      this.listeners.delete(fn);
    }
    close() {
      this.closed = true;
    }
  }
  const win = {
    open(url) {
      opened.push(url);
      const popup = { closed: false, close() { this.closed = true; } };
      popups.push(popup);
      const state = new URL(url).searchParams.get("state");
      if (reply === "callback") {
        queueMicrotask(() => win.deliver(`https://app.test/cb?code=c-1&state=${state}`));
      } else if (reply === "wrong-state") {
        queueMicrotask(() => win.deliver("https://app.test/cb?code=c-1&state=forged"));
      } else if (reply === "wrong-callback") {
        queueMicrotask(() => win.deliver(`https://app.test/other?code=c-1&state=${state}`));
      }
      return popup;
    },
    addEventListener(type, fn) {
      if (type === "message") listeners.add(fn);
    },
    removeEventListener(type, fn) {
      listeners.delete(fn);
    },
    deliver(url, { origin = "https://app.test", source = popups.at(-1) } = {}) {
      for (const fn of [...listeners]) fn({ origin, source, data: { type: "exact-auth", url } });
    },
    broadcast(url) {
      for (const ch of channels.filter((c) => !c.closed)) {
        for (const fn of [...ch.listeners]) fn({ data: { type: "exact-auth", url } });
      }
    },
    lastState: () => new URL(opened.at(-1)).searchParams.get("state"),
    listenerCount: () => listeners.size,
  };
  const fetch = (url, init) => {
    calls.push({ url: String(url), init });
    if (fetchMode === "stall") return new Promise(() => {});
    return Promise.resolve({
      ok: true,
      status: 200,
      async json() {
        return { access_token: "acc", refresh_token: "rt-1", expires_in: 60 };
      },
    });
  };
  return { win, fetch, calls, opened, popups, channels, Channel };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

// Rejects with `NotSettled` if `promise` has not settled within `ms`.
function within(promise, ms = 1000) {
  let timer;
  const late = new Promise((_, reject) => {
    timer = setTimeout(() => reject(Object.assign(new Error("not settled"), { code: "NotSettled" })), ms);
  });
  return Promise.race([promise, late]).finally(() => clearTimeout(timer));
}

const GRANTED = "net.fetch https://idp.test\nauth.callback https://app.test/cb";

function defaultSession(browser, config = {}, grants = GRANTED, extra = {}) {
  return createOAuthSession({
    window: browser.win,
    fetch: browser.fetch,
    BroadcastChannel: null,
    grants,
    ...extra,
    config: {
      clientId: "client",
      redirectUri: "https://app.test/cb",
      authorizationEndpoint: "https://idp.test/authorize",
      tokenEndpoint: "https://idp.test/token",
      revocationEndpoint: "https://idp.test/revoke",
      ...config,
    },
  });
}

describe("@exact/oauth default browser transport", () => {
  test("handles the shipped exact-auth callback message and posts with redirects refused", async () => {
    const b = fakeBrowser();
    const s = defaultSession(b, {}, GRANTED.split("\n"));
    const out = await s.signIn({ issuer: "https://idp.test" });
    expect(out.accessToken).toBe("acc");
    expect(b.calls.length).toBe(1);
    expect(b.calls[0].url).toBe("https://idp.test/token");
    expect(b.calls[0].init.redirect).toBe("error");
    const body = new URLSearchParams(b.calls[0].init.body);
    expect(body.get("code")).toBe("c-1");
    const challenge = new URL(b.opened[0]).searchParams.get("code_challenge");
    expect(await pkceS256Challenge(body.get("code_verifier"))).toBe(challenge);
    expect(b.win.listenerCount()).toBe(0);

    await s.refresh();
    await s.signOut();
    expect(b.calls.map((c) => c.url)).toEqual([
      "https://idp.test/token",
      "https://idp.test/token",
      "https://idp.test/revoke",
    ]);
    expect(b.calls.every((c) => c.init.redirect === "error")).toBe(true);
    s.destroy();
  });

  test("seeded: an ungranted token endpoint receives zero requests and no popup opens", async () => {
    const b = fakeBrowser();
    const s = defaultSession(b, { tokenEndpoint: "https://evil.test/token" });
    await expect(s.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({
      code: "UngrantedOrigin",
    });
    expect(b.calls.length).toBe(0);
    expect(b.opened.length).toBe(0);
    s.destroy();
  });

  test("seeded: userinfo spoofing and an ungranted callback are refused before any request", async () => {
    const b = fakeBrowser();
    const spoof = defaultSession(b, { tokenEndpoint: "https://idp.test@evil.test/token" });
    await expect(spoof.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({
      code: "InvalidUrl",
    });
    const noCallback = defaultSession(b, {}, "net.fetch https://idp.test");
    await expect(noCallback.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({
      code: "GrantDenied",
    });
    expect(b.calls.length).toBe(0);
    expect(b.opened.length).toBe(0);
  });

  test("seeded: a forged state or a foreign callback path sends no token POST", async () => {
    for (const [reply, code] of [
      ["wrong-state", "StateMismatch"],
      ["wrong-callback", "CallbackMismatch"],
    ]) {
      const b = fakeBrowser({ reply });
      const s = defaultSession(b);
      await expect(s.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({ code });
      expect(b.calls.length).toBe(0);
      s.destroy();
    }
  });

  test("seeded: ungranted refresh and revocation endpoints receive zero requests", async () => {
    const b = fakeBrowser();
    const s = defaultSession(b, { revocationEndpoint: "https://evil.test/revoke" });
    await s.signIn({ issuer: "https://idp.test" });
    await expect(s.signOut()).rejects.toMatchObject({ code: "UngrantedOrigin" });
    expect(b.calls.map((c) => c.url)).toEqual(["https://idp.test/token"]);

    // A stored refresh token never reaches a token endpoint that is no longer granted.
    const tokenUrl = new URL("https://idp.test/token");
    const b2 = fakeBrowser();
    const s2 = defaultSession(b2, { tokenEndpoint: tokenUrl }, {
      origins: ["https://idp.test"],
      callbacks: ["https://app.test/cb"],
    });
    await s2.signIn({ issuer: "https://idp.test" });
    tokenUrl.host = "evil.test";
    await expect(s2.refresh()).rejects.toMatchObject({ code: "UngrantedOrigin" });
    expect(b2.calls.map((c) => c.url)).toEqual(["https://idp.test/token"]);
    expect(b2.calls.some((c) => c.url.includes("evil.test"))).toBe(false);
    s.destroy();
    s2.destroy();
  });

  test("seeded: a grant carrying userinfo admits nothing", async () => {
    expect(fetchGrantAdmits("https://idp.test", new URL("https://idp.test/token"))).toBe(true);
    for (const grant of ["https://user@idp.test", "https://user:pw@idp.test", "https://*.idp@test"]) {
      expect(fetchGrantAdmits(grant, new URL("https://idp.test/token"))).toBe(false);
    }
    const b = fakeBrowser();
    const s = defaultSession(b, {}, "net.fetch https://user@idp.test\nauth.callback https://app.test/cb");
    await expect(s.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({
      code: "UngrantedOrigin",
    });
    expect(b.calls.length).toBe(0);
    expect(b.opened.length).toBe(0);
    s.destroy();
  });

  test("seeded: the token POST goes to the validated host even if the URL object changes", async () => {
    const tokenUrl = new URL("https://idp.test/token");
    const b = fakeBrowser({ reply: "none" });
    const s = defaultSession(b, { tokenEndpoint: tokenUrl });
    const pending = s.signIn({ issuer: "https://idp.test" });
    while (b.opened.length === 0) await tick();
    tokenUrl.host = "evil.test";
    b.win.deliver(`https://app.test/cb?code=c-1&state=${b.win.lastState()}`);
    expect((await pending).accessToken).toBe("acc");
    expect(b.calls.map((c) => c.url)).toEqual(["https://idp.test/token"]);
    s.destroy();
  });

  test("a pending sign-in settles on cancelActive, destroy and timeout", async () => {
    const b = fakeBrowser({ reply: "none" });
    const s = defaultSession(b);
    const p1 = s.signIn({ issuer: "https://idp.test" });
    await new Promise((r) => setTimeout(r, 0));
    expect(s.cancelActive()).toBe(true);
    await expect(p1).rejects.toMatchObject({ code: "Cancelled" });

    const p2 = s.signIn({ issuer: "https://idp.test" });
    await new Promise((r) => setTimeout(r, 0));
    s.destroy();
    await expect(p2).rejects.toMatchObject({ code: "SESSION_DESTROYED" });

    const t = defaultSession(fakeBrowser({ reply: "none" }), { timeoutMs: 5 });
    await expect(t.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({ code: "Cancelled" });
    expect(b.calls.length).toBe(0);
    expect(b.win.listenerCount()).toBe(0);
    t.destroy();
  });
});

describe("@exact/oauth sign-in lifecycle", () => {
  test("seeded: destroy, cancel or timeout during the PKCE digest opens no popup and frees the slot", async () => {
    for (const stop of ["destroy", "cancel", "timeout"]) {
      // The first digest stalls; later ones are real.
      let releaseDigest;
      let digests = 0;
      const subtle = {
        digest: (alg, data) =>
          digests++ === 0
            ? new Promise((r) => {
                releaseDigest = () => r(new Uint8Array(32).buffer);
              })
            : crypto.subtle.digest(alg, data),
      };
      const b = fakeBrowser();
      const s = defaultSession(b, stop === "timeout" ? { timeoutMs: 20 } : {}, GRANTED, { subtle });
      const pending = s.signIn({ issuer: "https://idp.test" });
      if (stop === "destroy") s.destroy();
      if (stop === "cancel") expect(s.cancelActive()).toBe(true);
      await expect(within(pending)).rejects.toMatchObject({
        code: stop === "destroy" ? "SESSION_DESTROYED" : "Cancelled",
      });
      releaseDigest();
      await tick();
      expect(b.opened.length).toBe(0);
      expect(b.calls.length).toBe(0);
      if (stop !== "destroy") {
        // A follow-up sign-in is admitted, not Busy, and completes.
        expect((await within(s.signIn({ issuer: "https://idp.test" }))).accessToken).toBe("acc");
        expect(b.opened.length).toBe(1);
        expect(b.calls.length).toBe(1);
      }
      s.destroy();
    }
  });

  test("seeded: cancelActive and timeout tell an injected transport to end its pending sign-in", async () => {
    for (const mode of ["cancel", "timeout"]) {
      let entered = 0;
      let inFlight = false;
      let finish = null;
      let transportSettled = false;
      const cancels = [];
      const transport = {
        signIn({ state }) {
          if (inFlight) {
            return Promise.reject(Object.assign(new Error("busy"), { code: "Busy" }));
          }
          entered += 1;
          if (entered > 1) {
            return Promise.resolve({ accessToken: "acc-2", refreshToken: "rt-2", returnedState: state });
          }
          inFlight = true;
          // The first sign-in ends only when the transport is cancelled.
          return new Promise((r) => {
            finish = r;
          }).then((v) => {
            inFlight = false;
            transportSettled = true;
            return v;
          });
        },
        cancel(err) {
          cancels.push(err?.code);
          const done = finish;
          finish = null;
          done?.({});
          return done !== null;
        },
      };
      const s = createOAuthSession({
        transport,
        ...(mode === "timeout" ? { timeoutMs: 20 } : {}),
      });
      const pending = s.signIn({ issuer: "https://idp.test" });
      while (entered === 0) await tick();
      expect(cancels).toEqual([]);
      if (mode === "cancel") {
        expect(s.cancelActive()).toBe(true);
      }
      await expect(within(pending)).rejects.toMatchObject({ code: "Cancelled" });
      await tick();
      expect(cancels).toEqual(["Cancelled"]);
      expect(transportSettled).toBe(true);
      expect((await s.signIn({ issuer: "https://idp.test" })).accessToken).toBe("acc-2");
      s.destroy();
    }
  });

  test("seeded: a cancel landing just after the transport resolves stores no token", async () => {
    let resolveSignIn = null;
    let sentState = null;
    const transport = {
      signIn({ state }) {
        sentState = state;
        return new Promise((r) => {
          resolveSignIn = r;
        });
      },
    };
    const s = createOAuthSession({ transport });
    const pending = s.signIn({ issuer: "https://idp.test" });
    while (resolveSignIn === null) await tick();
    resolveSignIn({ accessToken: "acc", refreshToken: "rt", expiresAtSecs: 1, returnedState: sentState });
    // One microtask: the resolution has passed the abort race, and the session has not resumed.
    await null;
    expect(s.cancelActive()).toBe(true);
    await expect(pending).rejects.toMatchObject({ code: "Cancelled" });
    expect(s.getRotationEpoch()).toBe(0);
    await expect(s.refresh()).rejects.toMatchObject({ code: "NoRefreshToken" });
    s.destroy();
  });

  test("seeded: cancel, destroy and timeout during a stalled token POST settle and abort it", async () => {
    for (const [stop, code] of [
      ["cancel", "Cancelled"],
      ["destroy", "SESSION_DESTROYED"],
      ["timeout", "Cancelled"],
    ]) {
      const b = fakeBrowser({ fetchMode: "stall" });
      const s = defaultSession(b, stop === "timeout" ? { timeoutMs: 20 } : {});
      const pending = s.signIn({ issuer: "https://idp.test" });
      while (b.calls.length === 0) await tick();
      if (stop === "cancel") expect(s.cancelActive()).toBe(true);
      if (stop === "destroy") s.destroy();
      await expect(within(pending)).rejects.toMatchObject({ code });
      expect(b.calls[0].init.signal.aborted).toBe(true);
      expect(b.calls.length).toBe(1);
      // The attempt released its slot.
      expect(s.cancelActive()).toBe(false);
      s.destroy();
    }
  });

  test("seeded: an overlapping signIn is Busy and the first still redeems its code", async () => {
    const b = fakeBrowser({ reply: "none" });
    const s = defaultSession(b);
    const first = s.signIn({ issuer: "https://idp.test" });
    while (b.opened.length === 0) await tick();
    const epoch = s.getAuthEpoch();
    await expect(s.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({ code: "Busy" });
    expect(s.getAuthEpoch()).toBe(epoch);
    expect(b.opened.length).toBe(1);
    b.win.deliver(`https://app.test/cb?code=c-1&state=${b.win.lastState()}`);
    expect((await first).accessToken).toBe("acc");
    expect(new URLSearchParams(b.calls[0].init.body).get("code")).toBe("c-1");
    // The tokens were stored: refresh uses them.
    await s.refresh();
    expect(new URLSearchParams(b.calls[1].init.body).get("refresh_token")).toBe("rt-1");
    s.destroy();
  });

  test("seeded: another tab's broadcast callback is ignored and this tab's own still lands", async () => {
    const b = fakeBrowser({ reply: "none" });
    const s = defaultSession(b, {}, GRANTED, { BroadcastChannel: b.Channel });
    const pending = s.signIn({ issuer: "https://idp.test" });
    while (b.opened.length === 0) await tick();
    // Another tab's sign-in completes first, with its own state.
    b.win.broadcast("https://app.test/cb?code=other-tab&state=another-tabs-state");
    // A message from a window that is not this attempt's popup is ignored too.
    b.win.deliver(`https://app.test/cb?code=stray&state=${b.win.lastState()}`, { source: {} });
    await tick();
    expect(b.popups[0].closed).toBe(false);
    expect(b.calls.length).toBe(0);
    b.win.broadcast(`https://app.test/cb?code=mine&state=${b.win.lastState()}`);
    expect((await pending).accessToken).toBe("acc");
    expect(new URLSearchParams(b.calls[0].init.body).get("code")).toBe("mine");
    expect(b.channels[0].closed).toBe(true);
    s.destroy();
  });
});

describe("@exact/oauth signOut({ endSession: true }) RP-initiated logout", () => {
  test("revokes tokens first then launches end_session_endpoint with id_token_hint, client_id, post_logout_redirect_uri, and state", async () => {
    const events = [];
    const b = fakeBrowser();
    const idTokenPayload = btoa(
      JSON.stringify({
        iss: "https://idp.test",
        aud: "client-123",
        sub: "alice",
        exp: Math.floor(Date.now() / 1000) + 3600,
      })
    )
      .replace(/\+/g, "-")
      .replace(/\//g, "_")
      .replace(/=+$/g, "");
    const validIdToken = `hdr.${idTokenPayload}.sig`;
    const fetchWithIdToken = (url, init) => {
      events.push(`fetch:${url}`);
      b.calls.push({ url: String(url), init });
      return Promise.resolve({
        ok: true,
        status: 200,
        async json() {
          return {
            access_token: "acc-1",
            refresh_token: "rt-1",
            id_token: validIdToken,
            expires_in: 60,
          };
        },
      });
    };
    const win = {
      ...b.win,
      open(url) {
        events.push(`open:${url}`);
        b.opened.push(url);
        const popup = { closed: false, close() { this.closed = true; } };
        b.popups.push(popup);
        const parsed = new URL(url);
        const state = parsed.searchParams.get("state");
        if (parsed.pathname === "/authorize") {
          queueMicrotask(() => b.win.deliver(`https://app.test/cb?code=c-1&state=${state}`));
        } else if (parsed.pathname === "/logout") {
          queueMicrotask(() => b.win.deliver(`https://app.test/cb?state=${state}`));
        }
        return popup;
      },
    };
    const s = createOAuthSession({
      window: win,
      fetch: fetchWithIdToken,
      BroadcastChannel: null,
      grants: GRANTED,
      config: {
        clientId: "client-123",
        redirectUri: "https://app.test/cb",
        authorizationEndpoint: "https://idp.test/authorize",
        tokenEndpoint: "https://idp.test/token",
        revocationEndpoint: "https://idp.test/revoke",
        endSessionEndpoint: "https://idp.test/logout",
      },
    });
    await s.signIn({ issuer: "https://idp.test" });
    events.length = 0;

    const result = await s.signOut({ endSession: true });
    expect(result?.endSession).toBe(true);
    expect(events.length).toBe(2);
    expect(events[0]).toBe("fetch:https://idp.test/revoke");
    expect(events[1].startsWith("open:https://idp.test/logout")).toBe(true);
    const logoutUrl = new URL(b.opened.at(-1));
    expect(logoutUrl.searchParams.get("id_token_hint")).toBe(validIdToken);
    expect(logoutUrl.searchParams.get("client_id")).toBe("client-123");
    expect(logoutUrl.searchParams.get("post_logout_redirect_uri")).toBe("https://app.test/cb");
    expect(logoutUrl.searchParams.get("state")?.length).toBe(43);
    s.destroy();
  });

  test("seeded: untrusted cross-origin endSessionEndpoint is refused fail-closed without opening popup", async () => {
    const b = fakeBrowser();
    const s = defaultSession(b, { endSessionEndpoint: "https://evil.test/logout" });
    await s.signIn({ issuer: "https://idp.test" });
    const openedBefore = b.opened.length;
    await expect(s.signOut({ endSession: true })).rejects.toMatchObject({
      code: "UngrantedOrigin",
    });
    expect(b.opened.length).toBe(openedBefore);
    s.destroy();
  });

  test("seeded: blocked logout popup still leaves local session signed out and reports code end_session", async () => {
    const b = fakeBrowser();
    const win = {
      ...b.win,
      open(url) {
        if (new URL(url).pathname === "/logout") return null;
        return b.win.open(url);
      },
    };
    const s = createOAuthSession({
      window: win,
      fetch: b.fetch,
      BroadcastChannel: null,
      grants: GRANTED,
      config: {
        clientId: "client",
        redirectUri: "https://app.test/cb",
        authorizationEndpoint: "https://idp.test/authorize",
        tokenEndpoint: "https://idp.test/token",
        revocationEndpoint: "https://idp.test/revoke",
        endSessionEndpoint: "https://idp.test/logout",
      },
    });
    await s.signIn({ issuer: "https://idp.test" });
    const res = await s.signOut({ endSession: true });
    expect(res).toEqual({ ok: true, endSession: false, code: "end_session" });
    await expect(s.refresh()).rejects.toMatchObject({ code: "NoRefreshToken" });
    s.destroy();
  });
});

describe("@exact/oauth account-switch 401 retry isolation", () => {
  test("seeded: in-flight 401 from Account A after Account B signs in rejects with session_changed and never sends Account B's bearer", async () => {
    let signInCount = 0;
    const sentAuthHeaders = [];
    let resolveAliceFirst = null;
    const apiFetch = (url, init = {}) => {
      const auth = init.headers?.Authorization ?? init.headers?.authorization ?? "";
      sentAuthHeaders.push({ url: String(url), auth });
      if (sentAuthHeaders.length === 1) {
        return new Promise((r) => {
          resolveAliceFirst = r;
        });
      }
      return Promise.resolve({ ok: true, status: 200 });
    };
    const s = createOAuthSession({
      fetch: apiFetch,
      grants: "net.fetch https://api.test",
      transport: {
        async signIn({ state }) {
          signInCount += 1;
          const who = signInCount === 1 ? "alice" : "bob";
          return {
            accessToken: `tok-${who}`,
            refreshToken: `rt-${who}`,
            expiresAtSecs: 1_900_000_000,
            returnedState: state,
          };
        },
        async refresh({ refreshToken }) {
          return {
            accessToken: `refreshed-${refreshToken}`,
            refreshToken: `${refreshToken}-2`,
            expiresAtSecs: 1_900_000_000,
          };
        },
        async revoke() {},
      },
    });

    await s.signIn({ issuer: "https://idp.test" });
    const inFlight = s.authorizedFetch("https://api.test/delete-account", {
      method: "POST",
      body: "{}",
    });
    while (!resolveAliceFirst) await tick();
    expect(sentAuthHeaders).toEqual([
      { url: "https://api.test/delete-account", auth: "Bearer tok-alice" },
    ]);

    // Account A signs out and Account B signs in before Account A's 401 arrives.
    await s.signOut();
    await s.signIn({ issuer: "https://idp.test" });

    // Now Account A's request returns 401: MUST reject with session_changed and NEVER retry as Bob.
    resolveAliceFirst({ ok: false, status: 401 });
    await expect(inFlight).rejects.toMatchObject({ code: "session_changed" });
    expect(sentAuthHeaders).toEqual([
      { url: "https://api.test/delete-account", auth: "Bearer tok-alice" },
    ]);
    expect(sentAuthHeaders.some((r) => r.auth.includes("tok-bob"))).toBe(false);
    s.destroy();
  });

  test("in-flight 401 within the same login refreshes and retries once, while signOut alone rejects with signed_out", async () => {
    let calls = 0;
    const sentAuthHeaders = [];
    let resolveSignedOutReq = null;
    const apiFetch = (url, init = {}) => {
      calls += 1;
      const auth = init.headers?.Authorization ?? "";
      sentAuthHeaders.push({ url: String(url), auth });
      if (calls === 1) {
        return Promise.resolve({ ok: false, status: 401 });
      }
      if (calls === 2) {
        return Promise.resolve({ ok: true, status: 200 });
      }
      return new Promise((r) => {
        resolveSignedOutReq = r;
      });
    };
    const s = createOAuthSession({
      fetch: apiFetch,
      grants: "net.fetch https://api.test",
      transport: {
        async signIn({ state }) {
          return {
            accessToken: "tok-a1",
            refreshToken: "rt-a1",
            expiresAtSecs: 1_900_000_000,
            returnedState: state,
          };
        },
        async refresh() {
          return {
            accessToken: "tok-a2",
            refreshToken: "rt-a2",
            expiresAtSecs: 1_900_000_000,
          };
        },
        async revoke() {},
      },
    });
    await s.signIn({ issuer: "https://idp.test" });
    const okResp = await s.authorizedFetch("https://api.test/me");
    expect(okResp.status).toBe(200);
    expect(sentAuthHeaders.map((r) => r.auth)).toEqual(["Bearer tok-a1", "Bearer tok-a2"]);

    // In-flight request getting 401 after signOut (with nobody signed in) rejects with signed_out.
    const held = s.authorizedFetch("https://api.test/me");
    while (!resolveSignedOutReq) await tick();
    await s.signOut();
    resolveSignedOutReq({ ok: false, status: 401 });
    await expect(held).rejects.toMatchObject({ code: "signed_out" });
    expect(sentAuthHeaders.length).toBe(3);
    s.destroy();
  });

  test("regression: enforces authorizationEndpoint grant/HTTPS, callback iss, id_token claims, authorizedFetch redirect/Headers, and endSession validation/teardown", async () => {
    // 1. Plain HTTP / ungranted authorizationEndpoint refused before opening popup.
    const b1 = fakeBrowser();
    const s1 = defaultSession(b1, { authorizationEndpoint: "http://ungranted.example/auth" });
    await expect(s1.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({
      code: "UngrantedOrigin",
    });
    expect(b1.opened.length).toBe(0);
    s1.destroy();

    // 2. Callback `iss` mismatch refused before token exchange.
    const b2 = fakeBrowser({ reply: "none" });
    const s2 = defaultSession(b2);
    const p2 = s2.signIn({ issuer: "https://idp.test" });
    while (b2.opened.length === 0) await tick();
    b2.win.deliver(`https://app.test/cb?code=c-1&state=${b2.win.lastState()}&iss=https://attacker.example`);
    await expect(p2).rejects.toMatchObject({ code: "IssuerMismatch" });
    expect(b2.calls.length).toBe(0);
    s2.destroy();

    // 3. Invalid id_token aud / exp refused.
    const b3 = fakeBrowser();
    const badIdToken = `hdr.${btoa(JSON.stringify({ iss: "https://idp.test", aud: "wrong", exp: 10 })).replace(/=+$/, "")}.sig`;
    const s3 = defaultSession(
      {
        ...b3,
        fetch: (url, init) => {
          b3.calls.push({ url: String(url), init });
          return Promise.resolve({
            ok: true,
            status: 200,
            async json() {
              return { access_token: "a", id_token: badIdToken, expires_in: 60 };
            },
          });
        },
      },
    );
    await expect(s3.signIn({ issuer: "https://idp.test" })).rejects.toMatchObject({
      code: "InvalidIdToken",
    });
    s3.destroy();

    // 4. authorizedFetch sets redirect: "error" and preserves Headers instances and tuple arrays.
    const seenInits = [];
    const s4 = createOAuthSession({
      fetch: (_url, init) => {
        seenInits.push(init);
        return Promise.resolve({ ok: true, status: 200 });
      },
      grants: "net.fetch https://api.test",
      transport: {
        async signIn({ state }) {
          return { accessToken: "tok-h", refreshToken: "rt-h", expiresAtSecs: 1_900_000_000, returnedState: state };
        },
      },
    });
    await s4.signIn({ issuer: "https://idp.test" });
    await s4.authorizedFetch("https://api.test/x", { headers: new Headers({ "X-Custom": "1" }) });
    await s4.authorizedFetch("https://api.test/y", { headers: [["X-Tuple", "2"]] });
    expect(seenInits[0].redirect).toBe("error");
    expect(seenInits[0].headers["x-custom"] ?? seenInits[0].headers["X-Custom"]).toBe("1");
    expect(seenInits[0].headers.Authorization).toBe("Bearer tok-h");
    expect(seenInits[1].redirect).toBe("error");
    expect(seenInits[1].headers["X-Tuple"]).toBe("2");
    expect(seenInits[1].headers.Authorization).toBe("Bearer tok-h");
    s4.destroy();

    // 5. endSession rejects missing state & foreign callback path, and destroy() aborts it without leaking listeners/channels.
    const b5 = fakeBrowser({ reply: "none" });
    const s5 = defaultSession(b5, { endSessionEndpoint: "https://idp.test/logout" }, GRANTED, {
      BroadcastChannel: b5.Channel,
    });
    const signIn5 = s5.signIn({ issuer: "https://idp.test" });
    while (b5.opened.length === 0) await tick();
    b5.win.deliver(`https://app.test/cb?code=c-1&state=${b5.win.lastState()}`);
    await signIn5;

    const logoutMissingState = s5.signOut({ endSession: true });
    while (b5.opened.length < 2) await tick();
    b5.win.deliver("https://app.test/cb");
    expect(await logoutMissingState).toEqual({ ok: true, endSession: false, code: "end_session" });

    // Re-sign-in and destroy() mid-endSession: must settle and close listener + BroadcastChannel.
    const signIn5b = s5.signIn({ issuer: "https://idp.test" });
    while (b5.opened.length < 3) await tick();
    b5.win.deliver(`https://app.test/cb?code=c-2&state=${b5.win.lastState()}`);
    await signIn5b;
    const hungLogout = s5.signOut({ endSession: true });
    while (b5.opened.length < 4) await tick();
    expect(b5.win.listenerCount()).toBe(1);
    s5.destroy();
    expect(await within(hungLogout)).toEqual({ ok: true, endSession: false, code: "end_session" });
    expect(b5.win.listenerCount()).toBe(0);
    expect(b5.channels.every((c) => c.closed)).toBe(true);
  });
});
