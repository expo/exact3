import { describe, expect, test } from "bun:test";
import { createPhotosSession, implementation, validatePickedFile } from "./photos.mjs";

// A stand-in for `<input type="file">`: records listeners and `click()`, and lets a test
// play the user's choice back as a `change` or `cancel` event.
function fakeInput() {
  const listeners = new Map();
  return {
    clicks: 0,
    files: null,
    removed: false,
    addEventListener(type, fn) {
      listeners.set(type, [...(listeners.get(type) ?? []), fn]);
    },
    removeEventListener(type, fn) {
      listeners.set(type, (listeners.get(type) ?? []).filter((f) => f !== fn));
    },
    listenerCount: () => [...listeners.values()].reduce((n, l) => n + l.length, 0),
    click() {
      this.clicks += 1;
    },
    remove() {
      this.removed = true;
    },
    choose(files) {
      this.files = files;
      for (const fn of listeners.get("change") ?? []) fn();
    },
    cancel() {
      for (const fn of listeners.get("cancel") ?? []) fn();
    },
  };
}

function sessionWith(opts = {}) {
  const inputs = [];
  const session = createPhotosSession({
    createInput: () => {
      const input = fakeInput();
      inputs.push(input);
      return input;
    },
    ...opts,
  });
  return { session, inputs };
}

