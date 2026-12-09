// Exact3 compatibility shims for native-bridge React Native community packages
// (Reanimated v4, Worklets, SafeAreaContext, Screens, GestureHandler, DrawerLayout,
// AsyncStorage, MaterialDesignIcons -> SF Symbols, Expo minimal host modules).

import React, { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import {
  Animated as RNAnimated,
  Easing as RNEasing,
  Image,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
  useWindowDimensions,
} from "react-native";

// ── react-native-safe-area-context ────────────────────────────────────────────

const DEFAULT_INSETS = { top: 0, right: 0, bottom: 20, left: 0 };
export const SafeAreaInsetsContext = createContext(DEFAULT_INSETS);
export const SafeAreaFrameContext = createContext({ x: 0, y: 0, width: 390, height: 844 });
export const initialWindowMetrics = {
  frame: { x: 0, y: 0, width: 390, height: 844 },
  insets: DEFAULT_INSETS,
};

export function SafeAreaProvider({ children, style, initialMetrics }) {
  const dims = useWindowDimensions();
  const insets = (initialMetrics && initialMetrics.insets) || DEFAULT_INSETS;
  const frame = useMemo(
    () => ({ x: 0, y: 0, width: dims.width, height: dims.height }),
    [dims.width, dims.height]
  );
  return React.createElement(
    SafeAreaFrameContext.Provider,
    { value: frame },
    React.createElement(
      SafeAreaInsetsContext.Provider,
      { value: insets },
      React.createElement(View, { style: [{ flex: 1 }, style] }, children)
    )
  );
}

export function SafeAreaView({ children, style, edges }) {
  const insets = useSafeAreaInsets();
  const edgeSet = Array.isArray(edges) ? new Set(edges) : null;
  const pad = {
    paddingTop: !edgeSet || edgeSet.has("top") ? insets.top : 0,
    paddingRight: !edgeSet || edgeSet.has("right") ? insets.right : 0,
    paddingBottom: !edgeSet || edgeSet.has("bottom") ? insets.bottom : 0,
    paddingLeft: !edgeSet || edgeSet.has("left") ? insets.left : 0,
  };
  return React.createElement(View, { style: [pad, style] }, children);
}

export function useSafeAreaInsets() {
  return useContext(SafeAreaInsetsContext) || DEFAULT_INSETS;
}

export function useSafeAreaFrame() {
  return useContext(SafeAreaFrameContext);
}

export const SafeAreaConsumer = SafeAreaInsetsContext.Consumer;

// ── react-native-worklets ─────────────────────────────────────────────────────

export function scheduleOnRN(fn, ...args) {
  if (typeof fn === "function") {
    return fn(...args);
  }
}

export function scheduleOnUI(fn, ...args) {
  if (typeof fn === "function") {
    return fn(...args);
  }
}

export function isUIRuntime() {
  return false;
}

export function runOnJS(fn) {
  return (...args) => (typeof fn === "function" ? fn(...args) : undefined);
}

export function runOnUI(fn) {
  return (...args) => (typeof fn === "function" ? fn(...args) : undefined);
}

// ── react-native-reanimated (JS-driven on Exact3) ─────────────────────────────

export const ReduceMotion = {
  System: "system",
  Always: "always",
  Never: "never",
};

export const Extrapolation = {
  EXTEND: "extend",
  CLAMP: "clamp",
  IDENTITY: "identity",
};

export function useReducedMotion() {
  return false;
}

export function isSharedValue(v) {
  return Boolean(v && typeof v === "object" && v.__exactSharedValue === true);
}

let activeSharedValueTracker = null;

class ExactSharedValue {
  constructor(initial) {
    this.__exactSharedValue = true;
    this._value = initial;
    this._listeners = new Set();
  }
  get value() {
    if (activeSharedValueTracker) activeSharedValueTracker.add(this);
    return this._value;
  }
  set value(next) {
    const resolved = next && typeof next === "object" && next.__exactAnim ? next.toValue : next;
    const onFinish = next && typeof next === "object" && next.__exactAnim ? next.callback : null;
    const prev = this._value;
    this._value = resolved;
    if (prev !== resolved) {
      for (const fn of this._listeners) {
        try {
          fn(resolved, prev);
        } catch (_e) {}
      }
    }
    if (typeof onFinish === "function") {
      try {
        onFinish(true, resolved);
      } catch (_e) {}
    }
  }
  get() {
    if (activeSharedValueTracker) activeSharedValueTracker.add(this);
    return this._value;
  }
  set(v) {
    this.value = typeof v === "function" ? v(this._value) : v;
  }
  addListener(_id, fn) {
    if (typeof fn === "function") this._listeners.add(fn);
  }
  removeListener(_id, fn) {
    if (typeof fn === "function") this._listeners.delete(fn);
  }
  modify(fn) {
    if (typeof fn === "function") this.value = fn(this._value);
  }
}

export function makeMutable(initial) {
  return new ExactSharedValue(initial);
}

export function useSharedValue(initial) {
  const ref = useRef(null);
  if (ref.current === null) {
    ref.current = new ExactSharedValue(initial);
  }
  return ref.current;
}

export function useDerivedValue(updater, deps) {
  const val = useSharedValue(undefined);
  val._value = typeof updater === "function" ? updater() : undefined;
  return val;
}

export function useAnimatedStyle(updater, deps) {
  const [rev, setRev] = useState(0);
  const trackedRef = useRef(null);
  const prevTracker = activeSharedValueTracker;
  const accessed = new Set();
  activeSharedValueTracker = accessed;
  let style = {};
  try {
    style = typeof updater === "function" ? updater() : {};
  } catch (_e) {
    style = {};
  } finally {
    activeSharedValueTracker = prevTracker;
  }
  const snapshot = Array.from(accessed, (sv) => [sv, sv._value]);
  trackedRef.current = snapshot;
  useEffect(() => {
    const entries = trackedRef.current || [];
    if (entries.length === 0) return undefined;
    let scheduled = false;
    const onChange = () => {
      if (scheduled) return;
      scheduled = true;
      queueMicrotask(() => {
        scheduled = false;
        setRev((n) => n + 1);
      });
    };
    let stale = false;
    for (let i = 0; i < entries.length; i++) {
      const [sv, val] = entries[i];
      sv._listeners.add(onChange);
      if (sv._value !== val) stale = true;
    }
    if (stale) onChange();
    return () => {
      for (let i = 0; i < entries.length; i++) {
        entries[i][0]._listeners.delete(onChange);
      }
    };
  }, [rev, ...(Array.isArray(deps) ? deps : [])]);
  return style || {};
}

export function useAnimatedReaction(prepare, react, deps) {
  const prevRef = useRef(null);
  useEffect(() => {
    try {
      const next = typeof prepare === "function" ? prepare() : undefined;
      if (next !== prevRef.current) {
        const prev = prevRef.current;
        prevRef.current = next;
        if (typeof react === "function") react(next, prev);
      }
    } catch (_e) {}
  }, deps);
}

export function useAnimatedRef() {
  return useRef(null);
}

export function measure() {
  return { x: 0, y: 0, width: 0, height: 0, pageX: 0, pageY: 0 };
}

export function withTiming(toValue, _config, callback) {
  return { __exactAnim: true, toValue, callback };
}

export function withSpring(toValue, _config, callback) {
  return { __exactAnim: true, toValue, callback };
}

export function withDelay(_delay, anim) {
  return anim;
}

export function withRepeat(anim) {
  return anim;
}

export function withSequence(...anims) {
  return anims.length > 0 ? anims[anims.length - 1] : 0;
}

export function cancelAnimation() {}

export function interpolate(value, inputRange, outputRange, extrap) {
  if (!Array.isArray(inputRange) || !Array.isArray(outputRange) || inputRange.length < 2) {
    return outputRange && outputRange[0] != null ? outputRange[0] : 0;
  }
  const v = Number(value) || 0;
  if (v <= inputRange[0]) return outputRange[0];
  if (v >= inputRange[inputRange.length - 1]) return outputRange[outputRange.length - 1];
  for (let i = 0; i < inputRange.length - 1; i++) {
    if (v >= inputRange[i] && v <= inputRange[i + 1]) {
      const t = (v - inputRange[i]) / (inputRange[i + 1] - inputRange[i] || 1);
      const a = Number(outputRange[i]) || 0;
      const b = Number(outputRange[i + 1]) || 0;
      return a + (b - a) * t;
    }
  }
  void extrap;
  return outputRange[outputRange.length - 1];
}

export function interpolateColor(value, inputRange, outputRange) {
  if (!Array.isArray(outputRange) || outputRange.length === 0) return "#000000";
  const v = Number(value) || 0;
  if (v <= (inputRange && inputRange[0] != null ? inputRange[0] : 0)) return outputRange[0];
  return outputRange[outputRange.length - 1];
}

export function cubicBezier(x1, y1, x2, y2) {
  return `cubic-bezier(${x1},${y1},${x2},${y2})`;
}

export function linear(..._points) {
  return "linear";
}

export const Easing = {
  ...RNEasing,
  bezier: (x1, y1, x2, y2) => (t) => t * t * (3 - 2 * t),
};

export const ReanimatedDefault = {
  View: RNAnimated.View,
  Text: RNAnimated.Text,
  Image: RNAnimated.Image,
  ScrollView: RNAnimated.ScrollView,
  FlatList: RNAnimated.FlatList,
  createAnimatedComponent: RNAnimated.createAnimatedComponent,
  Easing,
  ReduceMotion,
  Extrapolation,
  useSharedValue,
  useDerivedValue,
  useAnimatedStyle,
  useAnimatedReaction,
  useAnimatedRef,
  useReducedMotion,
  isSharedValue,
  withTiming,
  withSpring,
  withDelay,
  withRepeat,
  withSequence,
  cancelAnimation,
  interpolate,
  interpolateColor,
  cubicBezier,
  linear,
  measure,
};

// ── react-native-drawer-layout ────────────────────────────────────────────────

export const DrawerProgressContext = createContext(new ExactSharedValue(0));
export const DrawerGestureContext = createContext(null);

export function useDrawerProgress() {
  return useContext(DrawerProgressContext);
}

export function Drawer({
  open = false,
  onClose,
  renderDrawerContent,
  drawerStyle,
  drawerPosition = "left",
  children,
  style,
}) {
  const progress = useSharedValue(open ? 1 : 0);
  progress._value = open ? 1 : 0;
  const flatDrawer = StyleSheet.flatten(drawerStyle) || {};
  const width = typeof flatDrawer.width === "number" ? flatDrawer.width : 290;

  return React.createElement(
    DrawerProgressContext.Provider,
    { value: progress },
    React.createElement(
      View,
      { style: [{ flex: 1, position: "relative" }, style] },
      React.createElement(View, { style: { flex: 1 } }, children),
      open
        ? React.createElement(
            Pressable,
            {
              testID: "drawer-overlay",
              onPress: () => {
                if (typeof onClose === "function") onClose();
              },
              style: {
                position: "absolute",
                top: 0,
                left: 0,
                right: 0,
                bottom: 0,
                backgroundColor: "rgba(0,0,0,0.45)",
                zIndex: 40,
              },
            }
          )
        : null,
      open
        ? React.createElement(
            View,
            {
              testID: "drawer-panel",
              style: [
                {
                  position: "absolute",
                  top: 0,
                  bottom: 0,
                  left: drawerPosition === "right" ? undefined : 0,
                  right: drawerPosition === "right" ? 0 : undefined,
                  width,
                  backgroundColor: "#ffffff",
                  zIndex: 50,
                  shadowColor: "#000000",
                  shadowOpacity: 0.25,
                  shadowRadius: 12,
                },
                drawerStyle,
              ],
            },
            typeof renderDrawerContent === "function" ? renderDrawerContent() : null
          )
        : null
    )
  );
}

// ── react-native-gesture-handler ──────────────────────────────────────────────

export function GestureHandlerRootView({ children, style }) {
  return React.createElement(View, { style: [{ flex: 1 }, style] }, children);
}
export const RectButton = Pressable;
export const BorderlessButton = Pressable;
export const BaseButton = Pressable;
export const PanGestureHandler = ({ children }) => children;
export const TapGestureHandler = ({ children }) => children;
export const GestureDetector = ({ children }) => children;
export const State = { UNDETERMINED: 0, FAILED: 1, BEGAN: 2, CANCELLED: 3, ACTIVE: 4, END: 5 };
export const Directions = { RIGHT: 1, LEFT: 2, UP: 4, DOWN: 8 };
const chainGesture = () => {
  const g = new Proxy({}, { get: () => () => g });
  return g;
};
export const Gesture = {
  Pan: chainGesture,
  Tap: chainGesture,
  LongPress: chainGesture,
  Fling: chainGesture,
  Pinch: chainGesture,
  Rotation: chainGesture,
  Simultaneous: chainGesture,
  Race: chainGesture,
  Exclusive: chainGesture,
};

// ── react-native-screens & @react-native-masked-view/masked-view ──────────────

export function enableScreens() {}
export function enableFreeze() {}
export function screensEnabled() {
  return false;
}
export function ScreenContainer({ children, style }) {
  return React.createElement(View, { style: [{ flex: 1 }, style] }, children);
}
export function Screen({ children, style, active, activityState }) {
  if (active === 0 || activityState === 0) return null;
  return React.createElement(View, { style: [{ flex: 1 }, style] }, children);
}
export const ScreenStack = ScreenContainer;
export const ScreenStackItem = Screen;
export const ScreenStackHeaderConfig = () => null;
export const ScreenStackHeaderBackButtonImage = () => null;
export const ScreenStackHeaderLeftView = ({ children }) => children || null;
export const ScreenStackHeaderRightView = ({ children }) => children || null;
export const ScreenStackHeaderCenterView = ({ children }) => children || null;
export const ScreenStackHeaderTitleView = ({ children }) => children || null;
export const FullWindowOverlay = ({ children }) => children || null;
export const Tabs = {
  Host: ScreenContainer,
  Screen,
  Accessory: ({ children }) => children || null,
};
export const MaskedView = ({ children, style }) =>
  React.createElement(View, { style }, children);

// ── @react-native-async-storage/async-storage ─────────────────────────────────

const storageMap = new Map();
export const AsyncStorage = {
  async getItem(key) {
    return storageMap.has(key) ? storageMap.get(key) : null;
  },
  async setItem(key, value) {
    storageMap.set(key, String(value));
  },
  async removeItem(key) {
    storageMap.delete(key);
  },
  async clear() {
    storageMap.clear();
  },
  async getAllKeys() {
    return Array.from(storageMap.keys());
  },
  async multiGet(keys) {
    return keys.map((k) => [k, storageMap.has(k) ? storageMap.get(k) : null]);
  },
  async multiSet(pairs) {
    for (const [k, v] of pairs) storageMap.set(k, String(v));
  },
  async multiRemove(keys) {
    for (const k of keys) storageMap.delete(k);
  },
};

// ── @react-native-vector-icons/material-design-icons -> SF Symbols ────────────

const MDI_TO_SF = {
  menu: "line.3.horizontal",
  "arrow-left": "arrow.left",
  "arrow-right": "arrow.right",
  "chevron-left": "chevron.left",
  "chevron-right": "chevron.right",
  "chevron-down": "chevron.down",
  "chevron-up": "chevron.up",
  close: "xmark",
  "close-circle": "xmark.circle.fill",
  check: "checkmark",
  "check-circle": "checkmark.circle.fill",
  "check-bold": "checkmark",
  plus: "plus",
  minus: "minus",
  magnify: "magnifyingglass",
  "dots-vertical": "ellipsis",
  "dots-horizontal": "ellipsis",
  home: "house.fill",
  "home-outline": "house",
  heart: "heart.fill",
  "heart-outline": "heart",
  star: "star.fill",
  "star-outline": "star",
  bell: "bell.fill",
  "bell-outline": "bell",
  camera: "camera.fill",
  "camera-outline": "camera",
  "account-circle": "person.circle.fill",
  account: "person.fill",
  cog: "gearshape.fill",
  "cog-outline": "gearshape",
  "theme-light-dark": "circle.lefthalf.filled",
  palette: "paintpalette.fill",
  "format-text": "textformat",
  inbox: "tray.fill",
  "inbox-outline": "tray",
  send: "paperplane.fill",
  "send-outline": "paperplane",
  delete: "trash.fill",
  "delete-outline": "trash",
  pencil: "pencil",
  share: "square.and.arrow.up",
  "share-variant": "square.and.arrow.up",
  information: "info.circle.fill",
  "information-outline": "info.circle",
  alert: "exclamationmark.triangle.fill",
  "alert-circle": "exclamationmark.circle.fill",
  bookmark: "bookmark.fill",
  "bookmark-outline": "bookmark",
  folder: "folder.fill",
  "folder-outline": "folder",
  email: "envelope.fill",
  "email-outline": "envelope",
  calendar: "calendar",
  clock: "clock.fill",
  "clock-outline": "clock",
  music: "music.note",
  "music-note": "music.note",
  album: "opticaldisc.fill",
  history: "clock.arrow.circlepath",
  "newspaper-variant": "newspaper.fill",
  shopping: "bag.fill",
  cart: "cart.fill",
  walk: "figure.walk",
  train: "tram.fill",
  car: "car.fill",
  airplane: "airplane",
  "weather-sunny": "sun.max.fill",
  "weather-night": "moon.fill",
  "eye": "eye.fill",
  "eye-off": "eye.slash.fill",
  lock: "lock.fill",
  "download": "arrow.down.circle.fill",
  "upload": "arrow.up.circle.fill",
  "refresh": "arrow.clockwise",
  "filter": "line.3.horizontal.decrease.circle",
  "sort": "arrow.up.arrow.down",
  "play": "play.fill",
  "pause": "pause.fill",
  "stop": "stop.fill",
  "skip-next": "forward.end.fill",
  "skip-previous": "backward.end.fill",
  "equalizer": "slider.horizontal.3",
  "format-align-left": "text.alignleft",
  "format-align-center": "text.aligncenter",
  "format-align-right": "text.alignright",
  "format-bold": "bold",
  "format-italic": "italic",
  "format-underline": "underline",
  "checkbox-marked": "checkmark.square.fill",
  "checkbox-blank-outline": "square",
  "radiobox-marked": "largecircle.fill.circle",
  "radiobox-blank": "circle",
  "numeric-1-circle": "1.circle.fill",
  "numeric-2-circle": "2.circle.fill",
  "numeric-3-circle": "3.circle.fill",
};

export function MaterialDesignIcon({ name = "circle", size = 24, color = "#1c1b1f", style }) {
  const sf = MDI_TO_SF[name] || (name && name.includes("outline") ? "circle" : "circle.fill");
  return React.createElement(Image, {
    source: { uri: `sf://${sf}` },
    style: [{ width: size, height: size, tintColor: color }, style],
    resizeMode: "contain",
  });
}

// ── Expo minimal host shims ───────────────────────────────────────────────────

export function useFonts(_map) {
  return [true, null];
}
export function useKeepAwake() {}
export const SplashScreen = {
  preventAutoHideAsync: () => Promise.resolve(true),
  hideAsync: () => Promise.resolve(true),
  hide: () => {},
};
export function ExpoStatusBar() {
  return null;
}
export const Updates = {
  reloadAsync: () => Promise.resolve(),
  checkForUpdateAsync: () => Promise.resolve({ isAvailable: false }),
};
export const ExecutionEnvironment = {
  Bare: "bare",
  Standalone: "standalone",
  StoreClient: "storeClient",
};
export const ExpoConstants = {
  executionEnvironment: ExecutionEnvironment.Bare,
  expoConfig: { name: "PaperExample", slug: "paper-example" },
  statusBarHeight: 0,
};
export const ExpoCrypto = {
  randomUUID: () => "00000000-0000-4000-8000-000000000000",
};
