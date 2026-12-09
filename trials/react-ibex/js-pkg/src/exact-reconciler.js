// Real upstream React 19 + react-reconciler (0.31.0) renderer in Mutation Mode
// (`supportsMutation: true`) targeting Exact3's batched `__exact_commit` host seam.

import {
  __exactHasPendingTimers,
  __exactInvokeCallback,
  __exactTick,
} from "./polyfill.js";
import React, { createContext, useContext } from "react";
import Reconciler from "react-reconciler";
import {
  ConcurrentRoot,
  DefaultEventPriority,
  DiscreteEventPriority,
} from "react-reconciler/constants";

// ── Exact3 Direct Zero-JSON Mutation Batcher ──────────────────────────────────
// Flat reused JS array `[opCode, ...args]` read straight out of ibex3's heap
// by Rust `CommitDecoder` (zero JSON.stringify, zero per-op wrapper objects!).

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
const hostNodes = new Map(); // id -> HostInstance

const metrics = {
  renders: 0,
  commits: 0,
  hostOps: 0,
  lastBatchOps: 0,
  skippedMemos: 0,
};

export function recordComponentRender() {
  metrics.renders += 1;
}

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

function inlineTextFor(type, props) {
  if (!isTextLeafTag(type)) return null;
  const parts = [];
  if (collectInlineText(props ? props.children : null, parts)) {
    return parts.join("");
  }
  return null;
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
    if (props.imageUri !== undefined) { meta.imageUri = String(props.imageUri); hasMeta = true; }
    if (props.resizeMode !== undefined) { meta.resizeMode = String(props.resizeMode); hasMeta = true; }
    if (props.tintColor !== undefined) { meta.tintColor = String(props.tintColor); hasMeta = true; }
    if (props.isModal !== undefined) { meta.isModal = Boolean(props.isModal); hasMeta = true; }
    if (props.isSwitch !== undefined) { meta.isSwitch = Boolean(props.isSwitch); hasMeta = true; }
    if (props.switchOn !== undefined) { meta.switchOn = Boolean(props.switchOn); hasMeta = true; }
    if (props.trackColorOn !== undefined) { meta.trackColorOn = String(props.trackColorOn); hasMeta = true; }
    if (props.trackColorOff !== undefined) { meta.trackColorOff = String(props.trackColorOff); hasMeta = true; }
    if (props.thumbColor !== undefined) { meta.thumbColor = String(props.thumbColor); hasMeta = true; }
    if (props.isSpinner !== undefined) { meta.isSpinner = Boolean(props.isSpinner); hasMeta = true; }
    if (props.spinnerColor !== undefined) { meta.spinnerColor = String(props.spinnerColor); hasMeta = true; }
    if (props.isHorizontal !== undefined) { meta.isHorizontal = Boolean(props.isHorizontal); hasMeta = true; }
    if (props.numberOfLines !== undefined) { meta.numberOfLines = Number(props.numberOfLines); hasMeta = true; }
    if (typeof props.onLayout === "function") { meta.hasOnLayout = true; hasMeta = true; }
    if (typeof props.onPress === "function") { meta.pressable = true; hasMeta = true; }
    if (typeof props.onChange === "function") { meta.editable = true; hasMeta = true; }
  }
  return { style, meta: hasMeta ? meta : null };
}

function syncHandlers(node, props) {
  node.disabled = Boolean(props && props.disabled);
  node.onPress = props && typeof props.onPress === "function" ? props.onPress : null;
  node.onChange = props && typeof props.onChange === "function" ? props.onChange : null;
  node.onSubmit = props && typeof props.onSubmit === "function" ? props.onSubmit : null;
  node.onLayout = props && typeof props.onLayout === "function" ? props.onLayout : null;
}

