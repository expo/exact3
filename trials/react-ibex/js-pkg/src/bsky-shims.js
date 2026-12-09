// Exact3 native-bridge compatibility shims for unmodified Bluesky (`bsky.app`).
// All pure-JS app code, ATProto SDK, React Query, Lingui, Alf, and React Navigation
// run unmodified; only native Expo / RN / @bsky.app host modules are bridged here.

import React, { useImperativeHandle, useState } from "react";
import { Image, Modal, Pressable, ScrollView, StyleSheet, Text, View } from "react-native";

export * from "./rn-community-shims.js";

// ── react-native-mmkv (synchronous in-memory store) ───────────────────────────

const mmkvStores = new Map();

export class MMKV {
  constructor(cfg = {}) {
    const id = cfg.id || "default";
    if (!mmkvStores.has(id)) mmkvStores.set(id, new Map());
    this._map = mmkvStores.get(id);
    this._listeners = new Set();
  }
  getString(k) {
    const v = this._map.get(k);
    return typeof v === "string" ? v : undefined;
  }
  getNumber(k) {
    const v = this._map.get(k);
    return typeof v === "number" ? v : undefined;
  }
  getBoolean(k) {
    const v = this._map.get(k);
    return typeof v === "boolean" ? v : undefined;
  }
  set(k, v) {
    this._map.set(k, v);
    for (const fn of this._listeners) {
      try {
        fn(k);
      } catch (_e) {}
    }
  }
  delete(k) {
    this._map.delete(k);
  }
  remove(k) {
    this._map.delete(k);
  }
  contains(k) {
    return this._map.has(k);
  }
  getAllKeys() {
    return Array.from(this._map.keys());
  }
  clearAll() {
    this._map.clear();
  }
  addOnValueChangedListener(fn) {
    this._listeners.add(fn);
    return { remove: () => this._listeners.delete(fn) };
  }
}

export function createMMKV(cfg) {
  return new MMKV(cfg);
}

// ── expo-image ────────────────────────────────────────────────────────────────

export const ExpoImage = React.forwardRef(function ExpoImage(props, _ref) {
  const { source, contentFit, style, onLoad, onLoadEnd, ...rest } = props;
  React.useEffect(() => {
    if (typeof onLoad === "function") {
      try {
        onLoad({ source: { width: 100, height: 100 } });
      } catch (_e) {}
    }
    if (typeof onLoadEnd === "function") {
      try {
        onLoadEnd();
      } catch (_e) {}
    }
  }, [onLoad, onLoadEnd]);
  return React.createElement(Image, {
    ...rest,
    source,
    resizeMode: contentFit || props.resizeMode || "cover",
    style,
  });
});
ExpoImage.prefetch = () => Promise.resolve(true);
ExpoImage.clearDiskCache = () => Promise.resolve(true);
ExpoImage.clearMemoryCache = () => Promise.resolve(true);
ExpoImage.getCachePathAsync = () => Promise.resolve(null);

export const ExpoImageBackground = ({ source, style, children }) =>
  React.createElement(View, { style }, children);

// ── expo-localization / expo-application / expo-device ────────────────────────

export const ExpoLocalization = {
  getLocales: () => [
    {
      languageCode: "en",
      languageTag: "en-US",
      regionCode: "US",
      textDirection: "ltr",
      digitGroupingSeparator: ",",
      decimalSeparator: ".",
      measurementSystem: "metric",
      currencyCode: "USD",
      currencySymbol: "$",
      temperatureUnit: "celsius",
    },
  ],
  getCalendars: () => [
    { calendar: "gregory", timeZone: "UTC", uses24hourClock: true, firstWeekday: 1 },
  ],
  locale: "en-US",
  locales: ["en-US"],
  timezone: "UTC",
  isRTL: false,
};

export const ExpoApplication = {
  nativeApplicationVersion: "1.140.0",
  nativeBuildVersion: "1140",
  applicationId: "xyz.blueskyweb.app",
  applicationName: "Bluesky",
  getIosIdForVendorAsync: () => Promise.resolve("00000000-0000-4000-8000-000000000001"),
};

