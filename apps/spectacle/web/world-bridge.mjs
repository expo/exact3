// Web Contract UI <-> exact3 World Bridge for Exact3 Spectacle (LLP 1208).
// Connects `host/web-js` (`canvas surface=world()`, `exactSurface("world")`,
// `postMessage(cmd, "world")`) directly to `exact-game-spectacle` WASM host.

const MAX_PENDING_POSTS = 64;

const DEFAULT_HUD = {
  scene: 0,
  title: 'Lantern Dusk Valley',
  hint: 'Tap to launch lantern · Drag to orbit',
  note: '',
  hudHidden: false,
  timeLabel: 'Dusk',
  giOn: true,
  raysOn: true,
  seaState: 1,
  seaLabel: 'Swell',
  intact: true,
  detonations: 0,
  gusting: false,
  jellies: 3,
};

export function formatHudRecord(raw) {
  if (!raw || typeof raw !== 'object') return { ...DEFAULT_HUD };
  if (typeof raw.hud_json === 'string') {
    try {
      const parsed = JSON.parse(raw.hud_json);
      if (parsed && typeof parsed === 'object') {
        return { ...DEFAULT_HUD, ...parsed };
      }
    } catch {
      // Fall through to object merge
    }
  }
  if (typeof raw.scene === 'number' && typeof raw.title === 'string') {
    return { ...DEFAULT_HUD, ...raw };
  }
  return { ...DEFAULT_HUD, ...raw };
}

export function attachWorldBridge({
  mount,
  name = 'world',
  exact = (globalThis.exact ??= {}),
  options = {},
  format = formatHudRecord,
} = {}) {
  if (typeof mount !== 'function') {
    throw new TypeError('attachWorldBridge requires a mount(canvas, options) function');
  }

  let mountedId = null;
  let ownedCanvas = null;
  let handle = null;
  let ready = false;
  let readyPromise = Promise.resolve();
  const queuedPosts = [];

  const flushPosts = () => {
    if (!handle || !ready) return;
    while (queuedPosts.length > 0) {
      handle.post(queuedPosts.shift());
    }
  };

  const enqueuePost = (text) => {
    if (handle && ready) {
      handle.post(text);
      return;
    }
    if (queuedPosts.length < MAX_PENDING_POSTS) {
      queuedPosts.push(text);
    }
  };

  // Prevent focused HUD buttons from hijacking Space / Enter scene controls.
  if (typeof globalThis.document === 'object') {
    globalThis.document.addEventListener(
      'click',
      (ev) => {
        const target = ev.target;
        if (target && typeof target.closest === 'function' && target.closest('button')) {
          globalThis.setTimeout(() => {
            if (globalThis.document.activeElement?.tagName === 'BUTTON') {
              globalThis.document.activeElement.blur();
            }
          }, 0);
        }
      },
      { capture: true },
    );
  }

  const resolveCanvas = (hostEl) => {
    if (!hostEl) return null;
    if (typeof hostEl.transferControlToOffscreen === 'function') {
      return hostEl;
    }
    const existing = hostEl.querySelector?.(':scope > canvas[data-exact-world-canvas]');
    if (existing && typeof existing.transferControlToOffscreen === 'function') {
      return existing;
    }
    const doc = hostEl.ownerDocument ?? globalThis.document;
    if (!doc?.createElement) return hostEl;
    const c = doc.createElement('canvas');
    c.setAttribute('data-exact-world-canvas', name);
    c.style.position = 'absolute';
    c.style.inset = '0';
    c.style.width = '100%';
    c.style.height = '100%';
    c.style.display = 'block';
    c.style.touchAction = 'none';
    hostEl.insertBefore(c, hostEl.firstChild);
    ownedCanvas = c;
    return c;
  };

  const mountSurface = (id, surfaceName, _values) => {
    if (surfaceName !== name) return;
    if (mountedId === id && handle) return;
    if (handle) {
      handle.close();
      handle = null;
      ready = false;
    }
    if (ownedCanvas) {
      ownedCanvas.remove();
      ownedCanvas = null;
    }
    mountedId = id;
    const hostEl =
      options.canvas ??
      exact.views?.get(id) ??
      globalThis.document?.querySelector?.('[data-testid="world-canvas"]') ??
      null;
    const canvas = resolveCanvas(hostEl);

    // Emit default HUD immediately so controls render before first GPU frame.
    exact.surfaceRecord?.(name, JSON.stringify(DEFAULT_HUD));

    if (typeof globalThis.navigator === 'object' && !globalThis.navigator.gpu) {
      exact.surfaceRecord?.(
        name,
        JSON.stringify({
          ...DEFAULT_HUD,
          note: 'WebGPU required — open in Chrome, Edge, or Safari with WebGPU enabled',
        }),
      );
      return;
    }

    handle = mount(canvas, {
      ...options,
      onRecord(record, seq) {
        const projected = format(record);
        exact.surfaceRecord?.(name, JSON.stringify(projected));
        options.onRecord?.(record, seq);
      },
      onError(err) {
        const msg = err?.message ? String(err.message) : String(err);
        exact.surfaceRecord?.(
          name,
          JSON.stringify({ ...DEFAULT_HUD, note: msg.slice(0, 110) }),
        );
        options.onError?.(err);
      },
      onRefused(reason) {
        options.onRefused?.(reason);
      },
    });

    readyPromise = Promise.resolve(handle.ready).then((ok) => {
      if (ok && mountedId === id) {
        ready = true;
        flushPosts();
      }
      return ok;
    });
  };

  const destroySurface = (id) => {
    if (mountedId !== id) return;
    mountedId = null;
    ready = false;
    queuedPosts.length = 0;
    const old = handle;
    handle = null;
    old?.close();
    if (ownedCanvas) {
      ownedCanvas.remove();
      ownedCanvas = null;
    }
    exact.surfaceRecord?.(name, null);
  };

  exact.gpu = {
    surface: mountSurface,
    post(surfaceName, text, _at) {
      if (surfaceName !== name) return;
      enqueuePost(text);
    },
    destroy: destroySurface,
    settled: () => readyPromise.then(() => []),
  };

  if (Array.isArray(exact.pendingPosts)) {
    const rest = [];
    for (const item of exact.pendingPosts) {
      if (item.name === name) enqueuePost(item.text);
      else rest.push(item);
    }
    exact.pendingPosts = rest;
  }
  if (Array.isArray(exact.pendingSurfaces)) {
    for (const item of exact.pendingSurfaces) {
      if (item.name === name) mountSurface(item.id, item.name, item.values);
    }
  }

  return {
    get handle() {
      return handle;
    },
    get ready() {
      return readyPromise;
    },
    close() {
      if (mountedId != null) destroySurface(mountedId);
    },
  };
}