function removeSubtree(instance) {
  if (!instance) return;
  for (let i = 0; i < instance.children.length; i++) {
    removeSubtree(instance.children[i]);
  }
  instance.children = [];
  instance.parentId = 0;
  if (hostNodes.has(instance.id)) {
    hostNodes.delete(instance.id);
    pendingOps.push(OP_REMOVE, instance.id);
    pendingOpCount += 1;
  }
}

function detachChild(parent, child) {
  const idx = parent.children.indexOf(child);
  if (idx !== -1) {
    parent.children.splice(idx, 1);
  }
}

// ── React Reconciler Mutation Mode HostConfig (react-reconciler@0.31.0) ──────

let currentUpdatePriority = DefaultEventPriority;

const hostConfig = {
  // Mode flags: Mutation Mode enabled!
  supportsMutation: true,
  supportsPersistence: false,
  supportsHydration: false,
  supportsMicrotasks: true,
  supportsResources: false,
  supportsSingletons: false,
  supportsTestSelectors: false,
  isPrimaryRenderer: true,
  warnsIfNotActing: false,

  noTimeout: -1,
  scheduleTimeout: globalThis.setTimeout,
  cancelTimeout: globalThis.clearTimeout,
  scheduleMicrotask: globalThis.queueMicrotask,

  // Host context (stateless for Exact3 scene primitives)
  getRootHostContext() {
    return null;
  },
  getChildHostContext(parentContext) {
    return parentContext;
  },

  // Instance creation
  shouldSetTextContent(type, props) {
    return inlineTextFor(type, props) !== null;
  },

  createInstance(type, props) {
    const id = nextNodeId++;
    const { style, meta } = extractHostPayload(props);
    const text = inlineTextFor(type, props);
    const instance = {
      id,
      tag: type,
      parentId: 0,
      children: [],
      style,
      meta,
      text,
      disabled: false,
      onPress: null,
      onChange: null,
      onSubmit: null,
    };
    syncHandlers(instance, props);
    hostNodes.set(id, instance);
    pendingOps.push(OP_CREATE, id, type, style, meta, text);
    pendingOpCount += 1;
    return instance;
  },

  createTextInstance(text) {
    const id = nextNodeId++;
    const instance = {
      id,
      tag: "text",
      parentId: 0,
      children: [],
      style: null,
      meta: null,
      text: String(text),
      disabled: false,
      onPress: null,
      onChange: null,
      onSubmit: null,
    };
    hostNodes.set(id, instance);
    pendingOps.push(OP_CREATE, id, "text", null, null, instance.text);
    pendingOpCount += 1;
    return instance;
  },

  appendInitialChild(parentInstance, child) {
    child.parentId = parentInstance.id;
    parentInstance.children.push(child);
    pendingOps.push(OP_APPEND, parentInstance.id, child.id);
    pendingOpCount += 1;
  },

  finalizeInitialChildren() {
    return false;
  },

  // Commit phase lifecycle
  prepareForCommit() {
    return null;
  },

  resetAfterCommit() {
    // Flush the entire Mutation Mode batch across the single __exact_commit boundary!
    flushHostOps();
  },

  preparePortalMount() {},
  getPublicInstance(instance) {
    return instance;
  },

  // Mutation Mode tree operations
  appendChild(parentInstance, child) {
    detachChild(parentInstance, child);
    child.parentId = parentInstance.id;
    parentInstance.children.push(child);
    pendingOps.push(OP_APPEND, parentInstance.id, child.id);
    pendingOpCount += 1;
  },

  appendChildToContainer(container, child) {
    detachChild(container, child);
    child.parentId = 0;
    container.children.push(child);
    pendingOps.push(OP_SET_ROOT, child.id);
    pendingOpCount += 1;
  },

  insertBefore(parentInstance, child, beforeChild) {
    detachChild(parentInstance, child);
    child.parentId = parentInstance.id;
    const idx = parentInstance.children.indexOf(beforeChild);
    if (idx === -1) {
      parentInstance.children.push(child);
      pendingOps.push(OP_APPEND, parentInstance.id, child.id);
      pendingOpCount += 1;
    } else {
      parentInstance.children.splice(idx, 0, child);
      pendingOps.push(OP_INSERT_BEFORE, parentInstance.id, child.id, beforeChild.id);
      pendingOpCount += 1;
    }
  },

  insertInContainerBefore(container, child, beforeChild) {
    detachChild(container, child);
    child.parentId = 0;
    const idx = container.children.indexOf(beforeChild);
    if (idx === -1) {
      container.children.push(child);
    } else {
      container.children.splice(idx, 0, child);
    }
    pendingOps.push(OP_SET_ROOT, child.id);
    pendingOpCount += 1;
  },

  removeChild(parentInstance, child) {
    detachChild(parentInstance, child);
    removeSubtree(child);
  },

  removeChildFromContainer(container, child) {
    detachChild(container, child);
    removeSubtree(child);
  },

  clearContainer(container) {
    for (let i = 0; i < container.children.length; i++) {
      removeSubtree(container.children[i]);
    }
    container.children = [];
  },

  commitUpdate(instance, type, _prevProps, nextProps) {
    syncHandlers(instance, nextProps);
    const { style, meta } = extractHostPayload(nextProps);
    const nextText = inlineTextFor(type, nextProps);

    if (!shallowEqual(instance.style, style)) {
      instance.style = style;
      pendingOps.push(OP_STYLE, instance.id, style);
      pendingOpCount += 1;
    }
    if (!shallowEqual(instance.meta, meta)) {
      instance.meta = meta;
      pendingOps.push(OP_PROPS, instance.id, meta);
      pendingOpCount += 1;
    }
    if (nextText !== instance.text) {
      instance.text = nextText;
      pendingOps.push(OP_TEXT, instance.id, nextText ?? "");
      pendingOpCount += 1;
    }
  },

  commitTextUpdate(textInstance, _oldText, newText) {
    const next = String(newText);
    if (textInstance.text !== next) {
      textInstance.text = next;
      pendingOps.push(OP_TEXT, textInstance.id, next);
      pendingOpCount += 1;
    }
  },

  resetTextContent(instance) {
    if (instance.text !== "") {
      instance.text = "";
      pendingOps.push(OP_TEXT, instance.id, "");
      pendingOpCount += 1;
    }
  },

  commitMount() {},
  detachDeletedInstance() {},
  hideInstance() {},
  hideTextInstance() {},
  unhideInstance() {},
  unhideTextInstance() {},
  resetFormInstance() {},

  // React 19 / react-reconciler 0.31 priority & transition hooks
  NotPendingTransition: null,
  HostTransitionContext: createContext(null),

  getCurrentUpdatePriority() {
    return currentUpdatePriority;
  },
  setCurrentUpdatePriority(newPriority) {
    currentUpdatePriority = newPriority;
  },
  resolveUpdatePriority() {
    return currentUpdatePriority || DefaultEventPriority;
  },
  resolveEventType() {
    return null;
  },
  resolveEventTimeStamp() {
    return -1.1;
  },
  shouldAttemptEagerTransition() {
    return false;
  },
  maySuspendCommit() {
    return false;
  },
  preloadInstance() {
    return true;
  },
  startSuspendingCommit() {},
  suspendInstance() {},
  waitForCommitToBeReady() {
    return null;
  },
  requestPostPaintCallback(callback) {
    callback(Date.now());
  },
  beforeActiveInstanceBlur() {},
  afterActiveInstanceBlur() {},
  getInstanceFromNode() {
    return null;
  },
  prepareScopeUpdate() {},
  getInstanceFromScope() {
    return null;
  },
  rendererPackageName: "exact-react-reconciler",
  rendererVersion: "0.1.0",
};

