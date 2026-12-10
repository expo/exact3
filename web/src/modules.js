// Session-scoped native-module host for `exact-static-web` (LLP 1241 D3, P9, P12).
// Loaded only by publications whose plan reaches a native package; 0 B otherwise.

/**
 * Create a session-scoped native-module host bound to one mount root (`mountRoot`).
 * Each extension loader in `bound` resolves to a module exporting `implementation(context)`
 * (and optional `roster` for custom views such as `<WebView>`).
 *
 * Returns a `mounted(root)` binder called when the app mounts into `root`, exposing
 * `call`, `command`, `mountView`, `unmountView`, `destroy`, and `loaded` on the returned function.
 */
export function modules(rows = {}, bound = {}, views = {}, events = {}, options = {}) {
  let mountRoot = null;
  let destroyed = false;
  const instances = new Map();
  const loading = new Map();
  const mountedViews = new Map();
  const configs = options.configs ?? {};
  const grants = options.grants ?? "";
  const onEvent = typeof options.onEvent === "function" ? options.onEvent : () => {};

  function contextFor(extension) {
    return {
      config: configs[extension] ?? {},
      grants,
      foreground: () => typeof document !== "object" || document.visibilityState !== "hidden",
      now: () => (typeof performance === "object" && typeof performance.now === "function" ? performance.now() : Date.now()),
      nowMs: () => Date.now(),
      get root() { return mountRoot; },
      emit: (name, args) => {
        if (destroyed) return;
        const key = `${extension}.${name}`;
        onEvent(key, Array.isArray(args) ? args : args === undefined ? [] : [args]);
        const handler = events[key];
        if (typeof handler === "function") handler(...(Array.isArray(args) ? args : args === undefined ? [] : [args]));
      },
    };
  }

  async function ensure(extension) {
    if (destroyed) return null;
    if (instances.has(extension)) return instances.get(extension);
    if (loading.has(extension)) return loading.get(extension);
    const loader = bound[extension];
    if (typeof loader !== "function") {
      throw new Error(`module-unimplemented: ${extension} has no web implementation`);
    }
    const pending = Promise.resolve(loader()).then((mod) => {
      if (destroyed) return null;
      const impl = typeof mod?.implementation === "function" ? mod.implementation(contextFor(extension)) : mod;
      const entry = { mod, impl };
      instances.set(extension, entry);
      return entry;
    });
    loading.set(extension, pending);
    try {
      return await pending;
    } finally {
      loading.delete(extension);
    }
  }

  function prime() {
    for (const extension of Object.keys(bound)) {
      if (!instances.has(extension) && !loading.has(extension)) {
        void ensure(extension).catch(() => {});
      }
    }
  }

  function mounted(root) {
    mountRoot = root ?? null;
    prime();
  }

  mounted.call = async (extension, op, args = []) => {
    const entry = await ensure(extension);
    if (!entry || destroyed) throw new Error("module-destroyed");
    const fn = entry.impl?.[op];
    if (typeof fn !== "function") {
      throw new Error(`module-operation-missing: ${extension}.${op}`);
    }
    return args.length <= 1 ? fn(args[0]) : fn(...args);
  };

  mounted.command = (extension, op, args = []) => {
    void mounted.call(extension, op, args).catch((error) => {
      if (typeof options.onError === "function") options.onError(error);
    });
  };

  mounted.mountView = async (node, tag, props = {}, emitViewEvent = () => {}) => {
    const spec = views[tag];
    if (!spec) return null;
    const extension = Array.isArray(spec) ? spec[0] : spec.extension;
    const viewName = Array.isArray(spec) ? (spec[1] ?? tag) : (spec.view ?? tag);
    const entry = await ensure(extension);
    if (!entry || destroyed) return null;
    const ViewCtor = entry.mod?.roster?.[viewName]?.view ?? entry.mod?.roster?.[tag]?.view;
    if (typeof ViewCtor !== "function") return null;
    const prev = mountedViews.get(node);
    if (prev && prev.tag === tag) {
      prev.instance.setProps?.(props);
      return prev.instance;
    }
    if (prev) prev.instance.destroy?.();
    const instance = new ViewCtor({
      implementation: entry.impl,
      element: node,
      props,
      events: { emit: (name, value) => emitViewEvent(name, value) },
    });
    mountedViews.set(node, { tag, instance });
    return instance;
  };

  mounted.unmountView = (node) => {
    const prev = mountedViews.get(node);
    if (!prev) return;
    mountedViews.delete(node);
    prev.instance.destroy?.();
  };

  mounted.destroy = () => {
    if (destroyed) return;
    destroyed = true;
    for (const { instance } of mountedViews.values()) {
      try { instance.destroy?.(); } catch {}
    }
    mountedViews.clear();
    for (const { impl } of instances.values()) {
      try { impl?.destroy?.(); } catch {}
      try { impl?.dispose?.(); } catch {}
    }
    instances.clear();
    loading.clear();
    mountRoot = null;
  };

  mounted.rows = rows;
  mounted.views = views;
  mounted.ready = () => Promise.all([...loading.values()]);

  return mounted;
}
