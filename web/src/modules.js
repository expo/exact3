// Session-scoped native-module host for `exact-static-web` (LLP 1241 D3, P9, P12).
// Loaded only by publications whose plan reaches a native package; 0 B otherwise.
export function modules(rows = {}, bound = {}, views = {}, events = {}, options = {}) {
  let mountRoot = null, destroyed = false, callQueue = Promise.resolve();
  const instances = new Map(), loading = new Map(), mountedViews = new Map();
  const configs = options.configs ?? {}, grants = options.grants ?? "";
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
        const list = Array.isArray(args) ? args : args === undefined ? [] : [args];
        onEvent(key, list);
        if (typeof events[key] === "function") events[key](...list);
      },
    };
  }

  async function ensure(extension) {
    if (destroyed) return null;
    if (instances.has(extension)) return instances.get(extension);
    if (loading.has(extension)) return loading.get(extension);
    const loader = bound[extension];
    if (typeof loader !== "function") throw new Error(`module-unimplemented: ${extension} has no web implementation`);
    const pending = (async () => {
      let mod;
      for (let attempt = 0; attempt < 3; attempt++) {
        try { mod = await loader(); break; }
        catch (err) {
          if (destroyed || attempt === 2) throw err;
          await new Promise((r) => setTimeout(r, 10 * (attempt + 1)));
        }
      }
      if (destroyed) return null;
      const impl = typeof mod?.implementation === "function" ? mod.implementation(contextFor(extension)) : mod;
      const entry = { mod, impl };
      instances.set(extension, entry);
      return entry;
    })();
    loading.set(extension, pending);
    try { return await pending; } finally { loading.delete(extension); }
  }

  function prime() {
    for (const extension of Object.keys(bound)) {
      if (!instances.has(extension) && !loading.has(extension)) void ensure(extension).catch(() => {});
    }
  }
  function mounted(root) { mountRoot = root ?? null; prime(); }
  mounted.call = (extension, op, args = []) => {
    const run = callQueue.then(async () => {
      const entry = await ensure(extension);
      if (!entry || destroyed) throw new Error("module-destroyed");
      const fn = entry.impl?.[op];
      if (typeof fn !== "function") throw new Error(`module-operation-missing: ${extension}.${op}`);
      return args.length <= 1 ? fn(args[0]) : fn(...args);
    });
    callQueue = run.catch(() => {});
    return run;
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
    if (prev && prev.tag === tag) { prev.instance.setProps?.(props); return prev.instance; }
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
    for (const { instance } of mountedViews.values()) { try { instance.destroy?.(); } catch {} }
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
