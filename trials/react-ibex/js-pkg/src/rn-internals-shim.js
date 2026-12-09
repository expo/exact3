// Shims for internal `react-native/*` private/test-library subpaths
// imported directly by upstream `packages/rn-tester`.

import React from "react";
import * as RN from "./react-native.js";

export const ReactNativeFeatureFlags = new Proxy(
  {
    shouldEmitW3CPointerEvents: () => false,
    shouldPressibilityUseW3CPointerEventsForHover: () => false,
    enableAccessToHostTreeInFabric: () => false,
  },
  {
    get(target, prop) {
      if (prop in target) return target[prop];
      if (typeof prop === "string") return () => false;
      return undefined;
    },
  }
);

export const NativeComponentRegistry = RN.NativeComponentRegistry;

export function openURLInBrowser(url) {
  return RN.Linking.openURL(url);
}

export function infoLog(...args) {
  if (typeof __exact_log === "function") {
    __exact_log(args.map(String).join(" "));
  }
}

export function nativeImageSource(spec) {
  return spec || { uri: "" };
}

export const TextAncestor = React.createContext(false);

export const JSEventLoopWatchdog = {
  install() {},
  addHandler() {},
};

export function UnimplementedView(props) {
  return React.createElement(
    RN.View,
    { style: [{ padding: 8, backgroundColor: "#fee2e2", borderRadius: 6 }, props.style] },
    React.createElement(RN.Text, { style: { fontSize: 12, color: "#991b1b" } }, "UnimplementedView")
  );
}

export const EnumInt = { A: 23, B: 42 };
export const EnumNone = {};

export const NativeSampleTurboModule = {
  getConstants: () => ({ const1: true, const2: 375, const3: "something" }),
  voidFunc() {},
  getBool: (arg) => Boolean(arg),
  getEnum: (arg) => arg,
  getNumber: (arg) => Number(arg),
  getString: (arg) => String(arg),
  getArray: (arg) => arg,
  getObject: (arg) => arg,
  getRootTag: (arg) => arg,
  getValue: (x, y, z) => ({ x, y, z }),
  getValueWithCallback: (cb) => cb && cb("value from callback!"),
  getValueWithPromise: (error) =>
    error ? Promise.reject(new Error("Intentional rejection")) : Promise.resolve("result!"),
  onPress: () => ({ remove() {} }),
};

export const NewAppScreen = {
  Colors: {
    primary: "#1292B4",
    white: "#FFF",
    lighter: "#F3F3F3",
    light: "#DAE1E7",
    dark: "#444",
    darker: "#222",
    black: "#000",
  },
  NewAppScreen: () =>
    React.createElement(
      RN.View,
      { style: { padding: 20, backgroundColor: "#1292B4", borderRadius: 10 } },
      React.createElement(
        RN.Text,
        { style: { fontSize: 20, fontWeight: "700", color: "#FFFFFF" } },
        "Welcome to React Native 0.89 on Exact3"
      )
    ),
  Header: () =>
    React.createElement(
      RN.View,
      { style: { padding: 20, backgroundColor: "#1292B4", borderRadius: 8 } },
      React.createElement(
        RN.Text,
        { style: { fontSize: 22, fontWeight: "700", color: "#FFFFFF" } },
        "Welcome to React Native"
      )
    ),
  LearnMoreLinks: () =>
    React.createElement(
      RN.View,
      { style: { padding: 12 } },
      React.createElement(RN.Text, { style: { fontSize: 14, color: "#334155" } }, "Learn More Links")
    ),
  ReloadInstructions: () =>
    React.createElement(RN.Text, { style: { fontSize: 13 } }, "Press Cmd+R to reload"),
  DebugInstructions: () =>
    React.createElement(RN.Text, { style: { fontSize: 13 } }, "Press Cmd+D for dev menu"),
  HermesBadge: () =>
    React.createElement(RN.Text, { style: { fontSize: 12, color: "#005DFF" } }, "Engine: ibex3"),
};

export const SampleNativeComponent = RN.requireNativeComponent("SampleNativeComponent");
export const SampleNativeComponentCommands = {
  changeBackgroundColor() {},
};
export const NativeSampleModule = {
  reverseString: (s) => String(s).split("").reverse().join(""),
};

export const OSSLibraryExample = {
  title: "OSS Library Example",
  description: "Stub for @react-native/oss-library-example",
  examples: [
    {
      title: "OSS Library Example",
      render: () => React.createElement(RN.Text, null, "OSS Library Example (stub)"),
    },
  ],
};

export class Performance {
  now() {
    return globalThis.performance ? globalThis.performance.now() : Date.now();
  }
  mark() {}
  measure() {}
  getEntries() {
    return [];
  }
  getEntriesByName() {
    return [];
  }
  getEntriesByType() {
    return [];
  }
}

export class PerformanceObserver {
  static supportedEntryTypes = [];
  constructor(_cb) {}
  observe() {}
  disconnect() {}
  takeRecords() {
    return [];
  }
}

export class StubEventEmitter {
  constructor() {
    this._listeners = new Map();
  }
  addListener(eventType, listener) {
    if (!this._listeners.has(eventType)) this._listeners.set(eventType, new Set());
    this._listeners.get(eventType).add(listener);
    return {
      remove: () => this._listeners.get(eventType)?.delete(listener),
    };
  }
  emit(eventType, ...args) {
    const set = this._listeners.get(eventType);
    if (set) for (const fn of set) fn(...args);
  }
  removeAllListeners(eventType) {
    if (eventType) this._listeners.delete(eventType);
    else this._listeners.clear();
  }
}

export function getDevServer() {
  return {
    url: "http://localhost:8081/",
    fullBundleUrl: null,
    bundleLoadedFromServer: false,
  };
}

// RN 0.89 `react-native/unstable-internals-do-not-use` & `react-private-interface`
export const UnstableInternals = {
  ReactNativeFeatureFlags,
  NativeComponentRegistry,
  openURLInBrowser,
  infoLog,
  nativeImageSource,
  TextAncestor,
  JSEventLoopWatchdog,
  UnimplementedView,
  NativeSampleTurboModule,
  EventEmitter: StubEventEmitter,
  Performance,
  PerformanceObserver,
};

export default {
  ...UnstableInternals,
  ...NewAppScreen,
  EnumInt,
  EnumNone,
  SampleNativeComponent,
  SampleNativeComponentCommands,
  NativeSampleModule,
  OSSLibraryExample,
  NewAppScreen,
  StubEventEmitter,
};