export const ExpoDevice = {
  isDevice: true,
  brand: "Apple",
  manufacturer: "Apple",
  modelName: "iPhone",
  osName: "iOS",
  osVersion: "18.7.8",
  deviceYearClass: 2024,
  DeviceType: { UNKNOWN: 0, PHONE: 1, TABLET: 2, DESKTOP: 3, TV: 4 },
  getDeviceTypeAsync: () => Promise.resolve(1),
};

// ── react-native-svg (native CoreGraphics vector rendering via svg: URI) ──────

function makeSvgPrim(kind) {
  const Comp = () => null;
  Comp.__svgKind = kind;
  Comp.displayName = `Svg_${kind}`;
  return Comp;
}

export const SvgPath = makeSvgPrim("path");
export const SvgCircle = makeSvgPrim("circle");
export const SvgRect = makeSvgPrim("rect");
export const SvgLine = makeSvgPrim("line");
export const SvgEllipse = makeSvgPrim("ellipse");
export const SvgPolygon = makeSvgPrim("polygon");
export const SvgPolyline = makeSvgPrim("polyline");
export const SvgG = makeSvgPrim("g");
export const SvgNoop = () => null;

function resolveSvgColor(val, fallback) {
  if (val === undefined || val === null) return fallback;
  if (val === "currentColor") return fallback || "#000000";
  if (typeof val === "string") return val;
  return fallback;
}

function collectSvgShapes(node, inherited, out) {
  if (node == null || typeof node === "boolean") return;
  if (Array.isArray(node)) {
    for (let i = 0; i < node.length; i++) collectSvgShapes(node[i], inherited, out);
    return;
  }
  if (typeof node !== "object" || !node.type) return;
  const kind = node.type.__svgKind;
  const p = node.props || {};
  const nextFill = p.fill !== undefined ? resolveSvgColor(p.fill, inherited.color) : inherited.fill;
  const nextStroke =
    p.stroke !== undefined ? resolveSvgColor(p.stroke, inherited.color) : inherited.stroke;
  const nextSw = p.strokeWidth !== undefined ? Number(p.strokeWidth) : inherited.sw;
  const nextOp =
    p.opacity !== undefined ? Number(p.opacity) * inherited.op : inherited.op;
  const ctx = {
    color: p.color ? String(p.color) : inherited.color,
    fill: nextFill,
    stroke: nextStroke,
    sw: nextSw,
    op: nextOp,
  };
  if (kind === "g" || (!kind && p.children)) {
    collectSvgShapes(p.children, ctx, out);
    return;
  }
  if (kind === "path" && typeof p.d === "string" && p.d.length > 0) {
    out.push({
      k: "p",
      d: p.d,
      f: nextFill === undefined ? ctx.color : nextFill,
      s: nextStroke || null,
      sw: nextSw || 0,
      fr: p.fillRule || null,
      lc: p.strokeLinecap || null,
      lj: p.strokeLinejoin || null,
      o: p.fillOpacity !== undefined ? Number(p.fillOpacity) * ctx.op : ctx.op,
    });
  } else if (kind === "circle") {
    out.push({
      k: "c",
      cx: Number(p.cx) || 0,
      cy: Number(p.cy) || 0,
      r: Number(p.r) || 0,
      f: nextFill === undefined ? ctx.color : nextFill,
      s: nextStroke || null,
      sw: nextSw || 0,
      o: ctx.op,
    });
  } else if (kind === "rect") {
    out.push({
      k: "r",
      x: Number(p.x) || 0,
      y: Number(p.y) || 0,
      w: Number(p.width) || 0,
      h: Number(p.height) || 0,
      rx: Number(p.rx || p.ry) || 0,
      f: nextFill === undefined ? ctx.color : nextFill,
      s: nextStroke || null,
      sw: nextSw || 0,
      o: ctx.op,
    });
  } else if (kind === "line") {
    out.push({
      k: "l",
      x1: Number(p.x1) || 0,
      y1: Number(p.y1) || 0,
      x2: Number(p.x2) || 0,
      y2: Number(p.y2) || 0,
      s: nextStroke || ctx.color,
      sw: nextSw || 1,
      lc: p.strokeLinecap || null,
      o: ctx.op,
    });
  } else if (kind === "ellipse") {
    out.push({
      k: "e",
      cx: Number(p.cx) || 0,
      cy: Number(p.cy) || 0,
      rx: Number(p.rx) || 0,
      ry: Number(p.ry) || 0,
      f: nextFill === undefined ? ctx.color : nextFill,
      s: nextStroke || null,
      sw: nextSw || 0,
      o: ctx.op,
    });
  }
}

