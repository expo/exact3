// Platform APIs, Dimensions, Appearance, NativeModules, PanResponder, and Easing
// for Exact3's React Native compatibility layer.

import React, { useEffect, useState } from "react";
import { __exactRegisterCallback } from "./polyfill.js";

function sendNativeCmd(cmd, payload) {
  if (typeof __exact_native_cmd === "function") {
    try {
      __exact_native_cmd(JSON.stringify({ cmd, ...payload }));
      return true;
    } catch (_e) {}
  }
  return false;
}

// ── Dimensions, PixelRatio & useWindowDimensions ──────────────────────────────

export const windowDims = { width: 390, height: 844, scale: 3, fontScale: 1 };
const dimListeners = new Set();

export function __exactNotifyResize(width, height) {
  windowDims.width = Number(width) || windowDims.width;
  windowDims.height = Number(height) || windowDims.height;
  const payload = { window: { ...windowDims }, screen: { ...windowDims } };
  for (const fn of dimListeners) {
    try {
      fn(payload);
    } catch (_e) {}
  }
}

export const Dimensions = {
  get(_dim) {
    return { ...windowDims };
  },
  set(dims) {
    if (dims && dims.window) {
      Object.assign(windowDims, dims.window);
    }
  },
  addEventListener(type, handler) {
    if (type === "change" && typeof handler === "function") {
      dimListeners.add(handler);
    }
    return {
      remove() {
        dimListeners.delete(handler);
      },
    };
  },
};

export function useWindowDimensions() {
  const [dims, setDims] = useState(() => Dimensions.get("window"));
  useEffect(() => {
    const sub = Dimensions.addEventListener("change", ({ window }) => {
      setDims(window);
    });
    return () => sub.remove();
  }, []);
  return dims;
}

export function useVerticalBarEdgeIOS() {
  return { top: 0, bottom: 0 };
}

export const PixelRatio = {
  get() {
    return windowDims.scale;
  },
  getFontScale() {
    return windowDims.fontScale;
  },
  getPixelSizeForLayoutSize(size) {
    return Math.round(size * windowDims.scale);
  },
  roundToNearestPixel(size) {
    return Math.round(size * windowDims.scale) / windowDims.scale;
  },
};

export const DeviceInfo = {
  getConstants() {
    return {
      Dimensions: {
        window: { ...windowDims },
        screen: { ...windowDims },
      },
      isIPhoneX_deprecated: true,
    };
  },
};

// ── Appearance & useColorScheme ───────────────────────────────────────────────

let colorScheme = "light";
const appearanceListeners = new Set();

export const Appearance = {
  getColorScheme() {
    return colorScheme;
  },
  setColorScheme(next) {
    const val = next === "dark" ? "dark" : "light";
    if (val === colorScheme) return;
    colorScheme = val;
    for (const fn of appearanceListeners) {
      try {
        fn({ colorScheme });
      } catch (_e) {}
    }
  },
  addChangeListener(fn) {
    if (typeof fn === "function") appearanceListeners.add(fn);
    return {
      remove() {
        appearanceListeners.delete(fn);
      },
    };
  },
};

export function useColorScheme() {
  const [scheme, setScheme] = useState(() => Appearance.getColorScheme());
  useEffect(() => {
    const sub = Appearance.addChangeListener(({ colorScheme: next }) => {
      setScheme(next);
    });
    return () => sub.remove();
  }, []);
  return scheme;
}

// ── Platform, DynamicColorIOS, PlatformColor, Native Dialogs & Capabilities ───

export const Platform = {
  OS: "ios",
  Version: "18.0",
  isPad: false,
  isTV: false,
  isVision: false,
  isTesting: false,
  constants: {
    osVersion: "18.0",
    interfaceIdiom: "phone",
    systemName: "iOS",
    reactNativeVersion: { major: 0, minor: 89, patch: 0, prerelease: "rc.5" },
  },
  select(spec) {
    if (!spec) return undefined;
    if (Object.prototype.hasOwnProperty.call(spec, "ios")) return spec.ios;
    if (Object.prototype.hasOwnProperty.call(spec, "native")) return spec.native;
    return spec.default;
  },
};

export function DynamicColorIOS(tuple) {
  if (!tuple || typeof tuple !== "object") return "#000000";
  return colorScheme === "dark" ? tuple.dark || tuple.light : tuple.light || tuple.dark;
}

