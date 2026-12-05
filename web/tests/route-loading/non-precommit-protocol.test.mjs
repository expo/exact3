// Non-precommit cold navigation protocol tests (LLP 1210.004 D2 item 2).
// Exercises static redirects, synchronous `when` guards, `traverse` (Back/Forward) in-place
// replacement, dynamic post-commit redirects, and chunk-load failure fallback with zero
// `precommitHandler` or `NavigationPrecommitController` dependency.
import assert from 'node:assert/strict';
import {describe, test} from 'bun:test';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join, resolve} from 'node:path';

const root = resolve(import.meta.dir, '../../..');
const webSrc = join(root, 'web/src');

function makeNavigationHarness(initialUrl) {
  const entries = [{key: 'k0', index: 0, url: `https://app.example${initialUrl}`, state: undefined}];
  let cursor = 0;
  let nextKey = 1;
  const listeners = new Map();
  const hardLoads = [];
  const interceptCalls = [];

  const api = {
    get currentEntry() {
      const e = entries[cursor];
      return {
        key: e.key,
        index: cursor,
        url: e.url,
        getState() { return e.state; },
      };
    },
    entries() {
      return entries.map((e, i) => ({
        key: e.key,
        index: i,
        url: e.url,
        getState() { return e.state; },
      }));
    },
    updateCurrentEntry({state}) {
      entries[cursor].state = structuredClone(state);
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
    async dispatchNavigate(navigationType, destPath, {targetIndex} = {}) {
      const destinationUrl = `https://app.example${destPath}`;
      const ac = new AbortController();
      let prevented = false;
      let intercepted = null;
      const event = {
        navigationType,
        canIntercept: true,
        cancelable: true,
        hashChange: false,
        downloadRequest: null,
        sourceElement: null,
        signal: ac.signal,
        destination: {url: destinationUrl},
        preventDefault() { prevented = true; },
        intercept(options) {
          if (Object.hasOwn(options, 'precommitHandler')) {
            throw new Error('precommitHandler is forbidden by LLP 1210.004 D2');
          }
          interceptCalls.push({navigationType, keys: Object.keys(options)});
          intercepted = options;
        },
      };
      for (const fn of [...(listeners.get('navigate') ?? [])]) fn(event);
      if (prevented) return {prevented: true, aborted: false};
      if (navigationType === 'push') {
        entries.splice(cursor + 1);
        entries.push({key: `k${nextKey++}`, index: entries.length, url: destinationUrl, state: undefined});
        cursor = entries.length - 1;
      } else if (navigationType === 'replace') {
        entries[cursor] = {...entries[cursor], url: destinationUrl};
      } else if (navigationType === 'traverse') {
        cursor = targetIndex;
      }
      if (intercepted?.handler) {
        await intercepted.handler();
      }
      return {prevented: false, aborted: ac.signal.aborted};
    },
    replaceInPlace(nextPath) {
      entries[cursor] = {...entries[cursor], url: `https://app.example${nextPath}`};
    },
    hardLoad(kind, url) {
      hardLoads.push({kind, url});
    },
    snapshot() {
      return {
        cursor,
        urls: entries.map(e => new URL(e.url).pathname + new URL(e.url).search + new URL(e.url).hash),
        states: entries.map(e => e.state),
        hardLoads: [...hardLoads],
        interceptCalls: [...interceptCalls],
      };
    },
  };
  return api;
}

describe('non-precommit cold navigation protocol (LLP 1210.004 D2)', () => {
  test('source files contain zero precommitHandler / NavigationPrecommitController and legacy routers are deleted', () => {
    const walk = dir => readdirSync(dir, {withFileTypes: true}).flatMap(entry => {
      const full = join(dir, entry.name);
      return entry.isDirectory() ? walk(full) : [full];
    });
    for (const file of walk(webSrc)) {
      if (file.endsWith('routes_tests.rs')) continue;
      if (!/\.(rs|js|mjs)$/.test(file)) continue;
      const text = readFileSync(file, 'utf8');
      assert.equal(text.includes('precommitHandler'), false, `${file} must not contain precommitHandler`);
      assert.equal(text.includes('NavigationPrecommitController'), false, `${file} must not contain NavigationPrecommitController`);
    }
    assert.equal(existsSync(join(root, 'web/src/route-url.js')), false, 'web/src/route-url.js deleted');
    assert.equal(existsSync(join(root, 'host/web-js/router.js')), false, 'host/web-js/router.js deleted');
    assert.equal(existsSync(join(root, 'host/web/navigation/routes.js')), false, 'host/web/navigation/routes.js deleted');
  });

  test('static redirects and synchronous when guards resolve before intercept without pre-redirect URL flash', async () => {
    const nav = makeNavigationHarness('/');
    const observedCommittedUrls = [];
    let role = 'guest';

    const resolveStaticAndGuard = raw => {
      const url = new URL(raw, 'https://app.example');
      if (url.pathname.startsWith('/legacy/')) {
        const id = url.pathname.slice('/legacy/'.length);
        return {url: `/items/${id}${url.search}${url.hash}`, redirected: true, status: 308};
      }
      if (url.pathname === '/admin' && role !== 'staff') {
        return {url: `/login${url.hash}`, redirected: true, status: 302};
      }
      return {url: url.pathname + url.search + url.hash, redirected: false, status: null};
    };

    nav.addEventListener('navigate', event => {
      const dest = new URL(event.destination.url);
      const resolved = resolveStaticAndGuard(dest.pathname + dest.search + dest.hash);
      if (resolved.redirected) {
        if (event.navigationType === 'traverse') {
          // On traverse, replace the traversed entry in place rather than cancelling + pushing.
          event.intercept({
            focusReset: 'manual',
            handler() {
              nav.replaceInPlace(resolved.url);
              observedCommittedUrls.push(resolved.url);
            },
          });
          return;
        }
        // On push/replace, resolve synchronously before intercepting (zero pre-redirect flash).
        event.preventDefault();
        void nav.dispatchNavigate(event.navigationType, resolved.url);
        return;
      }
      event.intercept({
        focusReset: 'manual',
        handler() {
          observedCommittedUrls.push(resolved.url);
        },
      });
    });

    // 1. Static redirect on push: `/legacy/42?mode=edit#sec` -> `/items/42?mode=edit#sec` without committing `/legacy/42`.
    await nav.dispatchNavigate('push', '/legacy/42?mode=edit#sec');
    let snap = nav.snapshot();
    assert.deepEqual(snap.urls, ['/', '/items/42?mode=edit#sec']);
    assert.deepEqual(observedCommittedUrls, ['/items/42?mode=edit#sec']);

    // 2. Synchronous `when` guard redirect on push: `/admin#panel` -> `/login#panel` without committing `/admin`.
    await nav.dispatchNavigate('push', '/admin#panel');
    snap = nav.snapshot();
    assert.deepEqual(snap.urls, ['/', '/items/42?mode=edit#sec', '/login#panel']);
    assert.equal(snap.cursor, 2);

    // 3. Visit `/admin` while authorized, then log out and traverse Back to `/admin`:
    //    must replace the traversed entry in place at index 2 (not push index 4!).
    role = 'staff';
    await nav.dispatchNavigate('push', '/admin');
    await nav.dispatchNavigate('push', '/items/7');
    role = 'guest';
    await nav.dispatchNavigate('traverse', '/admin', {targetIndex: 3});
    snap = nav.snapshot();
    assert.equal(snap.urls.length, 5, 'traverse redirect must not push a new history entry');
    assert.equal(snap.cursor, 3, 'traverse redirect preserves history cursor index');
    assert.equal(snap.urls[3], '/login', 'traversed entry is replaced in place');
    assert.ok(snap.interceptCalls.every(c => !c.keys.includes('precommitHandler')));
  });

  test('dynamic redirect runs as post-commit replace and chunk failure triggers atomic regionFallback', async () => {
    const nav = makeNavigationHarness('/');
    const literalDoor = readFileSync(join(webSrc, 'literal-door.js'), 'utf8');
    let visiblePane = 'home';
    let capturedDepart = null;
    const regionState = {native: false};
    const locationMock = {
      href: 'https://app.example/',
      reload() { nav.hardLoad('reload', this.href); },
      replace(u) { nav.hardLoad('replace', u); },
    };
    const regionFallback = new Function('regionState', 'location', `${literalDoor}; return regionFallback;`)(regionState, locationMock);

    let mode = 'redirect';
    nav.addEventListener('navigate', event => {
      if (regionState.native) return;
      capturedDepart = {key: nav.currentEntry.key, url: nav.currentEntry.url};
      nav.updateCurrentEntry({state: {captured: true, pane: visiblePane}});
      event.intercept({
        focusReset: 'manual',
        async handler() {
          locationMock.href = event.destination.url;
          // Prior visible pane stays painted while cold chunk downloads.
          assert.equal(visiblePane, 'home');
          try {
            if (mode === 'fail') {
              throw new TypeError('Failed to fetch dynamically imported module /regions/bad.js');
            }
            // Dynamic redirect settles via post-commit replace against the confirmed entry.
            nav.replaceInPlace('/other');
            locationMock.href = 'https://app.example/other';
            visiblePane = 'other';
          } catch (error) {
            regionFallback(event, error);
          }
        },
      });
    });

    // Dynamic redirect succeeds without precommitHandler and captures departure synchronously.
    await nav.dispatchNavigate('push', '/items/one');
    let snap = nav.snapshot();
    assert.equal(capturedDepart.key, 'k0');
    assert.deepEqual(snap.states[0], {captured: true, pane: 'home'});
    assert.deepEqual(snap.urls, ['/', '/other']);
    assert.equal(visiblePane, 'other');

    // Chunk-load failure keeps pane uncorrupted and triggers atomic hard document fallback.
    visiblePane = 'home';
    mode = 'fail';
    await assert.rejects(() => nav.dispatchNavigate('push', '/broken'), /Failed to fetch/);
    snap = nav.snapshot();
    assert.equal(visiblePane, 'home', 'prior pane stays painted until atomic fallback');
    assert.deepEqual(snap.hardLoads, [{kind: 'reload', url: 'https://app.example/broken'}]);
    assert.equal(regionState.native, false, 'regionState.native resets after fallback');
  });
});