export function Svg({ width, height, viewBox, fill, stroke, strokeWidth, color, style, children }) {
  const flat = StyleSheet.flatten(style) || {};
  const w = Number(width ?? flat.width) || 20;
  const h = Number(height ?? flat.height) || 20;
  let vb = [0, 0, w, h];
  if (typeof viewBox === "string") {
    const nums = viewBox.trim().split(/[\s,]+/).map(Number);
    if (nums.length === 4 && nums.every(Number.isFinite)) vb = nums;
  }
  const baseColor = color || flat.color || (typeof fill === "string" && fill !== "none" ? fill : "#000000");
  const shapes = [];
  collectSvgShapes(
    children,
    {
      color: baseColor,
      fill: fill !== undefined ? resolveSvgColor(fill, baseColor) : undefined,
      stroke: stroke !== undefined ? resolveSvgColor(stroke, baseColor) : undefined,
      sw: strokeWidth !== undefined ? Number(strokeWidth) : 0,
      op: flat.opacity !== undefined ? Number(flat.opacity) : 1,
    },
    shapes
  );
  if (shapes.length > 0) {
    const uri = "svg:" + JSON.stringify({ vb, w, h, s: shapes });
    return React.createElement(Image, {
      source: { uri },
      resizeMode: "contain",
      style: [{ width: w, height: h }, style],
    });
  }
  return React.createElement(View, {
    style: [{ width: w, height: h, alignItems: "center", justifyContent: "center" }, style],
  });
}

// ── react-native-pager-view ───────────────────────────────────────────────────

export const PagerView = React.forwardRef(function PagerView(props, ref) {
  const { initialPage = 0, onPageSelected, style, children } = props;
  const [page, setPageState] = useState(initialPage);
  useImperativeHandle(ref, () => ({
    setPage(next) {
      setPageState(next);
      if (typeof onPageSelected === "function") {
        onPageSelected({ nativeEvent: { position: next } });
      }
    },
    setPageWithoutAnimation(next) {
      setPageState(next);
    },
    setScrollEnabled() {},
  }));
  const arr = React.Children.toArray(children);
  const active = arr[page] || arr[0] || null;
  return React.createElement(View, { style: [{ flex: 1 }, style] }, active);
});

// ── react-native-keyboard-controller ──────────────────────────────────────────

export function KeyboardProvider({ children }) {
  return children || null;
}
export const KeyboardAwareScrollView = ScrollView;
export const KeyboardAvoidingView = View;
export const KeyboardStickyView = View;
export const KeyboardGestureArea = View;
export const KeyboardController = {
  dismiss: () => Promise.resolve(),
  setInputMode: () => {},
  setDefaultMode: () => {},
  isVisible: () => false,
};
export const KeyboardEvents = {
  addListener: () => ({ remove: () => {} }),
};
export function useKeyboardHandler() {}
export function useGenericKeyboardHandler() {}
export function useReanimatedKeyboardAnimation() {
  return { height: { value: 0 }, progress: { value: 0 } };
}
export function useKeyboardController() {
  return { setEnabled: () => {}, enabled: true };
}
export function useKeyboardState() {
  return { isVisible: false, height: 0 };
}