const PLATFORM_COLORS = {
  label: "#000000",
  secondaryLabel: "#3c3c4399",
  tertiaryLabel: "#3c3c434c",
  systemBackground: "#ffffff",
  secondarySystemBackground: "#f2f2f7",
  systemGroupedBackground: "#f2f2f7",
  secondarySystemGroupedBackground: "#ffffff",
  separator: "#3c3c4349",
  link: "#007aff",
  systemBlue: "#007aff",
  systemRed: "#ff3b30",
  systemGreen: "#34c759",
  systemOrange: "#ff9500",
  systemYellow: "#ffcc00",
  systemPurple: "#af52de",
  systemPink: "#ff2d55",
  systemGray: "#8e8e93",
  systemGray2: "#aeaeb2",
  systemGray4: "#d1d1d6",
  systemGray6: "#f2f2f7",
};

export function PlatformColor(...names) {
  for (let i = 0; i < names.length; i++) {
    const n = names[i];
    if (typeof n === "string" && PLATFORM_COLORS[n]) {
      return PLATFORM_COLORS[n];
    }
  }
  return "#007aff";
}

export function processColor(c) {
  return c;
}

let lastAlert = null;
export const Alert = {
  alert(title, message, buttons) {
    const btns = Array.isArray(buttons) && buttons.length > 0
      ? buttons
      : [{ text: "OK", style: "default" }];
    const wireButtons = btns.map((b) => ({
      text: String((b && b.text) || "OK"),
      style: String((b && b.style) || "default"),
      cbId: b && typeof b.onPress === "function" ? __exactRegisterCallback(() => b.onPress()) : 0,
    }));
    lastAlert = { title, message, buttons: btns };
    sendNativeCmd("alert", {
      title: String(title ?? ""),
      message: message != null ? String(message) : "",
      buttons: wireButtons,
    });
  },
  prompt(title, message, callbackOrButtons, _type, defaultValue) {
    lastAlert = { title, message, buttons: callbackOrButtons || [] };
    const cbId =
      typeof callbackOrButtons === "function"
        ? __exactRegisterCallback((v) => callbackOrButtons(String(v ?? "")))
        : 0;
    sendNativeCmd("prompt", {
      title: String(title ?? ""),
      message: message != null ? String(message) : "",
      defaultValue: defaultValue != null ? String(defaultValue) : "",
      cbId,
    });
  },
  __getLastAlert() {
    return lastAlert;
  },
};

export const ActionSheetIOS = {
  showActionSheetWithOptions(options = {}, callback) {
    const cbId =
      typeof callback === "function"
        ? __exactRegisterCallback((idx) => callback(Number(idx) || 0))
        : 0;
    if (
      !sendNativeCmd("actionSheet", {
        title: options.title || "",
        message: options.message || "",
        options: Array.isArray(options.options) ? options.options.map(String) : [],
        cancelButtonIndex: options.cancelButtonIndex ?? -1,
        destructiveButtonIndex: options.destructiveButtonIndex ?? -1,
        cbId,
      }) &&
      typeof callback === "function"
    ) {
      callback(0);
    }
  },
  showShareActionSheetWithOptions(options = {}, _failure, success) {
    sendNativeCmd("share", { message: options.message || "", url: options.url || "" });
    if (typeof success === "function") success(true, "ios.share");
  },
  dismissActionSheet() {},
};

export const AppState = {
  currentState: "active",
  isAvailable: true,
  addEventListener(_type, _fn) {
    return { remove() {} };
  },
};

export const BackHandler = {
  exitApp() {},
  addEventListener(_eventName, _handler) {
    return { remove() {} };
  },
  removeEventListener() {},
};

export const Keyboard = {
  dismiss() {
    sendNativeCmd("dismissKeyboard", {});
  },
  isVisible: () => false,
  metrics: () => null,
  addListener(_event, _fn) {
    return { remove() {} };
  },
  removeAllListeners() {},
};

const linkingUrlListeners = new Set();

export function __exactDispatchOpenURL(url) {
  const payload = { url: String(url || "") };
  for (const fn of linkingUrlListeners) {
    try {
      fn(payload);
    } catch (_e) {}
  }
}

