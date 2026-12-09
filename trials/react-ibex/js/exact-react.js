// React 19-API-compatible hooks + keyed Fiber-style reconciler over Exact3's batched HostConfig seam.
// Runs directly inside ibex3 (LLP 1208) with zero DOM or Node dependencies.

export const Fragment = Symbol.for("exact.react.fragment");
const MEMO_TYPE = Symbol.for("exact.react.memo");
const PROVIDER_TYPE = Symbol.for("exact.react.provider");
const TEXT_HOST = "#text";

// ── Host mutation batcher (Exact3 HostConfig boundary) ────────────────────────
// Matches react-reconciler's mutation HostConfig: createInstance, appendChild,
// insertBefore, removeChild, commitUpdate, commitTextUpdate, resetAfterCommit.

const OP_CREATE = 0;
const OP_STYLE = 1;
const OP_PROPS = 2;
const OP_TEXT = 3;
const OP_APPEND = 4;
const OP_INSERT_BEFORE = 5;
const OP_REMOVE = 6;
const OP_SET_ROOT = 7;

let nextNodeId = 1;
const pendingOps = [];
let pendingOpCount = 0;
const hostNodes = new Map(); // nodeId -> HostNode { id, tag, parentId, handlers, disabled, style, props, text }

const metrics = {
  renders: 0,
  commits: 0,
  hostOps: 0,
  lastBatchOps: 0,
  skippedMemos: 0,
};

function flushHostOps() {
  if (pendingOpCount === 0) {
    metrics.lastBatchOps = 0;
    return false;
  }
  const count = pendingOpCount;
  pendingOpCount = 0;
  metrics.commits += 1;
  metrics.hostOps += count;
  metrics.lastBatchOps = count;
  try {
    if (typeof __exact_commit === "function") {
      __exact_commit(pendingOps);
    }
  } finally {
    pendingOps.length = 0;
  }
  return true;
}

