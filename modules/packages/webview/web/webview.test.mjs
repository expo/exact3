import { describe, expect, test } from "bun:test";
import {
  createWebViewSession,
  DeclaredRefusalError,
  DEFAULT_SANDBOX,
  implementation,
  PARTITION_ADMIN_REFUSAL,
  roster,
  validateSandboxAttribute,
} from "./webview.mjs";

describe("@exact/webview web adapter (sandboxed iframe + declared partition admin refusal)", () => {
  test("mounts sandboxed iframe, enforces URL allowlist, and refuses partition admin", () => {
    const session = createWebViewSession({
      appId: "app.shop",
      sessionId: 1,
      allowedOrigins: ["https://checkout.example"],
    });

    const { viewId, iframe, sandbox } = session.mount({
      src: "https://checkout.example/pay/123",
    });
    expect(sandbox).toBe(DEFAULT_SANDBOX);
    expect(iframe.attributes.sandbox).toBe(DEFAULT_SANDBOX);
    expect(iframe.src).toBe("https://checkout.example/pay/123");

    expect(session.navigate(viewId, "https://checkout.example/confirm")).toBe(
      "https://checkout.example/confirm",
    );
    expect(() => session.navigate(viewId, "https://phishing.example/steal")).toThrow(
      /outside allowlist/,
    );
    expect(() => session.navigate(viewId, "javascript:alert(1)")).toThrow(/refused/);

    // Explicit schema-declared refusal for webview.partition.admin on Web (LLP 1209.003 D1 row 8).
    for (const op of ["listPartitions", "clearPartition", "deletePartition"]) {
      let caught = null;
      try {
        session[op]();
      } catch (err) {
        caught = err;
      }
      expect(caught).toBeInstanceOf(DeclaredRefusalError);
      expect(caught.code).toBe("declared.refusal");
      expect(caught.capability).toBe("webview.partition.admin");
      expect(caught.reason).toBe(PARTITION_ADMIN_REFUSAL);
    }

    session.destroy();
    expect(iframe.removed).toBe(true);
    expect(session.liveCount()).toBe(0);
    expect(() => session.mount({ src: "https://checkout.example/new" })).toThrow(/destroyed/);
  });

  test("refuses unsafe sandbox escape tokens and isolates two sessions", () => {
    expect(() => validateSandboxAttribute("allow-scripts allow-top-navigation")).toThrow(
      /unsafe iframe sandbox token/,
    );
    const a = createWebViewSession({
      appId: "app.shop",
      sessionId: 10,
      allowedOrigins: ["https://checkout.example"],
    });
    const b = createWebViewSession({
      appId: "app.notes",
      sessionId: 20,
      allowedOrigins: ["https://sso.example"],
    });
    a.mount({ src: "https://checkout.example/cart" });
    b.mount({ src: "https://sso.example/login" });
    a.destroy();
    expect(a.liveCount()).toBe(0);
    expect(b.liveCount()).toBe(1);
    b.destroy();
  });

  test("exports host/web-js implementation + roster.WebView with zero *ForTest methods", () => {
    const impl = implementation({
      config: { appId: "app.shop", sessionId: 4, allowedOrigins: ["https://checkout.example"] },
    });
    expect(Object.keys(impl).some((k) => k.endsWith("ForTest"))).toBe(false);
    const appended = [];
    const loads = [];
    const view = new roster.WebView.view({
      implementation: impl,
      element: { appendChild: (child) => appended.push(child) },
      props: { src: "https://checkout.example/start" },
      events: { emit: (name, payload) => loads.push([name, payload]) },
      view: "1",
    });
    expect(appended.length).toBe(1);
    const iframe = appended[0];
    // `load` fires from the frame, not from the navigation request.
    expect(loads).toEqual([]);
    iframe.listeners.get("load")();
    expect(loads).toEqual([["load", "https://checkout.example/start"]]);
    view.setProps({ src: "https://checkout.example/done" });
    expect(iframe.src).toBe("https://checkout.example/done");
    iframe.listeners.get("load")();
    expect(loads[1]).toEqual(["load", "https://checkout.example/done"]);
    // Re-rendering with the same src does not reload the frame.
    iframe.src = "sentinel";
    view.setProps({ src: "https://checkout.example/done" });
    expect(iframe.src).toBe("sentinel");
    // destroy() detaches the listener and unmounts the view from the session.
    view.destroy();
    expect(iframe.listeners.size).toBe(0);
    expect(iframe.removed).toBe(true);
    expect(impl.unmount(1)).toBe(false);
    impl.destroy();
  });

  test("default sandbox omits allow-same-origin; a same-origin escapable frame is refused", () => {
    expect(DEFAULT_SANDBOX.split(" ")).not.toContain("allow-same-origin");
    const session = createWebViewSession({
      appId: "app.shop",
      sessionId: 5,
      allowedOrigins: ["https://app.example", "https://checkout.example"],
      sandbox: "allow-scripts allow-same-origin",
      hostOrigin: "https://app.example",
    });
    expect(() => session.mount({ src: "https://app.example/inner" })).toThrow(/escape its sandbox/);
    const { viewId } = session.mount({ src: "https://checkout.example/pay" });
    expect(() => session.navigate(viewId, "https://app.example/inner")).toThrow(/escape its sandbox/);
    expect(session.unmount(viewId)).toBe(true);
    expect(session.liveCount()).toBe(0);
    session.destroy();
  });

  test("rejects control characters, whitespace, and backslashes before parsing", () => {
    const session = createWebViewSession({
      appId: "app.shop",
      sessionId: 6,
      allowedOrigins: ["https://checkout.example"],
    });
    for (const bad of [
      "https://checkout.example/a\tb",
      "https://checkout.example/a b",
      "https://checkout.example\\@evil.example/",
      "https://checkout.example/\u0000",
      "https://checkout.example/\u007f",
    ]) {
      expect(() => session.mount({ src: bad })).toThrow(/whitespace, backslashes, or control/);
    }
    session.destroy();
  });

  test("normalizes sandbox tokens ASCII case-insensitively before frame creation", () => {
    const forbiddenVariants = [
      "allow-top-navigation",
      "ALLOW-TOP-NAVIGATION",
      "Allow-Top-Navigation",
      "allow-top-navigation-by-user-activation",
      "ALLOW-TOP-NAVIGATION-BY-USER-ACTIVATION",
      "Allow-Top-Navigation-By-User-Activation",
      "allow-popups-to-escape-sandbox",
      "ALLOW-POPUPS-TO-ESCAPE-SANDBOX",
      "Allow-Popups-To-Escape-Sandbox",
    ];
    for (const token of forbiddenVariants) {
      expect(() => validateSandboxAttribute(`ALLOW-SCRIPTS\t${token}`)).toThrow(
        /unsafe iframe sandbox token/,
      );
      let created = 0;
      expect(() =>
        createWebViewSession({
          appId: "app.shop",
          sessionId: 7,
          allowedOrigins: ["https://checkout.example"],
          sandbox: `Allow-Scripts ${token}`,
          createIframe: () => {
            created += 1;
            return { setAttribute() {}, remove() {} };
          },
        }),
      ).toThrow(/unsafe iframe sandbox token/);
      expect(created).toBe(0);
    }

    const escapableVariants = [
      "ALLOW-SCRIPTS ALLOW-SAME-ORIGIN",
      "Allow-Scripts\tAllow-Same-Origin",
      "allow-scripts\nALLOW-SAME-ORIGIN",
      "ALLOW-SCRIPTS\r\fallow-same-origin",
    ];
    for (const sandbox of escapableVariants) {
      let created = 0;
      const session = createWebViewSession({
        appId: "app.shop",
        sessionId: 8,
        allowedOrigins: ["https://app.example", "https://checkout.example"],
        sandbox,
        hostOrigin: "https://app.example",
        createIframe: () => {
          created += 1;
          return {
            attributes: {},
            setAttribute(k, v) {
              this.attributes[k] = v;
            },
            remove() {},
          };
        },
      });
      expect(() => session.mount({ src: "https://app.example/inner" })).toThrow(/escape its sandbox/);
      expect(created).toBe(0);

      const { viewId, iframe, sandbox: serialized } = session.mount({
        src: "https://checkout.example/pay",
      });
      expect(created).toBe(1);
      expect(serialized).toBe("allow-scripts allow-same-origin");
      expect(iframe.attributes.sandbox).toBe("allow-scripts allow-same-origin");
      expect(() => session.navigate(viewId, "https://app.example/inner")).toThrow(/escape its sandbox/);
      session.destroy();
    }

    // Non-ASCII whitespace (e.g. U+00A0 NBSP) is not an HTML ASCII whitespace separator.
    expect(validateSandboxAttribute("  ALLOW-SCRIPTS\t\nALLOW-FORMS  ")).toBe(
      "allow-scripts allow-forms",
    );
  });
});