export const Linking = {
  canOpenURL(_url) {
    return Promise.resolve(true);
  },
  openURL(url) {
    sendNativeCmd("openURL", { url: String(url || "") });
    return Promise.resolve();
  },
  openSettings() {
    return Promise.resolve();
  },
  getInitialURL() {
    return Promise.resolve(null);
  },
  addEventListener(type, handler) {
    if (type === "url" && typeof handler === "function") {
      linkingUrlListeners.add(handler);
      return {
        remove() {
          linkingUrlListeners.delete(handler);
        },
      };
    }
    return { remove() {} };
  },
};

export const Share = {
  share(content = {}) {
    sendNativeCmd("share", {
      title: content.title || "",
      message: content.message || "",
      url: content.url || "",
    });
    return Promise.resolve({ action: "sharedAction" });
  },
  sharedAction: "sharedAction",
  dismissedAction: "dismissedAction",
};

export const Vibration = {
  vibrate() {
    sendNativeCmd("vibrate", {});
  },
  cancel() {},
};

export const PushNotificationIOS = {
  addEventListener: () => ({ remove() {} }),
  removeEventListener() {},
  requestPermissions: () => Promise.resolve({ alert: true, badge: true, sound: true }),
  checkPermissions: (cb) => cb && cb({ alert: true, badge: true, sound: true }),
  setApplicationIconBadgeNumber() {},
  getApplicationIconBadgeNumber: (cb) => cb && cb(0),
  presentLocalNotification() {},
  scheduleLocalNotification() {},
  cancelAllLocalNotifications() {},
  getInitialNotification: () => Promise.resolve(null),
  FetchResult: { NewData: "UIBackgroundFetchResultNewData", NoData: "UIBackgroundFetchResultNoData", ResultFailed: "UIBackgroundFetchResultFailed" },
};

export const NativeComponentRegistry = {
  setRuntimeConfigProvider() {},
  get(name) {
    return requireNativeComponent(name);
  },
  getWithFallback_DEPRECATED(name) {
    return requireNativeComponent(name);
  },
};

export const AccessibilityInfo = {
  isBoldTextEnabled: () => Promise.resolve(false),
  isGrayscaleEnabled: () => Promise.resolve(false),
  isInvertColorsEnabled: () => Promise.resolve(false),
  isReduceMotionEnabled: () => Promise.resolve(false),
  isReduceTransparencyEnabled: () => Promise.resolve(false),
  isScreenReaderEnabled: () => Promise.resolve(false),
  prefersCrossFadeTransitions: () => Promise.resolve(false),
  getRecommendedTimeoutMillis: (orig) => Promise.resolve(orig || 0),
  announceForAccessibility() {},
  announceForAccessibilityWithOptions() {},
  setAccessibilityFocus() {},
  addEventListener: () => ({ remove() {} }),
};

export const I18nManager = {
  isRTL: false,
  doLeftAndRightSwapInRTL: true,
  allowRTL() {},
  forceRTL() {},
  swapLeftAndRightInRTL() {},
  getConstants: () => ({ isRTL: false, doLeftAndRightSwapInRTL: true }),
};

export const LayoutAnimation = {
  configureNext(_config, onFinish) {
    if (typeof onFinish === "function") onFinish();
  },
  create: (duration, type, creationProp) => ({ duration, type, creationProp }),
  Types: { spring: "spring", linear: "linear", easeInEaseOut: "easeInEaseOut", easeIn: "easeIn", easeOut: "easeOut", keyboard: "keyboard" },
  Properties: { opacity: "opacity", scaleX: "scaleX", scaleY: "scaleY", scaleXY: "scaleXY" },
  Presets: {
    easeInEaseOut: { duration: 300 },
    linear: { duration: 500 },
    spring: { duration: 700 },
  },
};

export const InteractionManager = {
  runAfterInteractions(task) {
    if (typeof task === "function") task();
    return { then: (fn) => Promise.resolve().then(fn), cancel() {} };
  },
  createInteractionHandle: () => 1,
  clearInteractionHandle() {},
  setDeadline() {},
};

export const DevSettings = {
  addMenuItem() {},
  reload() {},
};

export const ToastAndroid = {
  SHORT: 0,
  LONG: 1,
  TOP: 0,
  BOTTOM: 1,
  CENTER: 2,
  show() {},
  showWithGravity() {},
  showWithGravityAndOffset() {},
};

