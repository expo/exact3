import { describe, expect, test } from "bun:test";
import { actionStreamItem, createNotificationsSession, implementation, validateTapUrl } from "./notifications.mjs";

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
    const a = createNotificationsSession({ sessionId: 10, generation: 1 });
    const b = createNotificationsSession({ sessionId: 20, generation: 1 });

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
    const impl = implementation({ config: { sessionId: 5 } });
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
      config: { sessionId: 6, allowedOrigins: ["https://notes.example"] },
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
});