function isPlainObject(v) {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

function shallowEqual(a, b) {
  if (Object.is(a, b)) return true;
  if (!isPlainObject(a) || !isPlainObject(b)) return false;
  const keysA = Object.keys(a);
  const keysB = Object.keys(b);
  if (keysA.length !== keysB.length) return false;
  for (let i = 0; i < keysA.length; i++) {
    const k = keysA[i];
    if (!Object.prototype.hasOwnProperty.call(b, k) || !Object.is(a[k], b[k])) {
      return false;
    }
  }
  return true;
}

function extractHostPayload(props) {
  const style = props && props.style ? props.style : null;
  const meta = {};
  let hasMeta = false;
  if (props) {
    if (props.testId !== undefined) { meta.testId = String(props.testId); hasMeta = true; }
    if (props.role !== undefined) { meta.role = String(props.role); hasMeta = true; }
    if (props.label !== undefined) { meta.label = String(props.label); hasMeta = true; }
    if (props.placeholder !== undefined) { meta.placeholder = String(props.placeholder); hasMeta = true; }
    if (props.value !== undefined) { meta.value = String(props.value); hasMeta = true; }
    if (props.level !== undefined) { meta.level = Number(props.level); hasMeta = true; }
    if (props.disabled !== undefined) { meta.disabled = Boolean(props.disabled); hasMeta = true; }
    if (typeof props.onPress === "function") { meta.pressable = true; hasMeta = true; }
    if (typeof props.onChange === "function") { meta.editable = true; hasMeta = true; }
  }
  return { style, meta: hasMeta ? meta : null };
}

function createHostInstance(tag, props, inlineText) {
  const id = nextNodeId++;
  const { style, meta } = extractHostPayload(props);
  const node = {
    id,
    tag,
    parentId: 0,
    style,
    meta,
    text: inlineText,
    disabled: Boolean(props && props.disabled),
    onPress: props && typeof props.onPress === "function" ? props.onPress : null,
    onChange: props && typeof props.onChange === "function" ? props.onChange : null,
    onSubmit: props && typeof props.onSubmit === "function" ? props.onSubmit : null,
  };
  hostNodes.set(id, node);
  pendingOps.push(OP_CREATE, id, tag, style, meta, inlineText);
  pendingOpCount += 1;
  return node;
}

function updateHostInstance(node, nextProps, nextText) {
  const { style, meta } = extractHostPayload(nextProps);
  node.disabled = Boolean(nextProps && nextProps.disabled);
  node.onPress = nextProps && typeof nextProps.onPress === "function" ? nextProps.onPress : null;
  node.onChange = nextProps && typeof nextProps.onChange === "function" ? nextProps.onChange : null;
  node.onSubmit = nextProps && typeof nextProps.onSubmit === "function" ? nextProps.onSubmit : null;

  if (!shallowEqual(node.style, style)) {
    node.style = style;
    pendingOps.push(OP_STYLE, node.id, style);
    pendingOpCount += 1;
  }
  if (!shallowEqual(node.meta, meta)) {
    node.meta = meta;
    pendingOps.push(OP_PROPS, node.id, meta);
    pendingOpCount += 1;
  }
  if (nextText !== node.text) {
    node.text = nextText;
    pendingOps.push(OP_TEXT, node.id, nextText ?? "");
    pendingOpCount += 1;
  }
}

function destroyHostInstance(id) {
  hostNodes.delete(id);
  pendingOps.push(OP_REMOVE, id);
  pendingOpCount += 1;
}

// ── Element factories ─────────────────────────────────────────────────────────

export function createElement(type, config, ...rest) {
  const props = {};
  let key = null;
  if (config != null) {
    for (const k in config) {
      if (k === "key") {
        key = config.key == null ? null : String(config.key);
      } else if (k !== "ref") {
        props[k] = config[k];
      }
    }
  }
  if (rest.length === 1) {
    props.children = rest[0];
  } else if (rest.length > 1) {
    props.children = rest;
  }
  return { $$typeof: "exact.element", type, key, props };
}

export function jsx(type, props, key) {
  return {
    $$typeof: "exact.element",
    type,
    key: key == null ? null : String(key),
    props: props || {},
  };
}

export const jsxs = jsx;

export function memo(Component, areEqual) {
  return {
    $$typeof: MEMO_TYPE,
    type: Component,
    compare: areEqual || shallowEqual,
  };
}

// ── Context ───────────────────────────────────────────────────────────────────

let nextContextId = 1;
const contextStacks = new Map();

export function createContext(defaultValue) {
  const id = nextContextId++;
  const ctx = {
    _id: id,
    _defaultValue: defaultValue,
    Provider: null,
  };
  ctx.Provider = { $$typeof: PROVIDER_TYPE, _context: ctx };
  return ctx;
}

export function useContext(ctx) {
  const stack = contextStacks.get(ctx._id);
  if (stack && stack.length > 0) {
    return stack[stack.length - 1];
  }
  return ctx._defaultValue;
}

// ── Route context (Exact3 P10 URL model) ──────────────────────────────────────

const RouteContext = createContext({ url: "/", navigate: () => {} });

export function useRoute() {
  return useContext(RouteContext);
}

// ── Hooks dispatcher ──────────────────────────────────────────────────────────

let currentFiber = null;
let hookIndex = 0;
let pendingEffects = [];
let isBatching = false;
let needsRender = false;
let mountedRoot = null;

function requireFiber(hookName) {
  if (!currentFiber) {
    throw new Error(`${hookName} must be called inside a component render`);
  }
  return currentFiber;
}

function depsChanged(prev, next) {
  if (prev === undefined || next === undefined) return true;
  if (prev.length !== next.length) return true;
  for (let i = 0; i < prev.length; i++) {
    if (!Object.is(prev[i], next[i])) return true;
  }
  return false;
}

function scheduleUpdate() {
  needsRender = true;
  if (!isBatching && mountedRoot) {
    flushWork();
  }
}

export function useState(initial) {
  const fiber = requireFiber("useState");
  const idx = hookIndex++;
  if (idx >= fiber.hooks.length) {
    const value = typeof initial === "function" ? initial() : initial;
    const hook = { kind: "state", value, set: null };
    hook.set = (action) => {
      const next = typeof action === "function" ? action(hook.value) : action;
      if (Object.is(next, hook.value)) {
        return;
      }
      hook.value = next;
      fiber.dirty = true;
      scheduleUpdate();
    };
    fiber.hooks.push(hook);
  }
  const hook = fiber.hooks[idx];
  return [hook.value, hook.set];
}

export function useReducer(reducer, initialArg, init) {
  const fiber = requireFiber("useReducer");
  const idx = hookIndex++;
  if (idx >= fiber.hooks.length) {
    const value = typeof init === "function" ? init(initialArg) : initialArg;
    const hook = { kind: "reducer", value, reducer, dispatch: null };
    hook.dispatch = (action) => {
      const next = hook.reducer(hook.value, action);
      if (Object.is(next, hook.value)) {
        return;
      }
      hook.value = next;
      fiber.dirty = true;
      scheduleUpdate();
    };
    fiber.hooks.push(hook);
  }
  const hook = fiber.hooks[idx];
  hook.reducer = reducer;
  return [hook.value, hook.dispatch];
}

export function useRef(initial) {
  const fiber = requireFiber("useRef");
  const idx = hookIndex++;
  if (idx >= fiber.hooks.length) {
    fiber.hooks.push({ kind: "ref", current: initial });
  }
  return fiber.hooks[idx];
}

export function useMemo(factory, deps) {
  const fiber = requireFiber("useMemo");
  const idx = hookIndex++;
  if (idx >= fiber.hooks.length) {
    const value = factory();
    fiber.hooks.push({ kind: "memo", value, deps });
    return value;
  }
  const hook = fiber.hooks[idx];
  if (depsChanged(hook.deps, deps)) {
    hook.value = factory();
    hook.deps = deps;
  }
  return hook.value;
}

export function useCallback(fn, deps) {
  return useMemo(() => fn, deps);
}

export function useEffect(create, deps) {
  const fiber = requireFiber("useEffect");
  const idx = hookIndex++;
  if (idx >= fiber.hooks.length) {
    const hook = { kind: "effect", create, deps, cleanup: null };
    fiber.hooks.push(hook);
    pendingEffects.push(hook);
    return;
  }
  const hook = fiber.hooks[idx];
  if (depsChanged(hook.deps, deps)) {
    hook.create = create;
    hook.deps = deps;
    pendingEffects.push(hook);
  }
}

// ── Child normalization ───────────────────────────────────────────────────────

function isTextLeafTag(tag) {
  return tag === "text" || tag === "heading";
}

function collectInlineText(children, out) {
  if (children == null || typeof children === "boolean") return true;
  if (typeof children === "string" || typeof children === "number") {
    out.push(String(children));
    return true;
  }
  if (Array.isArray(children)) {
    for (let i = 0; i < children.length; i++) {
      if (!collectInlineText(children[i], out)) return false;
    }
    return true;
  }
  return false;
}

function flattenChildren(input, out) {
  if (input == null || typeof input === "boolean") return;
  if (Array.isArray(input)) {
    for (let i = 0; i < input.length; i++) {
      flattenChildren(input[i], out);
    }
    return;
  }
  if (typeof input === "string" || typeof input === "number") {
    out.push({
      $$typeof: "exact.element",
      type: TEXT_HOST,
      key: null,
      props: { text: String(input) },
    });
    return;
  }
  if (typeof input === "object" && input.$$typeof === "exact.element") {
    if (input.type === Fragment) {
      flattenChildren(input.props ? input.props.children : null, out);
    } else {
      out.push(input);
    }
  }
}

// ── Reconciler ────────────────────────────────────────────────────────────────

function getHostIds(fiber, out) {
  if (!fiber) return;
  if (fiber.hostNode) {
    out.push(fiber.hostNode.id);
    return;
  }
  for (let i = 0; i < fiber.children.length; i++) {
    getHostIds(fiber.children[i], out);
  }
}

function unmountFiber(fiber) {
  if (!fiber) return;
  for (let i = 0; i < fiber.hooks.length; i++) {
    const h = fiber.hooks[i];
    if (h.kind === "effect" && typeof h.cleanup === "function") {
      try {
        h.cleanup();
      } finally {
        h.cleanup = null;
      }
    }
  }
  for (let i = 0; i < fiber.children.length; i++) {
    unmountFiber(fiber.children[i]);
  }
  if (fiber.hostNode) {
    destroyHostInstance(fiber.hostNode.id);
    fiber.hostNode = null;
  }
}

function syncHostChildren(parentHostId, prevHostIds, nextHostIds) {
  if (
    prevHostIds.length === nextHostIds.length &&
    prevHostIds.every((id, i) => id === nextHostIds[i])
  ) {
    return;
  }
  // Emit minimal placement ops from right to left so each insertBefore anchor is already placed.
  // First mark parent pointers.
  const prevIndex = new Map();
  for (let i = 0; i < prevHostIds.length; i++) {
    prevIndex.set(prevHostIds[i], i);
  }
  // Fast check: if all surviving children stayed in relative order, only place new/moved nodes.
  let lastMatchedPrev = -1;
  const stationary = new Set();
  for (let i = 0; i < nextHostIds.length; i++) {
    const id = nextHostIds[i];
    const p = prevIndex.get(id);
    if (p !== undefined && p > lastMatchedPrev) {
      stationary.add(id);
      lastMatchedPrev = p;
    }
  }
  for (let i = nextHostIds.length - 1; i >= 0; i--) {
    const id = nextHostIds[i];
    const node = hostNodes.get(id);
    const beforeId = i + 1 < nextHostIds.length ? nextHostIds[i + 1] : 0;
    const isNewParent = node && node.parentId !== parentHostId;
    if (isNewParent || !stationary.has(id)) {
      if (node) node.parentId = parentHostId;
      if (parentHostId === 0) {
        pendingOps.push(OP_SET_ROOT, id);
        pendingOpCount += 1;
      } else if (beforeId === 0) {
        pendingOps.push(OP_APPEND, parentHostId, id);
        pendingOpCount += 1;
      } else {
        pendingOps.push(OP_INSERT_BEFORE, parentHostId, id, beforeId);
        pendingOpCount += 1;
      }
    }
  }
}

function reconcileChildList(oldChildren, nextElements, parentHostId) {
  const keyedOld = new Map();
  const positionalOld = [];
  for (let i = 0; i < oldChildren.length; i++) {
    const c = oldChildren[i];
    if (c.key !== null) {
      keyedOld.set(c.key, c);
    } else {
      positionalOld.push(c);
    }
  }

  let posCursor = 0;
  const used = new Set();
  const nextChildren = [];

  for (let i = 0; i < nextElements.length; i++) {
    const el = nextElements[i];
    let matched = null;
    if (el.key !== null) {
      const cand = keyedOld.get(el.key);
      if (cand && cand.type === el.type && !used.has(cand)) {
        matched = cand;
        used.add(cand);
      }
    } else {
      while (posCursor < positionalOld.length && used.has(positionalOld[posCursor])) {
        posCursor++;
      }
      const cand = positionalOld[posCursor];
      if (cand && cand.type === el.type) {
        matched = cand;
        used.add(cand);
        posCursor++;
      } else if (cand) {
        posCursor++;
      }
    }
    const childFiber = reconcileElement(matched, el, parentHostId);
    if (childFiber) {
      nextChildren.push(childFiber);
    }
  }

  // Unmount unused old fibers
  for (let i = 0; i < oldChildren.length; i++) {
    if (!used.has(oldChildren[i])) {
      unmountFiber(oldChildren[i]);
    }
  }

  return nextChildren;
}

function reconcileElement(oldFiber, element, parentHostId) {
  if (!element) {
    if (oldFiber) unmountFiber(oldFiber);
    return null;
  }

  const type = element.type;
  const key = element.key;
  const props = element.props || {};

  // 1. Implicit text node (e.g. string inside <button> or <box>)
  if (type === TEXT_HOST) {
    const text = props.text || "";
    if (oldFiber && oldFiber.type === TEXT_HOST && oldFiber.hostNode) {
      updateHostInstance(oldFiber.hostNode, null, text);
      oldFiber.props = props;
      return oldFiber;
    }
    if (oldFiber) unmountFiber(oldFiber);
    const hostNode = createHostInstance("text", null, text);
    return {
      type: TEXT_HOST,
      key,
      props,
      hooks: [],
      dirty: false,
      hostNode,
      hostChildIds: [],
      children: [],
    };
  }

  // 2. Context Provider
  if (typeof type === "object" && type !== null && type.$$typeof === PROVIDER_TYPE) {
    const ctx = type._context;
    let stack = contextStacks.get(ctx._id);
    if (!stack) {
      stack = [];
      contextStacks.set(ctx._id, stack);
    }
    stack.push(props.value);
    const fiber = oldFiber && oldFiber.type === type
      ? oldFiber
      : { type, key, props, hooks: [], dirty: false, hostNode: null, hostChildIds: [], children: [] };
    fiber.props = props;
    const flat = [];
    flattenChildren(props.children, flat);
    try {
      fiber.children = reconcileChildList(fiber.children, flat, parentHostId);
    } finally {
      stack.pop();
    }
    return fiber;
  }

  // 3. Memo component
  if (typeof type === "object" && type !== null && type.$$typeof === MEMO_TYPE) {
    const inner = type.type;
    if (oldFiber && oldFiber.type === type && !oldFiber.dirty && type.compare(oldFiber.props, props)) {
      metrics.skippedMemos += 1;
      return oldFiber;
    }
    const fiber = oldFiber && oldFiber.type === type
      ? oldFiber
      : { type, key, props, hooks: [], dirty: false, hostNode: null, hostChildIds: [], children: [] };
    fiber.props = props;
    fiber.dirty = false;
    const prevFiber = currentFiber;
    const prevIdx = hookIndex;
    currentFiber = fiber;
    hookIndex = 0;
    let rendered;
    try {
      metrics.renders += 1;
      rendered = inner(props);
    } finally {
      currentFiber = prevFiber;
      hookIndex = prevIdx;
    }
    const flat = [];
    flattenChildren(rendered, flat);
    fiber.children = reconcileChildList(fiber.children, flat, parentHostId);
    return fiber;
  }

  // 4. Function component
  if (typeof type === "function") {
    const fiber = oldFiber && oldFiber.type === type
      ? oldFiber
      : { type, key, props, hooks: [], dirty: false, hostNode: null, hostChildIds: [], children: [] };
    fiber.props = props;
    fiber.dirty = false;
    const prevFiber = currentFiber;
    const prevIdx = hookIndex;
    currentFiber = fiber;
    hookIndex = 0;
    let rendered;
    try {
      metrics.renders += 1;
      rendered = type(props);
    } finally {
      currentFiber = prevFiber;
      hookIndex = prevIdx;
    }
    const flat = [];
    flattenChildren(rendered, flat);
    fiber.children = reconcileChildList(fiber.children, flat, parentHostId);
    return fiber;
  }

  // 5. Host intrinsic element ("box", "text", "heading", "button", "pressable", "field", "scroll")
  if (typeof type === "string") {
    let inlineText = null;
    const flat = [];
    if (isTextLeafTag(type)) {
      const parts = [];
      if (collectInlineText(props.children, parts)) {
        inlineText = parts.join("");
      } else {
        flattenChildren(props.children, flat);
      }
    } else {
      flattenChildren(props.children, flat);
    }

    let fiber;
    if (oldFiber && oldFiber.type === type && oldFiber.hostNode) {
      fiber = oldFiber;
      updateHostInstance(fiber.hostNode, props, inlineText);
      fiber.props = props;
    } else {
      if (oldFiber) unmountFiber(oldFiber);
      const hostNode = createHostInstance(type, props, inlineText);
      fiber = {
        type,
        key,
        props,
        hooks: [],
        dirty: false,
        hostNode,
        hostChildIds: [],
        children: [],
      };
    }

    const myId = fiber.hostNode.id;
    fiber.children = reconcileChildList(fiber.children, flat, myId);
    const nextHostIds = [];
    for (let i = 0; i < fiber.children.length; i++) {
      getHostIds(fiber.children[i], nextHostIds);
    }
    syncHostChildren(myId, fiber.hostChildIds, nextHostIds);
    fiber.hostChildIds = nextHostIds;
    return fiber;
  }

  throw new Error(`Unsupported React element type: ${String(type)}`);
}

function runEffects() {
  if (pendingEffects.length === 0) return;
  const batch = pendingEffects;
  pendingEffects = [];
  for (let i = 0; i < batch.length; i++) {
    const hook = batch[i];
    if (typeof hook.cleanup === "function") {
      hook.cleanup();
      hook.cleanup = null;
    }
    const cleanup = hook.create();
    if (typeof cleanup === "function") {
      hook.cleanup = cleanup;
    }
  }
}

function flushWork() {
  if (!mountedRoot) return false;
  let committedAny = false;
  let passes = 0;
  while (needsRender && passes < 32) {
    passes += 1;
    needsRender = false;
    const prevRootIds = mountedRoot.rootHostIds;
    const rootElement = createElement(
      RouteContext.Provider,
      { value: { url: mountedRoot.url, navigate: navigateTo } },
      createElement(mountedRoot.App, null)
    );
    mountedRoot.fiber = reconcileElement(mountedRoot.fiber, rootElement, 0);
    const nextRootIds = [];
    getHostIds(mountedRoot.fiber, nextRootIds);
    syncHostChildren(0, prevRootIds, nextRootIds);
    mountedRoot.rootHostIds = nextRootIds;
    if (flushHostOps()) {
      committedAny = true;
    }
    // Effects may trigger follow-up setState (batched into the next pass).
    isBatching = true;
    try {
      runEffects();
    } finally {
      isBatching = false;
    }
  }
  return committedAny;
}

// ── Public Exact3 Bridge Entrypoints ──────────────────────────────────────────

export function navigateTo(url) {
  if (!mountedRoot) return;
  const next = String(url || "/");
  if (mountedRoot.url === next) return;
  mountedRoot.url = next;
  needsRender = true;
  if (!isBatching) {
    flushWork();
  }
}

export function createExactRoot(App) {
  return {
    mount(url) {
      mountedRoot = {
        App,
        url: String(url || "/"),
        fiber: null,
        rootHostIds: [],
      };
      needsRender = true;
      return flushWork();
    },
    navigate(url) {
      if (!mountedRoot) return false;
      const next = String(url || "/");
      if (mountedRoot.url === next) return false;
      mountedRoot.url = next;
      needsRender = true;
      return flushWork();
    },
    dispatch(nodeId, eventKind, payload) {
      let cur = hostNodes.get(nodeId);
      if (!cur) return false;
      isBatching = true;
      let handled = false;
      try {
        if (eventKind === "press") {
          while (cur) {
            if (cur.disabled) break;
            if (cur.onPress) {
              cur.onPress({ target: nodeId, currentTarget: cur.id });
              handled = true;
              break;
            }
            cur = cur.parentId ? hostNodes.get(cur.parentId) : null;
          }
        } else if (eventKind === "text") {
          if (!cur.disabled && cur.onChange) {
            cur.onChange(String(payload ?? ""));
            handled = true;
          }
        } else if (eventKind === "submit") {
          if (!cur.disabled && cur.onSubmit) {
            cur.onSubmit();
            handled = true;
          }
        }
      } finally {
        isBatching = false;
      }
      const committed = needsRender ? flushWork() : false;
      return handled || committed;
    },
    getMetrics() {
      return {
        renders: metrics.renders,
        commits: metrics.commits,
        hostOps: metrics.hostOps,
        lastBatchOps: metrics.lastBatchOps,
        skippedMemos: metrics.skippedMemos,
        mountedNodes: hostNodes.size,
      };
    },
  };
}
