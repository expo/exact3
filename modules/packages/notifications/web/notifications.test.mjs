import { describe, expect, test } from "bun:test";
import { actionStreamItem, createNotificationsSession, implementation, validateTapUrl } from "./notifications.mjs";

/** A Notification API double that shows into `shown`; its permission is `permission.state`. */
function notificationDouble(shown = [], permission = { state: "granted" }) {
  return class ShownNotification {
    static get permission() {
      return permission.state;
    }
    constructor(title, options) {
      this.title = title;
      this.options = options;
      shown.push(this);
    }
    close() {}
  };
}

describe("@exact/notifications web adapter (local Beta slice)", () => {
  test("schedules reminders via ServiceWorker and routes validated tap-to-URL", async () => {
    const shown = [];
    const routed = [];
    const session = createNotificationsSession({
      sessionId: 1,
      generation: 1,
      allowedSchemes: ["https", "exact-notes"],
      allowedOrigins: ["https://notes.example"],
      serviceWorker: {
        async showNotification(title, options) {
          shown.push({ title, options });
        },
      },
      onTapUrl(event) {
        routed.push(event);
      },
    });

    const tag = await session.scheduleLocal({
      id: "note-42",
      title: "Review draft",
      body: "Open note 42",
      tapUrl: "https://notes.example/notes/42",
      data: { noteId: 42 },
    });
    expect(tag).toBe("exact.1.1.note-42");
    expect(shown.length).toBe(1);
    expect(shown[0].options.tag).toBe("exact.1.1.note-42");

    const tap = session.dispatchTap("note-42");
    expect(tap.tapUrl).toBe("https://notes.example/notes/42");
    expect(routed.length).toBe(1);

    expect(session.cancelLocal("note-42")).toBe(true);
    expect(session.scheduledIds()).toEqual([]);
    session.destroy();
  });

  test("enforces two-session isolation and deterministic destroy()", async () => {
    const notificationCtor = notificationDouble();
    const a = createNotificationsSession({ sessionId: 10, generation: 1, notificationCtor });
    const b = createNotificationsSession({ sessionId: 20, generation: 1, notificationCtor });

    await a.scheduleLocal({ id: "rem", title: "Session A" });
    await b.scheduleLocal({ id: "rem", title: "Session B" });
    expect(a.scopedTag("rem")).not.toBe(b.scopedTag("rem"));

    a.destroy();
    expect(a.isDestroyed()).toBe(true);
    expect(b.isDestroyed()).toBe(false);
    expect(b.scheduledIds()).toEqual(["rem"]);
    await expect(a.scheduleLocal({ id: "after", title: "No" })).rejects.toThrow(/destroyed/);

    b.destroy();
  });

  test("refuses malformed, javascript:, and out-of-allowlist tap URLs", async () => {
    expect(() => validateTapUrl("javascript:alert(1)")).toThrow(/forbidden scheme/);
    expect(() => validateTapUrl("file:///etc/passwd")).toThrow(/forbidden scheme/);
    expect(() =>
      validateTapUrl("https://evil.example/phish", {
        allowedSchemes: ["https"],
        allowedOrigins: ["https://notes.example"],
      }),
    ).toThrow(/outside session allowlist/);

    const session = createNotificationsSession({
      sessionId: 3,
      allowedSchemes: ["https"],
      allowedOrigins: ["https://notes.example"],
    });
    await expect(
      session.scheduleLocal({
        id: "bad-repeat",
        title: "Too fast",
        delayMs: 1000,
        repeats: true,
      }),
    ).rejects.toThrow(/repeating reminder/);
    session.destroy();
  });

  test("exports host/web-js implementation entry with zero *ForTest methods", async () => {
    const impl = implementation({ config: { sessionId: 5, serviceWorker: { async showNotification() {} } } });
    expect(Object.keys(impl).some((k) => k.endsWith("ForTest"))).toBe(false);
    const tag = await impl.scheduleLocal({ id: "host-1", title: "Hello" });
    expect(tag).toBe("exact.5.1.host-1");
    expect(impl.cancelLocal({ id: "host-1" })).toBe(true);
    impl.destroy();
  });

  test("refuses raw control chars, credentials and foreign custom-scheme hosts", () => {
    const opts = { allowedSchemes: ["https", "exact-notes"], allowedOrigins: ["https://notes.example", "exact-notes://notes.example"] };
    for (const bad of ["https://notes.example/a\tb", "https://notes.example\\@evil", "https://u:p@notes.example/", "exact-notes://evil.example/x", "exact-notes:///x"]) {
      expect(() => validateTapUrl(bad, opts)).toThrow(/invalid tapUrl/);
    }
    expect(validateTapUrl("exact-notes://notes.example/inbox", opts)).toBe("exact-notes://notes.example/inbox");
    expect(validateTapUrl("https://notes.example/n/1", opts)).toBe("https://notes.example/n/1");
  });

  test("emits the actions stream item in the shared JSON string shape", async () => {
    // Mirrors `host/web-js/modules.js`: emit(name, args) raises the event with `args` when it is an
    // array and with no arguments otherwise; the listener is called with the raised arguments.
    const heard = [];
    const emit = (name, args) => {
      const raised = Array.isArray(args) ? args : [];
      ((...values) => heard.push([name, values]))(...raised);
    };
    const impl = implementation({
      config: { sessionId: 6, allowedOrigins: ["https://notes.example"], serviceWorker: { async showNotification() {} } },
      emit,
    });
    await impl.scheduleLocal({ id: "note-remind-1", title: "T", tapUrl: "https://notes.example/n/1" });
    impl.dispatchTap({ id: "note-remind-1" });
    const expected =
      '{"notificationId":"note-remind-1","actionId":"default","foreground":true,"navigate":"https://notes.example/n/1","data":null}';
    expect(heard.length).toBe(1);
    const [name, values] = heard[0];
    expect(name).toBe("actions");
    expect(values.length).toBe(1);
    expect(typeof values[0]).toBe("string");
    expect(values[0]).toBe(expected);
    expect(JSON.parse(values[0])).toEqual({
      notificationId: "note-remind-1",
      actionId: "default",
      foreground: true,
      navigate: "https://notes.example/n/1",
      data: null,
    });
    expect(actionStreamItem({ notificationId: "note-remind-1", actionId: "default", navigate: "https://notes.example/n/1" })).toBe(expected);
    await impl.destroy();
  });

  test("repeating reminders fire every interval until cancelled", async () => {
    const shown = [];
    const session = createNotificationsSession({
      sessionId: 8,
      serviceWorker: { async showNotification(title) { shown.push(title); } },
    });
    const realSetInterval = globalThis.setInterval;
    globalThis.setInterval = (fn) => realSetInterval(fn, 5);
    try {
      await session.scheduleLocal({ id: "rep", title: "Again", delayMs: 60_000, repeats: true });
    } finally {
      globalThis.setInterval = realSetInterval;
    }
    await new Promise((r) => setTimeout(r, 40));
    expect(shown.length).toBeGreaterThanOrEqual(2);
    session.cancelLocal("rep");
    const count = shown.length;
    await new Promise((r) => setTimeout(r, 30));
    expect(shown.length).toBe(count);
    await session.destroy();
  });

  test("destroy during showNotification closes it, and destroy closes session-tagged notifications", async () => {
    const open = [];
    let release;
    const gate = new Promise((r) => { release = r; });
    const serviceWorker = {
      async showNotification(title, options) {
        // The slow notification appears only after destroy() has already swept the list.
        if (title === "slow") await gate;
        const shown = { tag: options.tag, close() { open.splice(open.indexOf(shown), 1); } };
        open.push(shown);
      },
      async getNotifications() { return [...open]; },
    };
    const other = { tag: "exact.99.1.keep", close() { throw new Error("closed another session"); } };
    open.push(other);
    const session = createNotificationsSession({ sessionId: 9, serviceWorker });
    await session.scheduleLocal({ id: "fast", title: "fast" });
    const pending = session.scheduleLocal({ id: "late", title: "slow" });
    await session.destroy();
    expect(open.map((n) => n.tag)).toEqual(["exact.99.1.keep"]);
    release();
    await pending;
    expect(open.map((n) => n.tag)).toEqual(["exact.99.1.keep"]);
    expect(session.scheduledIds()).toEqual([]);
  });

  test("seeded: a page that cannot show notifications refuses a reminder and keeps no record", async () => {
    const session = createNotificationsSession({ sessionId: 11, notificationCtor: null });
    for (const reminder of [{ id: "now", title: "t" }, { id: "later", title: "t", delayMs: 1_000 }]) {
      await expect(session.scheduleLocal(reminder)).rejects.toMatchObject({ code: "Unavailable" });
    }
    expect(session.scheduledIds()).toEqual([]);
    const impl = implementation({ config: { sessionId: 12 } });
    await expect(impl.scheduleLocal({ id: "host", title: "t" })).rejects.toMatchObject({ code: "Unavailable" });
    impl.destroy();
    session.destroy();
  });

  test("seeded: a repeating reminder that fires after a revoke stops and shows nothing on a later grant", async () => {
    const shown = [];
    const permission = { state: "granted" };
    const session = createNotificationsSession({ sessionId: 13, notificationCtor: notificationDouble(shown, permission) });
    const realSetInterval = globalThis.setInterval;
    const realClearInterval = globalThis.clearInterval;
    const live = new Set();
    globalThis.setInterval = (fn) => {
      const handle = realSetInterval(fn, 5);
      live.add(handle);
      return handle;
    };
    globalThis.clearInterval = (handle) => {
      live.delete(handle);
      realClearInterval(handle);
    };
    try {
      await session.scheduleLocal({ id: "rep", title: "Again", delayMs: 60_000, repeats: true });
      expect(live.size).toBe(1);
      permission.state = "denied";
      await new Promise((r) => setTimeout(r, 30));
      expect(session.scheduledIds()).toEqual([]);
      expect(live.size).toBe(0);
      permission.state = "granted";
      await new Promise((r) => setTimeout(r, 30));
      expect(shown.length).toBe(0);
    } finally {
      for (const handle of live) realClearInterval(handle);
      globalThis.setInterval = realSetInterval;
      globalThis.clearInterval = realClearInterval;
      session.destroy();
    }
  });

  test("long one-shot and repeating reminders (> 2^31-1 ms) wait in bounded chunks and support cancellation", async () => {
    const MAX_TIMER_MS = 2_147_483_647;
    const THIRTY_DAYS_MS = 2_592_000_000;
    const realSetTimeout = globalThis.setTimeout;
    const realClearTimeout = globalThis.clearTimeout;
    const realSetInterval = globalThis.setInterval;
    const realClearInterval = globalThis.clearInterval;

    let clock = 1_000_000;
    let nextId = 0;
    const scheduled = new Map();
    const recordedDelays = [];
    let intervalCalls = 0;

    globalThis.setTimeout = (fn, delay) => {
      const id = ++nextId;
      recordedDelays.push(delay);
      expect(delay).toBeGreaterThanOrEqual(0);
      expect(delay).toBeLessThanOrEqual(MAX_TIMER_MS);
      scheduled.set(id, { fn, at: clock + delay });
      return id;
    };
    globalThis.clearTimeout = (id) => {
      scheduled.delete(id);
    };
    globalThis.setInterval = (...args) => {
      intervalCalls += 1;
      return realSetInterval(...args);
    };
    globalThis.clearInterval = (...args) => realClearInterval(...args);

    const advanceTo = async (target) => {
      for (;;) {
        const next = [...scheduled.entries()]
          .filter(([, entry]) => entry.at <= target)
          .sort((a, b) => a[1].at - b[1].at || a[0] - b[0])[0];
        if (!next) break;
        const [id, entry] = next;
        scheduled.delete(id);
        clock = entry.at;
        entry.fn();
        await Promise.resolve();
      }
      clock = target;
    };

    const shown = [];
    const session = createNotificationsSession({
      sessionId: 14,
      now: () => clock,
      serviceWorker: {
        async showNotification(title, options) {
          shown.push({ at: clock, title, tag: options.tag });
        },
      },
    });

    try {
      await session.scheduleLocal({
        id: "once-30d",
        title: "One-shot 30d",
        delayMs: THIRTY_DAYS_MS,
      });
      await session.scheduleLocal({
        id: "repeat-30d",
        title: "Repeat 30d",
        delayMs: THIRTY_DAYS_MS,
        repeats: true,
      });
      await session.scheduleLocal({
        id: "cancel-30d",
        title: "Cancelled 30d",
        delayMs: MAX_TIMER_MS + 1,
      });

      expect(intervalCalls).toBe(0);
      expect(recordedDelays).toEqual([MAX_TIMER_MS, MAX_TIMER_MS, MAX_TIMER_MS]);

      // Nothing fires within the first chunk or right before due time.
      await advanceTo(1_000_000 + 150);
      expect(shown).toEqual([]);

      // Cancel one long reminder before its first chunk completes.
      expect(session.cancelLocal("cancel-30d")).toBe(true);

      // Advance past first chunk (2^31-1 ms), still before 30 days.
      await advanceTo(1_000_000 + MAX_TIMER_MS);
      expect(shown).toEqual([]);
      // Remaining waits for the two 30-day reminders were armed without firing cancelled one.
      expect(scheduled.size).toBe(2);

      // 1 ms before 30 days: still nothing fired.
      await advanceTo(1_000_000 + THIRTY_DAYS_MS - 1);
      expect(shown).toEqual([]);

      // At exactly 30 days: both one-shot and repeating fire once.
      await advanceTo(1_000_000 + THIRTY_DAYS_MS);
      expect(shown.map((s) => [s.title, s.at])).toEqual([
        ["One-shot 30d", 1_000_000 + THIRTY_DAYS_MS],
        ["Repeat 30d", 1_000_000 + THIRTY_DAYS_MS],
      ]);

      // Advance another full 30 days: only the repeating reminder fires a second time.
      await advanceTo(1_000_000 + 2 * THIRTY_DAYS_MS - 1);
      expect(shown.length).toBe(2);
      await advanceTo(1_000_000 + 2 * THIRTY_DAYS_MS);
      expect(shown.length).toBe(3);
      expect(shown[2]).toEqual({
        at: 1_000_000 + 2 * THIRTY_DAYS_MS,
        title: "Repeat 30d",
        tag: "exact.14.1.repeat-30d",
      });

      // Cancelling the repeating reminder prevents any third delivery.
      expect(session.cancelLocal("repeat-30d")).toBe(true);
      await advanceTo(1_000_000 + 4 * THIRTY_DAYS_MS);
      expect(shown.length).toBe(3);
      expect(scheduled.size).toBe(0);
    } finally {
      globalThis.setTimeout = realSetTimeout;
      globalThis.clearTimeout = realClearTimeout;
      globalThis.setInterval = realSetInterval;
      globalThis.clearInterval = realClearInterval;
      await session.destroy();
    }
  });

  test("cancel during pending showNotification prevents reappearance and closes stale notification", async () => {
    const open = [];
    const deferreds = [];
    const serviceWorker = {
      showNotification(title, options) {
        return new Promise((resolve) => {
          deferreds.push({
            title,
            options,
            finish() {
              const shown = {
                title,
                tag: options.tag,
                close() {
                  const idx = open.indexOf(shown);
                  if (idx >= 0) open.splice(idx, 1);
                },
              };
              open.push(shown);
              resolve();
            },
          });
        });
      },
      async getNotifications() {
        return [...open];
      },
    };

    const session = createNotificationsSession({ sessionId: 15, serviceWorker });

    // Case 1: Delayed one-shot timer fires, showNotification is pending, cancelLocal runs first.
    await session.scheduleLocal({ id: "reminder", title: "Old", delayMs: 1 });
    for (let i = 0; i < 50 && deferreds.length === 0; i++) {
      await new Promise((r) => setTimeout(r, 2));
    }
    expect(deferreds.length).toBe(1);
    expect(session.cancelLocal("reminder")).toBe(true);
    expect(session.scheduledIds()).toEqual([]);

    // Fulfilling the in-flight showNotification must NOT resurrect `reminder` and must close it.
    deferreds.shift().finish();
    await new Promise((r) => setTimeout(r, 10));
    expect(session.scheduledIds()).toEqual([]);
    expect(open).toEqual([]);

    // Case 2: Same-ID replacement where the older showNotification resolves AFTER the newer one.
    const olderPromise = session.scheduleLocal({
      id: "replace-me",
      title: "Older",
      tapUrl: "https://notes.example/old",
      data: { ver: 1 },
    });
    expect(deferreds.length).toBe(1);
    const olderShow = deferreds.shift();

    const newerPromise = session.scheduleLocal({
      id: "replace-me",
      title: "Newer",
      tapUrl: "https://notes.example/new",
      data: { ver: 2 },
    });
    expect(deferreds.length).toBe(1);
    const newerShow = deferreds.shift();

    // Newer finishes first, then older finishes last.
    newerShow.finish();
    await newerPromise;
    expect(session.scheduledIds()).toEqual(["replace-me"]);
    expect(open.map((n) => n.title)).toEqual(["Newer"]);

    olderShow.finish();
    await olderPromise;
    await new Promise((r) => setTimeout(r, 5));

    // Active state must still belong to Newer, and Newer's notification must remain open.
    expect(session.scheduledIds()).toEqual(["replace-me"]);
    const tap = session.dispatchTap("replace-me");
    expect(tap.tapUrl).toBe("https://notes.example/new");
    expect(tap.data).toEqual({ ver: 2 });
    expect(open.some((n) => n.title === "Newer")).toBe(true);

    // Case 3: Immediate delivery replaced by a delayed reminder; older delivery resolves last
    // and closes its stale notification while preserving the pending delayed replacement.
    const immediateOld = session.scheduleLocal({
      id: "delayed-replace",
      title: "ImmediateOld",
      tapUrl: "https://notes.example/imm",
    });
    expect(deferreds.length).toBe(1);
    const immShow = deferreds.shift();

    await session.scheduleLocal({
      id: "delayed-replace",
      title: "DelayedNew",
      delayMs: 60_000,
      tapUrl: "https://notes.example/delayed",
    });
    immShow.finish();
    await immediateOld;
    await new Promise((r) => setTimeout(r, 5));

    expect(open.filter((n) => n.tag === "exact.15.1.delayed-replace")).toEqual([]);
    expect(session.scheduledIds()).toEqual(["delayed-replace", "replace-me"]);
    expect(session.dispatchTap("delayed-replace").tapUrl).toBe("https://notes.example/delayed");

    await session.destroy();
  });

  test("regression: validateTapUrl rejects dot/encoded traversal, replacement closes shown SW notification, and rejected showNotification leaves no phantom ID", async () => {
    const opts = { allowedSchemes: ["https"], allowedOrigins: ["https://notes.example"] };
    for (const bad of [
      "https://notes.example/notes/../admin",
      "https://notes.example/notes/%2e%2e/admin",
      "https://notes.example/notes/%2E/admin",
      "https://notes.example/./admin",
    ]) {
      expect(() => validateTapUrl(bad, opts)).toThrow(/traversal/);
    }

    // Replacing a displayed SW notification with a delayed reminder closes the shown SW notification.
    const open = [];
    let shouldFail = false;
    const serviceWorker = {
      async showNotification(title, options) {
        if (shouldFail) throw new Error("sw show failed");
        const entry = {
          title,
          tag: options.tag,
          close() {
            const i = open.indexOf(entry);
            if (i >= 0) open.splice(i, 1);
          },
        };
        open.push(entry);
      },
      async getNotifications() {
        return [...open];
      },
    };
    const session = createNotificationsSession({ sessionId: 22, serviceWorker });
    await session.scheduleLocal({ id: "r1", title: "Immediate" });
    expect(open.length).toBe(1);
    await session.scheduleLocal({ id: "r1", title: "Delayed", delayMs: 60_000 });
    expect(open.length).toBe(0);
    expect(session.cancelLocal("r1")).toBe(true);
    expect(open.length).toBe(0);

    // Rejected immediate showNotification leaves no phantom entry in scheduledIds().
    shouldFail = true;
    await expect(session.scheduleLocal({ id: "boom", title: "Fail" })).rejects.toThrow(/sw show failed/);
    expect(session.scheduledIds()).toEqual([]);

    await session.destroy();
  });
});
