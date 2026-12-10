// Web Contract UI <-> exact3 World Bridge (LLP 1183.011, LLP 1225.003, LLP 1241 D2).
// Connects `exact-static-web` (`canvas surface=world()`, `exactSurface("world")`,
// `postMessage(cmd, "world")`) directly to `game/web/embed.mjs` (`mount`) with
// pass-through single-source Rust `hud_json` and per-mount lifecycle tokens.

export const MAX_PENDING_POSTS = 64;

/** Extracts the single-source Rust Contract HUD JSON string from an
 *  `embed.mjs` publication record (`{ hud_json: "..." }`), raw JSON string,
 *  or pre-projected flat object without duplicating simulation projection. */
export function extractHudJson(record) {
  if (typeof record === 'string') return record;
  if (!record || typeof record !== 'object') return null;
  if (typeof record.hud_json === 'string') return record.hud_json;
  if (typeof record.coins === 'number') return JSON.stringify(record);
  return null;
}

/** Attaches a `game/web/embed.mjs` world mount function to the static web
 *  runtime's `exact.gpu` + `exact.surfaceRecord` boundary with isolated per-mount
 *  tokens, queues, and close-once lifecycle guarantees (LLP 1225.003 D3). */
export function attachWorldBridge({
  mount,
  name = 'world',
  exact = (globalThis.exact ??= {}),
  options = {},
  extract = extractHudJson,
} = {}) {
  if (typeof mount !== 'function') {
    throw new TypeError('attachWorldBridge requires a mount(canvas, options) function');
  }

  let nextToken = 0;
  let active = null;
  let hasMountedOnce = false;
  let readyPromise = Promise.resolve(false);
  // Boot-time posts received before the first mount attaches; never reused across mounts.
  const preMountQueue = [];

  const closeHandleOnce = (state) => {
    if (!state || state.handleClosed || !state.handle) return;
    state.handleClosed = true;
    state.handle.close?.();
  };

  const closeState = (state) => {
    if (!state || state.closed) return;
    state.closed = true;
    state.ready = false;
    state.queue.length = 0;
    closeHandleOnce(state);
  };

  const flushPosts = (state) => {
    if (!state || state.closed || !state.ready || active !== state || !state.handle) return;
    while (state.queue.length > 0) {
      if (state.closed || !state.ready || active !== state) return;
      const next = state.queue[0];
      let accepted = false;
      try {
        accepted = state.handle.post(next) !== false;
      } catch (err) {
        if (!state.closed && active === state) options.onError?.(err);
        return;
      }
      if (!accepted) return; // keep next at the front; never drop on refusal
      state.queue.shift();
    }
  };

  const enqueuePost = (text) => {
    if (active && !active.closed) {
      if (active.ready && active.handle && active.queue.length === 0) {
        let accepted = false;
        try {
          accepted = active.handle.post(text) !== false;
        } catch (err) {
          if (!active.closed) options.onError?.(err);
          return false;
        }
        if (accepted) return true;
        if (active.queue.length < MAX_PENDING_POSTS) active.queue.push(text);
        return false;
      }
      if (active.queue.length < MAX_PENDING_POSTS) active.queue.push(text);
      if (active.ready) flushPosts(active);
      return true;
    }
    if (!hasMountedOnce && preMountQueue.length < MAX_PENDING_POSTS) {
      preMountQueue.push(text);
      return true;
    }
    return false;
  };

  const mountSurface = (id, surfaceName, _values) => {
    if (surfaceName !== name) return;
    if (active && active.id === id && !active.closed) return;
    if (active) {
      const prior = active;
      active = null;
      closeState(prior);
      exact.surfaceRecord?.(name, null);
    }

    const token = ++nextToken;
    const queue = !hasMountedOnce ? preMountQueue.splice(0, MAX_PENDING_POSTS) : [];
    hasMountedOnce = true;

    const state = {
      token,
      id,
      handle: null,
      ready: false,
      closed: false,
      handleClosed: false,
      queue,
    };
    active = state;

    const isLive = () => !state.closed && active === state && active.token === token;
    const canvas =
      options.canvas ??
      exact.views?.get(id) ??
      globalThis.document?.querySelector?.(`canvas[data-exact-world="${name}"]`) ??
      globalThis.document?.querySelector?.('[data-testid="world-canvas"] canvas') ??
      globalThis.document?.querySelector?.('[data-testid="world-canvas"]') ??
      null;

    const handle = mount(canvas, {
      ...options,
      onRecord(record, seq) {
        if (!isLive()) return;
        const json = extract(record);
        if (typeof json === 'string') {
          exact.surfaceRecord?.(name, json);
        }
        options.onRecord?.(record, seq);
      },
      onError(err) {
        if (!isLive()) return;
        options.onError?.(err);
      },
      onRefused(reason) {
        if (!isLive()) return;
        options.onRefused?.(reason);
      },
    });
    state.handle = handle;

    if (!isLive()) {
      closeHandleOnce(state);
      readyPromise = Promise.resolve(false);
      return;
    }

    const thisReady = Promise.resolve(handle?.ready).then(
      (ok) => {
        if (!isLive()) {
          closeHandleOnce(state);
          return false;
        }
        if (ok) {
          state.ready = true;
          flushPosts(state);
          return true;
        }
        return false;
      },
      (err) => {
        if (!isLive()) {
          closeHandleOnce(state);
          return false;
        }
        options.onError?.(err);
        return false;
      },
    );
    readyPromise = thisReady;
  };

  const destroySurface = (id) => {
    if (!active || active.id !== id) return;
    const old = active;
    active = null;
    closeState(old);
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

  // Drain any pending surfaces or posts queued before the bridge attached.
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
      return active?.handle ?? null;
    },
    get token() {
      return active?.token ?? 0;
    },
    get pendingCount() {
      return active ? active.queue.length : preMountQueue.length;
    },
    get ready() {
      return readyPromise;
    },
    flush() {
      if (active) flushPosts(active);
    },
    close() {
      if (active) {
        const old = active;
        active = null;
        closeState(old);
        exact.surfaceRecord?.(name, null);
      } else {
        preMountQueue.length = 0;
      }
    },
  };
}
