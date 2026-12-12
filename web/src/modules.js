// Session-scoped native-module host for `exact-static-web` (LLP 1241 D3, P9, P12).
// Supports both package modules (`implementation(ctx)`, `roster[tag].view`) and app-owned
// `modules/web/index.js` ABI-1 modules (`abi === 1`, `roster`, `create`, `setProps`, `destroy`, `later`).
// Loaded only by publications whose plan reaches a native package or app-owned native view; 0 B otherwise.
const NATIVE_EVENT_NAMES = ["press", "change", "hover", "focus", "blur", "key", "submit", "load", "message"];

export function modules(rows = {}, bound = {}, views = {}, events = {}, options = {}) {
  let mountRoot = null, destroyed = false, callQueue = Promise.resolve(), nonce = 0;
  const instances = new Map(), loading = new Map(), mountedViews = new Map();
  const configs = options.configs ?? {}, grants = options.grants ?? "";
  const onEvent = typeof options.onEvent === "function" ? options.onEvent : () => {};

  function defineTag(tag) {
    if (typeof customElements === "object" && typeof HTMLElement === "function" && tag.includes("-") && !customElements.get(tag)) {
      try { customElements.define(tag, class extends HTMLElement {}); } catch {}
    }
  }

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
      if (mod?.roster && typeof mod.roster === "object") {
        for (const tag of Object.keys(mod.roster)) defineTag(tag);
      }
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
  mounted.later = (request) => mounted.call("app", "later", [request]);

  function normalizeProps(props) {
    if (typeof props === "string") {
      try { return { json: props, obj: JSON.parse(props) }; }
      catch { return { json: "{}", obj: {} }; }
    }
    const obj = props && typeof props === "object" ? props : {};
    return { json: JSON.stringify(obj), obj };
  }

  mounted.mountView = async (node, tag, rawProps = {}, emitViewEvent = () => {}) => {
    const spec = views[tag];
    if (!spec) return null;
    const extension = Array.isArray(spec) ? spec[0] : spec.extension;
    const viewName = Array.isArray(spec) ? (spec[1] ?? tag) : (spec.view ?? tag);
    const { json: propsJson, obj: propsObj } = normalizeProps(rawProps);
    const existing = mountedViews.get(node);
    if (existing && existing.tag === tag) {
      existing.emit = emitViewEvent;
      if (existing.propsJson === propsJson) return existing.instance;
      existing.propsJson = propsJson;
      if (existing.ready) {
        try {
          if (existing.abi === 1) existing.mod.setProps(existing.instance, propsJson);
          else existing.instance.setProps?.(propsObj);
        } catch {}
      }
      return existing.instance;
    }
    if (existing) mounted.unmountView(node);
    const mine = ++nonce;
    const state = {
      tag,
      nonce: mine,
      propsJson,
      emit: emitViewEvent,
      ready: false,
      abi: 0,
      mod: null,
      instance: null,
      destroyed: false,
    };
    mountedViews.set(node, state);
    defineTag(tag);
    const entry = await ensure(extension);
    if (!entry || destroyed || state.destroyed || mountedViews.get(node) !== state) return null;
    const mod = entry.mod;
    const live = () => !destroyed && !state.destroyed && state.nonce === mine && mountedViews.get(node) === state && node.isConnected;
    const dispatchKind = (kind, payload) => {
      if (!live()) return;
      const name = typeof kind === "number" ? NATIVE_EVENT_NAMES[kind] : String(kind);
      if (!name) return;
      const value = payload === undefined ? null : payload;
      queueMicrotask(() => {
        if (!live()) return;
        state.emit(name, value);
      });
    };
    const isAbi1 = mod?.abi === 1 && typeof mod.create === "function" && typeof mod.setProps === "function" && typeof mod.destroy === "function";
    if (isAbi1) {
      if (mod.roster && !Object.hasOwn(mod.roster, tag) && !Object.hasOwn(mod.roster, viewName)) {
        mountedViews.delete(node);
        return null;
      }
      const handle = mod.create(tag, node, state.propsJson, dispatchKind, () => {});
      if (!live()) {
        try { mod.destroy(handle); } catch {}
        return null;
      }
      state.abi = 1;
      state.mod = mod;
      state.instance = handle;
      state.ready = true;
      return handle;
    }
    const ViewCtor = mod?.roster?.[viewName]?.view ?? mod?.roster?.[tag]?.view;
    if (typeof ViewCtor !== "function") {
      mountedViews.delete(node);
      return null;
    }
    const namedEvents = Object.fromEntries(NATIVE_EVENT_NAMES.map((n, i) => [n, (p) => dispatchKind(i, p)]));
    namedEvents.emit = (name, ...args) => {
      if (NATIVE_EVENT_NAMES.includes(name)) dispatchKind(name, args.length <= 1 ? args[0] : args);
      else dispatchKind(8, JSON.stringify({ "exact:event": String(name), args }));
    };
    const instance = new ViewCtor({
      implementation: entry.impl,
      element: node,
      props: normalizeProps(state.propsJson).obj,
      events: namedEvents,
    });
    if (!live()) {
      try { instance.destroy?.(); } catch {}
      return null;
    }
    state.mod = mod;
    state.instance = instance;
    state.ready = true;
    return instance;
  };

  mounted.unmountView = (node) => {
    const prev = mountedViews.get(node);
    if (prev) {
      prev.destroyed = true;
      prev.nonce = 0;
      mountedViews.delete(node);
      if (prev.ready) {
        try {
          if (prev.abi === 1) prev.mod.destroy(prev.instance);
          else prev.instance?.destroy?.();
        } catch {}
      }
    }
    if (node?.children) {
      for (const child of node.children) mounted.unmountView(child);
    }
  };
  mounted.destroy = () => {
    if (destroyed) return;
    destroyed = true;
    for (const node of [...mountedViews.keys()]) mounted.unmountView(node);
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
