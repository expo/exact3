import { describe, expect, test } from "bun:test";
import { createAuthSession, parseCallbackGrants, validateAuthUrl } from "./auth-session.mjs";

// `dispatchMessage` posts from the last popup opened unless a test names another source.
function makeWindow() {
  const listeners = new Map();
  let closedPopups = 0;
  let lastPopup = null;
  return {
    open() {
      lastPopup = {
        close() {
          closedPopups += 1;
        },
      };
      return lastPopup;
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
    dispatchMessage(origin, data, source = lastPopup) {
      for (const fn of [...(listeners.get("message") ?? [])]) {
        fn({ origin, data, source });
      }
    },
    listenerCount(type) {
      return listeners.get(type)?.size ?? 0;
    },
    get closedPopups() {
      return closedPopups;
    },
  };
}

describe("@exact/auth-session web adapter", () => {
  test("ignores cross-origin postMessage, verifies state, closes popup, and cleans listeners", async () => {
    const win = makeWindow();
    const callback = "https://app.exact.example/auth/cb";
    const session = createAuthSession({ window: win, allowedCallbacks: [callback] });

    const promise = session.openAuthSession({
      url: "https://idp.exact.example/authorize",
      callback,
      state: "st-web-123",
      ephemeral: true,
    });
    expect(win.listenerCount("message")).toBe(1);

    // Cross-origin attacker message MUST be ignored without settling the session.
    win.dispatchMessage("https://evil.example", {
      callbackUrl: `${callback}?code=stolen&state=st-web-123`,
    });
    expect(win.listenerCount("message")).toBe(1);

    // Legitimate origin resolves the session and tears down listeners + popup.
    win.dispatchMessage("https://app.exact.example", {
      callbackUrl: `${callback}?code=legit-42&state=st-web-123`,
    });
    const res = await promise;
    expect(res).toEqual({
      callbackUrl: `${callback}?code=legit-42&state=st-web-123`,
      ephemeral: true,
    });
    expect(win.listenerCount("message")).toBe(0);
    expect(win.closedPopups).toBe(1);

    session.destroy();
    await expect(
      session.openAuthSession({
        url: "https://idp.exact.example/authorize",
        callback,
        state: "st-after",
      })
    ).rejects.toMatchObject({ code: "SESSION_DESTROYED" });
  });

  test("enforces single active sheet (Busy), destroy cancellation, and two-session isolation", async () => {
    const winA = makeWindow();
    const winB = makeWindow();
    const cb = "https://app.exact.example/cb";
    const sA = createAuthSession({ window: winA, allowedCallbacks: [cb] });
    const sB = createAuthSession({ window: winB, allowedCallbacks: [cb] });

    const pA = sA.openAuthSession({ url: "https://idp.exact.example/a", callback: cb, state: "sa" });
    await expect(
      sA.openAuthSession({ url: "https://idp.exact.example/a2", callback: cb, state: "sa2" })
    ).rejects.toMatchObject({ code: "Busy" });

    // Session B can open independently while session A is active.
    const pB = sB.openAuthSession({ url: "https://idp.exact.example/b", callback: cb, state: "sb" });
    sA.destroy();
    await expect(pA).rejects.toMatchObject({ code: "SESSION_DESTROYED" });
    expect(winA.listenerCount("message")).toBe(0);

    winB.dispatchMessage("https://app.exact.example", { callbackUrl: `${cb}?code=ok&state=sb` });
    expect((await pB).callbackUrl).toContain("code=ok");
    sB.destroy();
  });

  test("seeded: rejects userinfo loopback spoofing, null origins, non-HTTPS URLs, ungranted callback, and state mismatch", async () => {
    const win = makeWindow();
    const cb = "https://app.exact.example/cb";
    const session = createAuthSession({ window: win, allowedCallbacks: [cb] });

    for (const badUrl of [
      "http://evil.example/auth",
      "http://localhost@evil.com/auth",
      "http://localhost:80@evil.com/auth",
      "http://127.0.0.1@evil.com/auth",
      "http://[::1]@evil.com/auth",
      "http://localhost.evil.com:8080/auth",
      "javascript:alert(1)",
      "data:text/html,hi",
    ]) {
      expect(() => validateAuthUrl(badUrl)).toThrow();
      await expect(
        session.openAuthSession({ url: badUrl, callback: cb, state: "s1" })
      ).rejects.toMatchObject({ code: "InvalidUrl" });
    }

    // Strict loopback http URLs remain allowed.
    expect(validateAuthUrl("http://127.0.0.1:8080/auth").hostname).toBe("127.0.0.1");
    expect(validateAuthUrl("http://localhost:3000/auth").hostname).toBe("localhost");
    expect(validateAuthUrl("http://[::1]:8080/auth").protocol).toBe("http:");

    await expect(
      session.openAuthSession({
        url: "https://idp.exact.example/auth",
        callback: "https://other.example/cb",
        state: "s1",
      })
    ).rejects.toMatchObject({ code: "GrantDenied" });

    const p = session.openAuthSession({
      url: "https://idp.exact.example/auth",
      callback: cb,
      state: "expected-state",
    });
    win.dispatchMessage("https://app.exact.example", {
      callbackUrl: `${cb}?code=abc&state=tampered`,
    });
    await expect(p).rejects.toMatchObject({ code: "StateMismatch" });
    session.destroy();
  });

  test("reads auth.callback grant lines and settles on the shipped exact-auth message", async () => {
    const callback = "https://app.exact.example/.exact/auth/callback";
    const lines = `net.fetch https://idp.exact.example\nauth.callback ${callback}`;
    expect(parseCallbackGrants(lines)).toEqual([callback]);
    expect(parseCallbackGrants(lines.split("\n"))).toEqual([callback]);
    expect(parseCallbackGrants({ callbacks: [callback] })).toEqual([callback]);

    const win = makeWindow();
    const session = createAuthSession({ window: win, grants: lines, BroadcastChannel: null });
    const promise = session.openAuthSession({
      url: "https://idp.exact.example/authorize",
      callback,
      state: "st-shipped",
    });
    // The message `host/web/auth-callback.js` posts to `window.opener`.
    win.dispatchMessage("https://app.exact.example", {
      type: "exact-auth",
      url: `${callback}?code=c&state=st-shipped`,
    });
    expect((await promise).callbackUrl).toBe(`${callback}?code=c&state=st-shipped`);
    expect(win.listenerCount("message")).toBe(0);
    session.destroy();
  });

  test("seeded: settles from its own exact-auth broadcast, ignores another tab's and a foreign window's, and closes the channel", async () => {
    const channels = [];
    class FakeChannel {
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
    const callback = "https://app.exact.example/.exact/auth/callback";
    const win = makeWindow();
    const session = createAuthSession({
      window: win,
      grants: [`auth.callback ${callback}`],
      BroadcastChannel: FakeChannel,
    });
    const promise = session.openAuthSession({
      url: "https://idp.exact.example/authorize",
      callback,
      state: "st-bc",
    });
    expect(channels.length).toBe(1);
    expect(channels[0].name).toBe("exact-auth");
    for (const fn of [...channels[0].listeners]) {
      fn({ data: { type: "exact-auth", url: `${callback}?code=c&state=st-bc` } });
    }
    expect((await promise).callbackUrl).toContain("state=st-bc");
    expect(channels[0].closed).toBe(true);

    // Another tab's callback on the shared channel, and a message from a window other than
    // this sheet's popup, are ignored: the sheet stays open and its own callback still lands.
    const mine = session.openAuthSession({
      url: "https://idp.exact.example/authorize",
      callback,
      state: "st-this-tab",
    });
    const broadcast = (url) => {
      for (const fn of [...channels[1].listeners]) fn({ data: { type: "exact-auth", url } });
    };
    broadcast(`${callback}?code=theirs&state=st-other-tab`);
    win.dispatchMessage(
      "https://app.exact.example",
      { type: "exact-auth", url: `${callback}?code=stray&state=st-this-tab` },
      {}
    );
    await new Promise((r) => setTimeout(r, 0));
    expect(channels[1].closed).toBe(false);
    expect(win.closedPopups).toBe(1);
    broadcast(`${callback}?code=mine&state=st-this-tab`);
    expect((await mine).callbackUrl).toBe(`${callback}?code=mine&state=st-this-tab`);
    expect(channels[1].closed).toBe(true);

    // Cancellation also closes the channel.
    const pending = session.openAuthSession({
      url: "https://idp.exact.example/authorize",
      callback,
      state: "st-bc-2",
    });
    expect(session.cancelActive()).toBe(true);
    await expect(pending).rejects.toMatchObject({ code: "Cancelled" });
    expect(channels[2].closed).toBe(true);
    session.destroy();
  });

  test("regression: rejects duplicate state/code callback params and whitespace-only state", async () => {
    const win = makeWindow();
    const cb = "https://app.exact.example/cb";
    const session = createAuthSession({ window: win, allowedCallbacks: [cb], BroadcastChannel: null });

    await expect(
      session.openAuthSession({ url: "https://idp.exact.example/a", callback: cb, state: "   " })
    ).rejects.toMatchObject({ code: "InvalidUrl" });

    const p1 = session.openAuthSession({ url: "https://idp.exact.example/a", callback: cb, state: "s1" });
    win.dispatchMessage("https://app.exact.example", {
      callbackUrl: `${cb}?state=s1&state=evil&code=c1`,
    });
    await expect(p1).rejects.toMatchObject({ code: "InvalidUrl" });

    const p2 = session.openAuthSession({ url: "https://idp.exact.example/a", callback: cb, state: "s1" });
    win.dispatchMessage("https://app.exact.example", {
      callbackUrl: `${cb}?state=s1&code=c1&code=c2`,
    });
    await expect(p2).rejects.toMatchObject({ code: "InvalidUrl" });

    session.destroy();
  });
});