describe("@exact/photos web adapter (file input picker Beta slice)", () => {
  test("picks validated images/videos through the input element and revokes URLs on destroy()", async () => {
    const revoked = [];
    const { session, inputs } = sessionWith({
      sessionId: 1,
      maxCount: 2,
      maxBytesPerItem: 1024,
      revokeObjectURL: (url) => revoked.push(url),
    });
    const pick = session.pickMedia({ userActivation: true, foreground: true });
    const input = inputs[0];
    expect(input.clicks).toBe(1);
    expect(input.type).toBe("file");
    expect(input.multiple).toBe(true);
    expect(input.accept).toContain("image/png");
    expect(input.accept).toContain("video/mp4");
    input.choose([
      { name: "note.png", type: "image/png", size: 512 },
      { name: "clip.mp4", type: "video/mp4", size: 800 },
    ]);
    const picked = await pick;
    expect(picked.map((p) => p.kind)).toEqual(["image", "video"]);
    expect(input.listenerCount()).toBe(0);

    session.destroy();
    expect(revoked.length).toBe(2);
    expect(session.stagedCount()).toBe(0);
    await expect(session.pickMedia()).rejects.toThrow(/destroyed/);
  });

  test("cancel settles as Cancelled and destroy() during a pick rejects and detaches listeners", async () => {
    const { session, inputs } = sessionWith({ sessionId: 2 });
    const cancelled = session.pickMedia();
    inputs[0].cancel();
    await expect(cancelled).rejects.toThrow(/Cancelled/);
    expect(inputs[0].listenerCount()).toBe(0);

    const open = session.pickMedia();
    await expect(session.pickMedia()).rejects.toThrow(/busy/);
    session.destroy();
    await expect(open).rejects.toThrow(/destroyed/);
    expect(inputs[1].listenerCount()).toBe(0);
    expect(inputs[1].removed).toBe(true);
  });

  test("one bad file refuses the whole batch before any object URL or staged item", async () => {
    const created = [];
    const { session, inputs } = sessionWith({
      sessionId: 3,
      maxCount: 4,
      createObjectURL: (f) => {
        created.push(f.name);
        return `blob:${f.name}`;
      },
    });
    const pick = session.pickMedia();
    inputs[0].choose([
      { name: "ok.png", type: "image/png", size: 10 },
      { name: "bad.svg", type: "image/svg+xml", size: 10 },
    ]);
    await expect(pick).rejects.toThrow(/unsupported MIME/);
    expect(created).toEqual([]);
    expect(session.stagedCount()).toBe(0);
  });

  test("an object URL that fails mid-batch revokes the batch's earlier URLs and stages nothing", async () => {
    const revoked = [];
    const { session, inputs } = sessionWith({
      sessionId: 4,
      maxCount: 4,
      createObjectURL: (f) => {
        if (f.name === "second.png") throw new Error("object URL quota");
        return `blob:${f.name}`;
      },
      revokeObjectURL: (url) => revoked.push(url),
    });
    const pick = session.pickMedia();
    inputs[0].choose([
      { name: "first.png", type: "image/png", size: 10 },
      { name: "second.png", type: "image/png", size: 10 },
    ]);
    await expect(pick).rejects.toThrow(/object URL quota/);
    expect(revoked).toEqual(["blob:first.png"]);
    expect(session.stagedCount()).toBe(0);

    session.destroy();
    expect(revoked).toEqual(["blob:first.png"]);
  });

  test("refuses SVG/HTML/oversize/over-limit files and enforces two-session isolation", async () => {
    expect(() => validatePickedFile({ type: "image/svg+xml", size: 100 })).toThrow(/unsupported MIME/);
    expect(() => validatePickedFile({ type: "text/html", size: 100 })).toThrow(/unsupported MIME/);
    expect(() => validatePickedFile({ type: "image/png", size: 2048 }, { maxBytesPerItem: 512 })).toThrow(
      /file size/,
    );

    const revokedA = [];
    const revokedB = [];
    const a = sessionWith({ sessionId: 10, maxCount: 1, revokeObjectURL: (u) => revokedA.push(u) });
    const b = sessionWith({ sessionId: 20, maxCount: 2, revokeObjectURL: (u) => revokedB.push(u) });
    const png = (name) => ({ name, type: "image/png", size: 10 });

    const over = a.session.pickMedia();
    a.inputs[0].choose([png("1.png"), png("2.png")]);
    await expect(over).rejects.toThrow(/exceeds limit/);

    const pa = a.session.pickMedia();
    a.inputs[1].choose([png("a.png")]);
    await pa;
    const pb = b.session.pickMedia();
    b.inputs[0].choose([png("b.png")]);
    await pb;

    a.session.destroy();
    expect(revokedA.length).toBe(1);
    expect(revokedB.length).toBe(0);
    expect(b.session.stagedCount()).toBe(1);
    b.session.destroy();
    expect(revokedB.length).toBe(1);
  });

  test("exports host/web-js implementation entry with no selectFiles or *ForTest surface", async () => {
    const inputs = [];
    const impl = implementation({
      config: {
        sessionId: 9,
        maxCount: 2,
        createInput: () => {
          const input = fakeInput();
          inputs.push(input);
          return input;
        },
      },
    });
    expect(Object.keys(impl).some((k) => k.endsWith("ForTest"))).toBe(false);
    const pick = impl.pickMedia({ userActivation: true, foreground: true, selectFiles: () => [] });
    expect(inputs[0].clicks).toBe(1);
    inputs[0].choose([new File([new Uint8Array(42)], "a.png", { type: "image/png" })]);
    const items = await pick;
    expect(items.length).toBe(1);
    expect(items[0].objectUrl.startsWith("blob:")).toBe(true);
    impl.destroy();
  });

  test("regression: NaN/non-finite bounds are rejected and synchronous showPicker() or click() refusal does not wedge session", async () => {
    expect(() => validatePickedFile({ type: "image/jpeg", size: Number.NaN })).toThrow(/file size/);
    expect(() => validatePickedFile({ type: "image/jpeg", size: Number.POSITIVE_INFINITY })).toThrow(
      /file size/,
    );
    expect(() => validatePickedFile({ type: "image/jpeg", size: 10 }, { maxBytesPerItem: Number.NaN })).toThrow(
      /maxBytesPerItem/,
    );
    expect(() => createPhotosSession({ sessionId: 50, maxCount: Number.NaN })).toThrow(/maxCount/);
    expect(() => createPhotosSession({ sessionId: 50, maxBytesPerItem: Number.NaN })).toThrow(
      /maxBytesPerItem/,
    );

    let throwFirst = true;
    const inputs = [];
    const session = createPhotosSession({
      sessionId: 51,
      maxCount: 2,
      createInput: () => {
        const input = fakeInput();
        if (inputs.length === 0) {
          input.showPicker = () => {
            throw new Error("user gesture required");
          };
        }
        const origClick = input.click.bind(input);
        input.click = () => {
          if (throwFirst) {
            throwFirst = false;
            throw new Error("picker click blocked");
          }
          origClick();
        };
        inputs.push(input);
        return input;
      },
    });
    await expect(session.pickMedia()).rejects.toThrow(/user gesture required/);
    expect(inputs[0].listenerCount()).toBe(0);
    await expect(session.pickMedia()).rejects.toThrow(/picker click blocked/);
    expect(inputs[1].listenerCount()).toBe(0);

    // Subsequent pick succeeds without wedging with "picker-sheet busy".
    const nextPick = session.pickMedia();
    inputs[2].choose([{ name: "ok.png", type: "image/png", size: 12 }]);
    const items = await nextPick;
    expect(items.length).toBe(1);
    session.destroy();
  });
});