const reconciler = Reconciler(hostConfig);

// ── Route Context (Exact3 P10 URL model) ──────────────────────────────────────

const RouteContext = createContext({ url: "/", navigate: () => {} });

export function useRoute() {
  return useContext(RouteContext);
}

// ── Root Driver ───────────────────────────────────────────────────────────────

function drainReactWork() {
  for (let pass = 0; pass < 32; pass++) {
    reconciler.flushSyncWork();
    const hadEffects = reconciler.flushPassiveEffects();
    if (!hadEffects) break;
  }
  // One final sync flush in case the last effect queued state.
  reconciler.flushSyncWork();
}

export function createExactRoot(App) {
  const container = { id: 0, children: [] };
  let lastError = null;
  const onError = (err) => {
    lastError = err;
    if (typeof __exact_log === "function") {
      __exact_log(`React error: ${err && err.stack ? err.stack : String(err)}`);
    }
  };
  const fiberRoot = reconciler.createContainer(
    container,
    ConcurrentRoot,
    null,
    false,
    null,
    "",
    onError,
    onError,
    onError,
    null
  );

  let currentUrl = "/";

  function renderTree(url) {
    currentUrl = String(url || "/");
    const el = React.createElement(
      RouteContext.Provider,
      { value: { url: currentUrl, navigate: navigateInternal } },
      React.createElement(App, null)
    );
    reconciler.updateContainerSync(el, fiberRoot, null, null);
    drainReactWork();
    if (lastError) {
      const err = lastError;
      lastError = null;
      throw err;
    }
  }

  function navigateInternal(url) {
    const next = String(url || "/");
    if (next === currentUrl) return false;
    const prevCommits = metrics.commits;
    renderTree(next);
    return metrics.commits > prevCommits;
  }

  return {
    mount(url) {
      const prevCommits = metrics.commits;
      renderTree(url);
      return metrics.commits > prevCommits;
    },
    navigate(url) {
      return navigateInternal(url);
    },
    dispatch(nodeId, eventKind, payload) {
      if (eventKind === "callback") {
        const prevCommits = metrics.commits;
        const ok = __exactInvokeCallback(nodeId, payload);
        drainReactWork();
        return ok || metrics.commits > prevCommits;
      }
      if (eventKind === "tick") {
        const prevCommits = metrics.commits;
        const fired = __exactTick(Number(payload));
        if (fired > 0) {
          drainReactWork();
        }
        return fired > 0 || metrics.commits > prevCommits;
      }
      let cur = hostNodes.get(nodeId);
      if (!cur) return false;
      let handled = false;
      const prevCommits = metrics.commits;
      const prevPriority = currentUpdatePriority;
      currentUpdatePriority = DiscreteEventPriority;
      try {
        reconciler.discreteUpdates(() => {
          if (eventKind === "press") {
            while (cur) {
              if (cur.disabled) break;
              if (cur.onPress) {
                cur.onPress({ target: nodeId, currentTarget: cur.id, nativeEvent: { locationX: 0, locationY: 0 } });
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
              cur.onSubmit({ nativeEvent: { text: String(payload ?? "") } });
              handled = true;
            }
          } else if (eventKind === "layout") {
            if (cur.onLayout) {
              let layout = { x: 0, y: 0, width: 0, height: 0 };
              try {
                layout = JSON.parse(String(payload || "{}"));
              } catch (_e) {}
              cur.onLayout({ nativeEvent: { layout }, target: nodeId });
              handled = true;
            }
          }
        });
      } finally {
        currentUpdatePriority = prevPriority;
      }
      drainReactWork();
      if (lastError) {
        const err = lastError;
        lastError = null;
        throw err;
      }
      return handled || metrics.commits > prevCommits;
    },
    tick(nowMs) {
      const prevCommits = metrics.commits;
      const fired = __exactTick(nowMs);
      if (fired > 0) {
        drainReactWork();
      }
      return fired > 0 || metrics.commits > prevCommits;
    },
    hasPendingTimers() {
      return __exactHasPendingTimers();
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
