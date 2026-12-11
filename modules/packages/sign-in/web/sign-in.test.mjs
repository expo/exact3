import { describe, expect, test } from "bun:test";
import { createAppleSignInSession, hashNonceSha256Hex } from "./apple.mjs";
import { createGoogleSignInSession } from "./google.mjs";
import { createSignInSession } from "./sign-in.mjs";

function makeJwt(claims) {
  const b64url = (obj) =>
    btoa(JSON.stringify(obj)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
  return `${b64url({ alg: "RS256", typ: "JWT" })}.${b64url(claims)}.sig`;
}

describe("@exact/sign-in web adapters (P9 slices + combined)", () => {
  test("verifies JWT nonce claim, enforces non-empty origin, accepts { userId }, and enforces synchronous Busy lock", async () => {
    const rawNonce = "fresh-web-nonce-0123456789";
    const expectedHash = await hashNonceSha256Hex(rawNonce);
    expect(expectedHash.length).toBe(64);

    let releaseFirst;
    let firstEnteredResolve;
    const firstEntered = new Promise((r) => {
      firstEnteredResolve = r;
    });
    const bridge = {
      async authenticate({ provider, hashedNonce }) {
        if (releaseFirst === undefined) {
          await new Promise((r) => {
            releaseFirst = r;
            firstEnteredResolve();
          });
        }
        return {
          origin: "https://app.exact.example",
          identityToken: makeJwt({ sub: `${provider}-u1`, nonce: hashedNonce }),
          userId: `${provider}-u1`,
        };
      },
    };

    // Standalone Apple P9 slice.
    const appleSlice = createAppleSignInSession({
      appleClientId: "com.exact.notes",
      allowedOrigin: "https://app.exact.example",
      providerBridge: bridge,
    });

    // Synchronous concurrency check: second call BEFORE first await completes MUST fail Busy!
    const firstPromise = appleSlice.signInWithApple({ nonce: rawNonce });
    await expect(appleSlice.signInWithApple({ nonce: rawNonce })).rejects.toMatchObject({
      code: "Busy",
    });
    await firstEntered;
    releaseFirst();
    const apple = await firstPromise;
    expect(apple.provider).toBe("apple");
    expect(apple.userId).toBe("apple-u1");

    // getAppleCredentialState MUST accept { userId } and refuse bare strings.
    expect(await appleSlice.getAppleCredentialState({ userId: "apple-u1" })).toBe("authorized");
    await expect(appleSlice.getAppleCredentialState("apple-u1")).rejects.toMatchObject({
      code: "InvalidArgument",
    });

    appleSlice.revokeCredential("apple-u1");
    expect(await appleSlice.getAppleCredentialState({ userId: "apple-u1" })).toBe("revoked");

    // Standalone Google P9 slice.
    const googleSlice = createGoogleSignInSession({
      googleClientId: "google-client-123",
      allowedOrigin: "https://app.exact.example",
      providerBridge: {
        async authenticate({ hashedNonce }) {
          return {
            origin: "https://app.exact.example",
            identityToken: makeJwt({ sub: "google-u1", nonce: hashedNonce }),
            userId: "google-u1",
          };
        },
      },
    });
    const google = await googleSlice.signInWithGoogle({ nonce: rawNonce });
    expect(google.provider).toBe("google");
    expect(google.userId).toBe("google-u1");

    appleSlice.destroy();
    await expect(appleSlice.signInWithApple({ nonce: rawNonce })).rejects.toMatchObject({
      code: "SESSION_DESTROYED",
    });
    expect(googleSlice.isDestroyed()).toBe(false);
    googleSlice.destroy();
  });

  test("seeded: rejects spoofed response.hashedNonce when JWT nonce claim mismatches, missing allowedOrigin, and cross-origin", async () => {
    const rawNonce = "fresh-web-nonce-9876543210";

    // Even if response echoes response.hashedNonce === hashedNonce, JWT nonce mismatch MUST fail!
    const spoofedJwtSession = createSignInSession({
      appleClientId: "com.exact.notes",
      allowedOrigin: "https://app.exact.example",
      providerBridge: {
        async authenticate({ hashedNonce }) {
          return {
            origin: "https://app.exact.example",
            identityToken: makeJwt({ sub: "u", nonce: "0".repeat(64) }),
            userId: "u",
            hashedNonce, // Untrusted echoed field must be ignored!
          };
        },
      },
    });
    await expect(spoofedJwtSession.signInWithApple({ nonce: rawNonce })).rejects.toMatchObject({
      code: "NonceMismatch",
    });

    // Missing allowedOrigin (when globalThis.location is unset) MUST fail closed, never skip origin check!
    const noOriginSession = createGoogleSignInSession({
      googleClientId: "g-1",
      allowedOrigin: "",
      providerBridge: {
        async authenticate({ hashedNonce }) {
          return {
            origin: "https://app.exact.example",
            identityToken: makeJwt({ sub: "u", nonce: hashedNonce }),
            userId: "u",
          };
        },
      },
    });
    await expect(noOriginSession.signInWithGoogle({ nonce: rawNonce })).rejects.toMatchObject({
      code: "InvalidOrigin",
    });

    const badOriginSession = createSignInSession({
      googleClientId: "g-1",
      allowedOrigin: "https://app.exact.example",
      providerBridge: {
        async authenticate({ hashedNonce }) {
          return {
            origin: "https://evil.example",
            identityToken: makeJwt({ sub: "u", nonce: hashedNonce }),
            userId: "u",
          };
        },
      },
    });
    await expect(badOriginSession.signInWithGoogle({ nonce: rawNonce })).rejects.toMatchObject({
      code: "OriginMismatch",
    });

    spoofedJwtSession.destroy();
    expect(badOriginSession.isDestroyed()).toBe(false);
    badOriginSession.destroy();
    noOriginSession.destroy();
  });

  test("seeded: Apple userId is the token sub, never the per-response authorization code", async () => {
    const rawNonce = "fresh-web-nonce-sub-0123456789";
    let n = 0;
    const appleWindow = {
      location: { origin: "https://app.exact.example" },
      AppleID: {
        auth: {
          async signIn({ nonce }) {
            n += 1;
            return {
              authorization: {
                code: `one-time-code-${n}`,
                id_token: makeJwt({ sub: "apple-stable-sub", nonce }),
              },
            };
          },
        },
      },
    };
    const session = createAppleSignInSession({
      appleClientId: "com.exact.notes",
      allowedOrigin: "https://app.exact.example",
      window: appleWindow,
    });
    const first = await session.signInWithApple({ nonce: rawNonce });
    const second = await session.signInWithApple({ nonce: rawNonce });
    expect(n).toBe(2);
    expect(first.userId).toBe("apple-stable-sub");
    expect(second.userId).toBe(first.userId);
    session.revokeCredential(first.userId);
    expect(await session.getAppleCredentialState({ userId: second.userId })).toBe("revoked");

    // A bridge-supplied userId never overrides the token's sub.
    const spoof = createAppleSignInSession({
      appleClientId: "com.exact.notes",
      allowedOrigin: "https://app.exact.example",
      providerBridge: {
        async authenticate({ hashedNonce }) {
          return {
            origin: "https://app.exact.example",
            identityToken: makeJwt({ sub: "real-sub", nonce: hashedNonce }),
            userId: "one-time-code-9",
          };
        },
      },
    });
    expect((await spoof.signInWithApple({ nonce: rawNonce })).userId).toBe("real-sub");
    session.destroy();
    spoof.destroy();
  });

  test("seeded: Google prompt dismissal settles and a retry can start; destroy settles a hung attempt", async () => {
    const rawNonce = "fresh-web-nonce-gis-0123456789";
    let config;
    let prompts = 0;
    let cancels = 0;
    const gisWindow = {
      location: { origin: "https://app.exact.example" },
      google: {
        accounts: {
          id: {
            initialize(c) {
              config = c;
            },
            prompt(listener) {
              prompts += 1;
              if (prompts === 1) {
                listener({
                  isNotDisplayed: () => false,
                  isSkippedMoment: () => false,
                  isDismissedMoment: () => true,
                  getDismissedReason: () => "cancel_called",
                });
                return;
              }
              if (prompts === 2) {
                listener({
                  isNotDisplayed: () => false,
                  isSkippedMoment: () => false,
                  isDismissedMoment: () => true,
                  getDismissedReason: () => "credential_returned",
                });
                config.callback({ credential: makeJwt({ sub: "g-sub", nonce: config.nonce }) });
              }
              // Later prompts never report an outcome.
            },
            cancel() {
              cancels += 1;
            },
          },
        },
      },
    };
    const session = createGoogleSignInSession({
      googleClientId: "google-client-123",
      allowedOrigin: "https://app.exact.example",
      window: gisWindow,
    });
    await expect(session.signInWithGoogle({ nonce: rawNonce })).rejects.toMatchObject({
      code: "Cancelled",
    });
    const retried = await session.signInWithGoogle({ nonce: rawNonce });
    expect(retried.userId).toBe("g-sub");

    // A prompt that never reports: cancel() releases the lock, then destroy() settles another.
    const hung = session.signInWithGoogle({ nonce: rawNonce });
    await new Promise((r) => setTimeout(r, 0));
    session.cancel();
    await expect(hung).rejects.toMatchObject({ code: "Cancelled" });
    expect(cancels).toBe(1);
    const hung2 = session.signInWithGoogle({ nonce: rawNonce });
    await new Promise((r) => setTimeout(r, 0));
    session.destroy();
    await expect(hung2).rejects.toMatchObject({ code: "SESSION_DESTROYED" });

    // A provider that never settles is bounded by the timeout.
    const bounded = createGoogleSignInSession({
      googleClientId: "google-client-123",
      allowedOrigin: "https://app.exact.example",
      signInTimeoutMs: 10,
      providerBridge: { authenticate: () => new Promise(() => {}) },
    });
    await expect(bounded.signInWithGoogle({ nonce: rawNonce })).rejects.toMatchObject({
      code: "Timeout",
    });
    await expect(bounded.signInWithGoogle({ nonce: rawNonce })).rejects.toMatchObject({
      code: "Timeout",
    });
    bounded.destroy();
  });

  test("seeded: cancel, destroy or timeout during the nonce digest settles and shows no prompt", async () => {
    const rawNonce = "fresh-web-nonce-gis-0123456789";
    for (const stop of ["destroy", "cancel", "timeout"]) {
      let prompts = 0;
      let releaseDigest;
      const subtle = {
        digest: () =>
          new Promise((r) => {
            releaseDigest = () => r(new Uint8Array(32).buffer);
          }),
      };
      const gisWindow = {
        location: { origin: "https://app.exact.example" },
        google: {
          accounts: {
            id: {
              initialize() {},
              prompt() {
                prompts += 1;
              },
            },
          },
        },
      };
      const session = createGoogleSignInSession({
        googleClientId: "google-client-123",
        allowedOrigin: "https://app.exact.example",
        window: gisWindow,
        subtle,
        signInTimeoutMs: stop === "timeout" ? 10 : 300000,
      });
      const pending = session.signInWithGoogle({ nonce: rawNonce });
      if (stop === "destroy") session.destroy();
      if (stop === "cancel") session.cancel();
      let timer;
      const late = new Promise((_, reject) => {
        timer = setTimeout(() => reject(Object.assign(new Error("late"), { code: "NotSettled" })), 1000);
      });
      await expect(Promise.race([pending, late]).finally(() => clearTimeout(timer))).rejects.toMatchObject({
        code: { destroy: "SESSION_DESTROYED", cancel: "Cancelled", timeout: "Timeout" }[stop],
      });
      releaseDigest();
      await new Promise((r) => setTimeout(r, 0));
      expect(prompts).toBe(0);
      session.destroy();
    }
  });

  test("seeded: an Apple destroy() after the nonce digest settles opens no sheet", async () => {
    // destroy() runs a growing number of microtask hops after the digest settles, so one run
    // lands between the digest's answer and the provider call, whatever the engine's await cost.
    let attempts = 0;
    let lateSheets = 0;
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
      const providerBridge = {
        authenticate() {
          if (session.isDestroyed()) lateSheets += 1;
          return new Promise(() => {});
        },
      };
      session = createAppleSignInSession({
        appleClientId: "apple-client-123",
        allowedOrigin: "https://app.exact.example",
        subtle,
        providerBridge,
      });
      await expect(session.signInWithApple({ nonce: "fresh-web-nonce-apple-0123456789" })).rejects.toMatchObject({
        code: "SESSION_DESTROYED",
      });
      attempts += 1;
    }
    expect(attempts).toBe(12);
    expect(lateSheets).toBe(0);
  });

  test("regression: getAppleCredentialState fails closed to not-found and Apple sign-in supports cancel/timeout without unhandled rejections", async () => {
    const rawNonce = "fresh-web-nonce-apple-9876543210";
    let rejectLateProvider;
    const session = createAppleSignInSession({
      appleClientId: "com.exact.notes",
      allowedOrigin: "https://app.exact.example",
      signInTimeoutMs: 5000,
      providerBridge: {
        authenticate() {
          return new Promise((_resolve, reject) => {
            rejectLateProvider = reject;
          });
        },
      },
    });
    // Unknown user MUST fail closed to "not-found", never "authorized".
    expect(await session.getAppleCredentialState({ userId: "never-signed-in" })).toBe("not-found");

    // cancel() settles a hung Apple attempt and frees the single-flight lock.
    const pending = session.signInWithApple({ nonce: rawNonce });
    await new Promise((r) => setTimeout(r, 0));
    session.cancel();
    await expect(pending).rejects.toMatchObject({ code: "Cancelled" });
    // Late rejection from provider must not trigger unhandled rejection.
    rejectLateProvider?.(new Error("late failure"));
    await new Promise((r) => setTimeout(r, 0));

    // Timeout also settles and releases the lock.
    const timed = createAppleSignInSession({
      appleClientId: "com.exact.notes",
      allowedOrigin: "https://app.exact.example",
      signInTimeoutMs: 10,
      providerBridge: { authenticate: () => new Promise(() => {}) },
    });
    await expect(timed.signInWithApple({ nonce: rawNonce })).rejects.toMatchObject({
      code: "Timeout",
    });
    session.destroy();
    timed.destroy();
  });
});