export const PermissionsAndroid = {
  PERMISSIONS: {},
  RESULTS: { GRANTED: "granted", DENIED: "denied", NEVER_ASK_AGAIN: "never_ask_again" },
  check: () => Promise.resolve(true),
  request: () => Promise.resolve("granted"),
  requestMultiple: () => Promise.resolve({}),
};

export const DeviceEventEmitter = {
  addListener: () => ({ remove() {} }),
  emit() {},
  removeAllListeners() {},
};

export class NativeEventEmitter {
  addListener() {
    return { remove() {} };
  }
  removeAllListeners() {}
}

export const NativeModules = new Proxy(
  {
    SourceCode: { scriptURL: "exact://upstream_rntester_089.ibc" },
    PlatformConstants: Platform.constants,
    SettingsManager: { settings: {} },
  },
  {
    get(target, prop) {
      if (prop in target) return target[prop];
      return { getConstants: () => ({}) };
    },
  }
);

export const UIManager = {
  setLayoutAnimationEnabledExperimental() {},
  getViewManagerConfig: () => ({}),
  hasViewManagerConfig: () => false,
  measure(_node, cb) {
    if (typeof cb === "function") cb(0, 0, 0, 0, 0, 0);
  },
  measureInWindow(_node, cb) {
    if (typeof cb === "function") cb(0, 0, 0, 0);
  },
  dispatchViewManagerCommand() {},
};

export const PanResponder = {
  create(config = {}) {
    return {
      panHandlers: {
        onStartShouldSetResponder: config.onStartShouldSetPanResponder,
        onMoveShouldSetResponder: config.onMoveShouldSetPanResponder,
        onResponderGrant: config.onPanResponderGrant,
        onResponderMove: config.onPanResponderMove,
        onResponderRelease: config.onPanResponderRelease,
        onResponderTerminate: config.onPanResponderTerminate,
      },
    };
  },
};

export const RootTagContext = React.createContext(1);
export const unstable_TextAncestorContext = React.createContext(false);
export function unstable_batchedUpdates(fn, a) {
  return typeof fn === "function" ? fn(a) : undefined;
}
export const LogBox = {
  ignoreLogs() {},
  ignoreAllLogs() {},
};

export function findNodeHandle(node) {
  return node || null;
}


export const TurboModuleRegistry = {
  get: () => null,
  getEnforcing: () => new Proxy({}, { get: () => () => null }),
};

export function codegenNativeCommands() {
  return new Proxy({}, { get: () => () => {} });
}

export const Easing = {
  linear: (t) => t,
  ease: (t) => t * t * (3 - 2 * t),
  quad: (t) => t * t,
  cubic: (t) => t * t * t,
  poly: (n) => (t) => Math.pow(t, n),
  sin: (t) => 1 - Math.cos((t * Math.PI) / 2),
  circle: (t) => 1 - Math.sqrt(Math.max(0, 1 - t * t)),
  exp: (t) => (t <= 0 ? 0 : Math.pow(2, 10 * (t - 1))),
  elastic: (bounciness = 1) => (t) => {
    const p = bounciness * Math.PI;
    return 1 - Math.pow(Math.cos((t * Math.PI) / 2), 3) * Math.cos(t * p);
  },
  back: (s = 1.70158) => (t) => t * t * ((s + 1) * t - s),
  bounce: (t) => {
    if (t < 1 / 2.75) return 7.5625 * t * t;
    if (t < 2 / 2.75) {
      const u = t - 1.5 / 2.75;
      return 7.5625 * u * u + 0.75;
    }
    if (t < 2.5 / 2.75) {
      const u = t - 2.25 / 2.75;
      return 7.5625 * u * u + 0.9375;
    }
    const u = t - 2.625 / 2.75;
    return 7.5625 * u * u + 0.984375;
  },
  bezier: () => (t) => t * t * (3 - 2 * t),
  in: (fn) => fn,
  out: (fn) => (t) => 1 - fn(1 - t),
  inOut: (fn) => (t) => (t < 0.5 ? fn(t * 2) / 2 : 1 - fn((1 - t) * 2) / 2),
  step0: (n) => (n > 0 ? 1 : 0),
  step1: (n) => (n >= 1 ? 1 : 0),
};