// ── @bsky.app/* native modules ────────────────────────────────────────────────

export function BottomSheetProvider({ children }) {
  return children || null;
}
export const BottomSheet = React.forwardRef(function BottomSheet({ children }, ref) {
  const [open, setOpen] = useState(false);
  useImperativeHandle(ref, () => ({
    present: () => setOpen(true),
    dismiss: () => setOpen(false),
    snapToIndex: () => {},
  }));
  if (!open) return null;
  return React.createElement(Modal, { visible: true, transparent: true }, children);
});
export const BottomSheetOutlet = () => null;
export const UITextView = Text;
export const LinearGradient = ({ colors, style, children }) =>
  React.createElement(
    View,
    { style: [{ backgroundColor: Array.isArray(colors) && colors[0] ? colors[0] : "transparent" }, style] },
    children
  );
export const BlurView = ({ style, children }) => React.createElement(View, { style }, children);
export const GlassView = ({ style, children }) => React.createElement(View, { style }, children);

// ── react-native-nano-icons -> Crisp SF Symbols on Exact3 ────────────────────

const BSKY_ICON_TO_SF = [
  ["home", "house.fill"],
  ["search", "magnifyingglass"],
  ["magnifying", "magnifyingglass"],
  ["bell", "bell.fill"],
  ["notif", "bell.fill"],
  ["message", "bubble.left.and.bubble.right.fill"],
  ["chat", "bubble.left.fill"],
  ["bubble", "bubble.left"],
  ["reply", "bubble.left"],
  ["repost", "arrow.2.squarepath"],
  ["retweet", "arrow.2.squarepath"],
  ["heart", "heart.fill"],
  ["like", "heart"],
  ["bookmark", "bookmark"],
  ["share", "square.and.arrow.up"],
  ["person", "person.fill"],
  ["user", "person.circle.fill"],
  ["profile", "person.circle.fill"],
  ["menu", "line.3.horizontal"],
  ["bars", "line.3.horizontal"],
  ["plus", "plus"],
  ["compose", "square.and.pencil"],
  ["pencil", "pencil"],
  ["edit", "pencil"],
  ["gear", "gearshape"],
  ["settings", "gearshape"],
  ["globe", "globe"],
  ["world", "globe"],
  ["chevron_top_bottom", "chevron.up.chevron.down"],
  ["chevron_left", "chevron.left"],
  ["arrow_left", "arrow.left"],
  ["chevron_right", "chevron.right"],
  ["arrow_right", "arrow.right"],
  ["chevron_down", "chevron.down"],
  ["chevron_bottom", "chevron.down"],
  ["chevron_up", "chevron.up"],
  ["chevron_top", "chevron.up"],
  ["exclamation", "exclamationmark.circle.fill"],
  ["warning", "exclamationmark.triangle.fill"],
  ["info", "info.circle"],
  ["calendar", "calendar"],
  ["envelope", "envelope"],
  ["mail", "envelope"],
  ["key", "key.fill"],
  ["rotate", "arrow.clockwise"],
  ["refresh", "arrow.clockwise"],
  ["plus", "plus"],
  ["minus", "minus"],
  ["times", "xmark"],
  ["close", "xmark"],
  ["check", "checkmark"],
  ["dot", "ellipsis"],
  ["ellipsis", "ellipsis"],
  ["trash", "trash"],
  ["star", "star.fill"],
  ["sparkle", "sparkles"],
  ["hash", "number"],
  ["feed", "number"],
  ["list", "list.bullet"],
  ["lock", "lock.fill"],
  ["shield", "checkmark.shield.fill"],
  ["verified", "checkmark.seal.fill"],
  ["eye", "eye"],
  ["play", "play.fill"],
  ["pause", "pause.fill"],
  ["image", "photo"],
  ["camera", "camera"],
  ["link", "link"],
  ["at", "at"],
];

function bskyGlyphToSf(name) {
  const lower = String(name || "").toLowerCase().replace(/-/g, "_");
  for (let i = 0; i < BSKY_ICON_TO_SF.length; i++) {
    if (lower.includes(BSKY_ICON_TO_SF[i][0])) return BSKY_ICON_TO_SF[i][1];
  }
  return "circle.fill";
}

export function createIconSet() {
  return React.forwardRef(function NanoIcon(props, _ref) {
    const { name, size = 20, color = "#0085ff", style } = props || {};
    const c = Array.isArray(color) ? color[0] || "#0085ff" : color || "#0085ff";
    return React.createElement(Image, {
      source: { uri: `sf://${bskyGlyphToSf(name)}` },
      style: [{ width: Number(size) || 20, height: Number(size) || 20, tintColor: c }, style],
      resizeMode: "contain",
    });
  });
}

// ── @sentry/react-native & telemetry no-ops ───────────────────────────────────

const noopScope = {
  setTag: () => {},
  setTags: () => {},
  setUser: () => {},
  setContext: () => {},
  setExtra: () => {},
  setLevel: () => {},
  addBreadcrumb: () => {},
  clear: () => {},
};

export const SentryShim = {
  init: () => {},
  wrap: (Comp) => Comp,
  captureException: () => {},
  captureMessage: () => {},
  addBreadcrumb: () => {},
  setUser: () => {},
  setTag: () => {},
  setTags: () => {},
  setContext: () => {},
  setExtra: () => {},
  getGlobalScope: () => noopScope,
  getCurrentScope: () => noopScope,
  getIsolationScope: () => noopScope,
  withScope: (fn) => fn && fn(noopScope),
  startSpan: (_opts, fn) => (typeof fn === "function" ? fn({}) : undefined),
  reactNavigationIntegration: () => ({ registerNavigationContainer: () => {} }),
  mobileReplayIntegration: () => ({}),
  feedbackIntegration: () => ({}),
  browserTracingIntegration: () => ({}),
};

// ── Generic recursive Proxy fallback for unexercised native Expo/Bsky modules ─

export function makeNativeModuleStub(name) {
  const cache = new Map();
  const makeNode = (label) => {
    function NativeStub(props) {
      if (this instanceof NativeStub) {
        return makeNode(`${label}#instance`);
      }
      if (props && typeof props === "object" && ("children" in props || "style" in props)) {
        return React.createElement(View, { style: props.style }, props.children);
      }
      return undefined;
    }
    NativeStub.displayName = label;
    return new Proxy(NativeStub, {
      get(target, prop) {
        if (prop === "__esModule") return true;
        if (prop === "default") return proxy;
        if (prop === "then") return undefined;
        if (prop === "$$typeof") return undefined;
        if (prop === "prototype" || prop === "displayName" || prop === "name" || prop === "length") {
          return target[prop];
        }
        if (typeof prop === "symbol") return undefined;
        if (cache.has(prop)) return cache.get(prop);
        let val;
        if (prop.endsWith("Provider") || prop.endsWith("Context")) {
          val = ({ children }) => children || null;
        } else if (prop.startsWith("use")) {
          val = () => ({});
        } else if (prop.includes("Permission") && prop.endsWith("Async")) {
          val = () =>
            Promise.resolve({ granted: false, status: "undetermined", canAskAgain: true });
        } else if (prop.endsWith("Async")) {
          val = () => Promise.resolve(null);
        } else if (prop.startsWith("add") && prop.includes("Listener")) {
          val = () => ({ remove: () => {} });
        } else if (
          prop.startsWith("is") ||
          prop.startsWith("has") ||
          prop.startsWith("can") ||
          prop === "getIsReducedMotionEnabled" ||
          prop === "getIsLowPowerModeEnabled"
        ) {
          val = () => false;
        } else {
          val = makeNode(`${label}.${prop}`);
        }
        cache.set(prop, val);
        return val;
      },
    });
  };
  const proxy = makeNode(name || "NativeStub");
  return proxy;
}
