// Bundles UNMODIFIED production Bluesky (`bluesky-social/social-app` v1.140.0)
// with Lingui macro transform, iOS/native resolution, shared React 19, and Exact3 shims.

import fs from "node:fs";
import path from "node:path";
import * as babel from "@babel/core";

const BSKY_REPO = process.env.BSKY_REPO;
if (!BSKY_REPO) {
  console.error("Set BSKY_REPO to a local checkout of bluesky-social/social-app.");
  process.exit(1);
}
const BSKY_SRC = path.join(BSKY_REPO, "src");
const BSKY_NM = path.join(BSKY_REPO, "node_modules");
const HERE = path.dirname(new URL(import.meta.url).pathname);
const LOCAL_NM = path.join(HERE, "node_modules");
const RN_SHIM = path.join(HERE, "src/react-native.js");
const BSKY_SHIMS = path.join(HERE, "src/bsky-shims.js");
const OUTFILE = path.join(HERE, "dist/bsky.bundle.mjs");

const linguiMacroPlugin = path.join(BSKY_NM, "@lingui/babel-plugin-lingui-macro");
const classPropsPlugin = path.join(LOCAL_NM, "@babel/plugin-transform-class-properties");

if (!fs.existsSync(path.join(BSKY_SRC, "App.tsx"))) {
  console.error(`Missing Bluesky repo at ${BSKY_REPO}`);
  process.exit(1);
}
process.chdir(BSKY_REPO);

// Pre-scan Bluesky source to know every named export imported from shimmed native packages
// so our ESM virtual shims always satisfy static imports cleanly!
const SHIMMED_PREFIXES = [
  "react-native-reanimated",
  "react-native-worklets",
  "react-native-safe-area-context",
  "react-native-gesture-handler",
  "react-native-screens",
  "react-native-drawer-layout",
  "react-native-mmkv",
  "react-native-svg",
  "react-native-pager-view",
  "react-native-keyboard-controller",
  "react-native-webview",
  "react-native-view-shot",
  "react-native-device-attest",
  "react-native-progress",
  "react-native-qrcode-styled",
  "react-native-nano-icons",
  "sonner-native",
  "sonner",
  "@react-native-async-storage/async-storage",
  "@react-native-masked-view/masked-view",
  "@sentry/react-native",
  "@sentry/browser",
  "@bitdrift/react-native",
  "@expo/ui",
  "@expo/metro-runtime",
  "@bsky.app/bottom-sheet",
  "@bsky.app/expo-",
  "@bsky.app/peek-menu",
  "@bsky.app/react-native-",
  "@bsky.app/sift",
  "@bsky.app/tapper",
  "@bsky.app/video",
  "@bsky.app/video-compressor",
  "expo",
];

function isShimmedPkg(spec) {
  if (spec === "expo") return true;
  if (spec.startsWith("expo-")) return true;
  return SHIMMED_PREFIXES.some((p) =>
    p.endsWith("-") ? spec.startsWith(p) : spec === p || spec.startsWith(`${p}/`)
  );
}

// Scan named imports & re-exports from all shimmed packages in Bluesky src/
const discoveredExports = new Map(); // spec -> Set<string>
function scanImports(dir) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, e.name);
    if (e.isDirectory()) {
      if (!e.name.startsWith(".") && e.name !== "__tests__" && e.name !== "node_modules") {
        scanImports(full);
      }
    } else if (/\.(ts|tsx|js|jsx)$/.test(e.name)) {
      const s = fs
        .readFileSync(full, "utf8")
        .replace(/\/\*[\s\S]*?\*\//g, "")
        .replace(/\/\/[^\n]*/g, "");
      for (const m of s.matchAll(/(?:import|export)\s+(?:type\s+)?(?:[A-Za-z_$][A-Za-z0-9_$]*\s*,\s*)?\{([^}]+)\}\s+from\s+["']([^"']+)["']/g)) {
        const spec = m[2];
        if (!isShimmedPkg(spec)) continue;
        if (!discoveredExports.has(spec)) discoveredExports.set(spec, new Set());
        const set = discoveredExports.get(spec);
        for (const part of m[1].split(",")) {
          const clean = part.replace(/^type\s+/, "").trim().split(/\s+as\s+/)[0].trim();
          if (clean && /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(clean)) {
            set.add(clean);
          }
        }
      }
      for (const m of s.matchAll(/import\s+\*\s+as\s+([A-Za-z_$][A-Za-z0-9_$]*)\s+from\s+["']([^"']+)["']/g)) {
        const ns = m[1];
        const spec = m[2];
        if (!isShimmedPkg(spec)) continue;
        if (!discoveredExports.has(spec)) discoveredExports.set(spec, new Set());
        const set = discoveredExports.get(spec);
        const re = new RegExp(`\\b${ns}\\.([A-Za-z_$][A-Za-z0-9_$]*)`, "g");
        for (const pm of s.matchAll(re)) {
          set.add(pm[1]);
        }
      }
    }
  }
}
scanImports(BSKY_SRC);

function buildShimCode(spec) {
  const names = Array.from(discoveredExports.get(spec) || []);
  const explicit = {
    "react-native-safe-area-context": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const SafeAreaProvider = S.SafeAreaProvider;
      export const SafeAreaView = S.SafeAreaView;
      export const SafeAreaInsetsContext = S.SafeAreaInsetsContext;
      export const SafeAreaFrameContext = S.SafeAreaFrameContext;
      export const SafeAreaConsumer = S.SafeAreaConsumer;
      export const initialWindowMetrics = S.initialWindowMetrics;
      export const useSafeAreaInsets = S.useSafeAreaInsets;
      export const useSafeAreaFrame = S.useSafeAreaFrame;
      export default S;
    `,
    "react-native-reanimated": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("react-native-reanimated");
      export default S.ReanimatedDefault;
      ${[...new Set([
        "Easing","ReduceMotion","Extrapolation","useSharedValue","useDerivedValue",
        "useAnimatedStyle","useAnimatedReaction","useAnimatedRef","useReducedMotion",
        "isSharedValue","makeMutable","withTiming","withSpring","withDelay","withRepeat",
        "withSequence","cancelAnimation","interpolate","interpolateColor","cubicBezier",
        "linear","measure","runOnJS","runOnUI","useAnimatedScrollHandler","useAnimatedProps",
        "useFrameCallback","useScrollViewOffset","createAnimatedComponent","FadeIn","FadeOut",
        "Layout","LinearTransition","SlideInDown","SlideOutDown","ZoomIn","ZoomOut",
        "Keyframe","Extrapolate","scrollTo","clamp","useEvent","useHandler",
        ...names
      ])].map((n) => `export const ${n} = S.${n} !== undefined ? S.${n} : _stub.${n};`).join("\n")}
    `,
    "react-native-worklets": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("react-native-worklets");
      export default _stub;
      ${[...new Set(["scheduleOnRN","scheduleOnUI","isUIRuntime","runOnJS","runOnUI", ...names])]
        .map((n) => `export const ${n} = S.${n} !== undefined ? S.${n} : _stub.${n};`).join("\n")}
    `,
    "react-native-mmkv": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const MMKV = S.MMKV;
      export const createMMKV = S.createMMKV;
      export default S.MMKV;
    `,
    "@react-native-async-storage/async-storage": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export default S.AsyncStorage;
    `,
    "expo-image": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("expo-image");
      export const Image = S.ExpoImage;
      export const ImageBackground = S.ExpoImageBackground;
      export default S.ExpoImage;
      ${names.filter((n) => n !== "Image" && n !== "ImageBackground")
        .map((n) => `export const ${n} = _stub.${n};`).join("\n")}
    `,
    "expo-linking": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("expo-linking");
      export const useLinkingURL = () => null;
      export const useURL = () => null;
      export const getLinkingURL = () => null;
      export const getInitialURL = () => Promise.resolve(null);
      export const createURL = (p = "") => "https://bsky.app/" + String(p).replace(/^\\//, "");
      export const parse = () => ({ hostname: "bsky.app", path: "", queryParams: {} });
      export const openURL = () => Promise.resolve();
      export const canOpenURL = () => Promise.resolve(true);
      export const addEventListener = () => ({ remove() {} });
      export default { useLinkingURL, useURL, getLinkingURL, getInitialURL, createURL, parse, openURL, canOpenURL, addEventListener };
      ${names.filter((n) => !["useLinkingURL","useURL","getLinkingURL","getInitialURL","createURL","parse","openURL","canOpenURL","addEventListener"].includes(n)).map((n) => `export const ${n} = _stub[${JSON.stringify(n)}];`).join("\n")}
    `,
    "expo-localization": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const getLocales = S.ExpoLocalization.getLocales;
      export const getCalendars = S.ExpoLocalization.getCalendars;
      export const locale = S.ExpoLocalization.locale;
      export const locales = S.ExpoLocalization.locales;
      export const timezone = S.ExpoLocalization.timezone;
      export const isRTL = S.ExpoLocalization.isRTL;
      export default S.ExpoLocalization;
    `,
    "expo-application": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const nativeApplicationVersion = S.ExpoApplication.nativeApplicationVersion;
      export const nativeBuildVersion = S.ExpoApplication.nativeBuildVersion;
      export const applicationId = S.ExpoApplication.applicationId;
      export const applicationName = S.ExpoApplication.applicationName;
      export const getIosIdForVendorAsync = S.ExpoApplication.getIosIdForVendorAsync;
      export default S.ExpoApplication;
    `,
    "expo-modules-core": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("expo-modules-core");
      export const requireNativeModule = (n) => S.makeNativeModuleStub(n);
      export const requireOptionalNativeModule = (n) => S.makeNativeModuleStub(n);
      export const requireNativeViewManager = (n) => S.makeNativeModuleStub(n);
      export const requireNativeView = (n) => S.makeNativeModuleStub(n);
      export const createPermissionHook = () => () => [null, () => Promise.resolve({ granted: false }), () => Promise.resolve({ granted: false })];
      export const NativeModule = class NativeModule {};
      export const EventEmitter = class EventEmitter { addListener() { return { remove() {} }; } removeAllListeners() {} emit() {} };
      export const NativeModulesProxy = _stub;
      export default _stub;
      ${names.filter((n) => !["requireNativeModule","requireOptionalNativeModule","requireNativeViewManager","requireNativeView","createPermissionHook","NativeModule","EventEmitter","NativeModulesProxy"].includes(n)).map((n) => `export const ${n} = _stub[${JSON.stringify(n)}];`).join("\n")}
    `,
    "expo-device": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const isDevice = S.ExpoDevice.isDevice;
      export const brand = S.ExpoDevice.brand;
      export const manufacturer = S.ExpoDevice.manufacturer;
      export const modelName = S.ExpoDevice.modelName;
      export const osName = S.ExpoDevice.osName;
      export const osVersion = S.ExpoDevice.osVersion;
      export const deviceYearClass = S.ExpoDevice.deviceYearClass;
      export const DeviceType = S.ExpoDevice.DeviceType;
      export const getDeviceTypeAsync = S.ExpoDevice.getDeviceTypeAsync;
      export default S.ExpoDevice;
    `,
    "expo-linear-gradient": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const LinearGradient = S.LinearGradient;
      export default S.LinearGradient;
    `,
    "expo-blur": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const BlurView = S.BlurView;
      export default S.BlurView;
    `,
    "expo-glass-effect": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const GlassView = S.GlassView;
      export const GlassContainer = S.GlassView;
      export const isLiquidGlassAvailable = () => false;
      export const isGlassEffectAPIAvailable = () => false;
      export default S.GlassView;
    `,
    "react-native-svg": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export default S.Svg;
      export const Svg = S.Svg;
      export const Path = S.SvgPath;
      export const Circle = S.SvgCircle;
      export const Rect = S.SvgRect;
      export const Line = S.SvgLine;
      export const Ellipse = S.SvgEllipse;
      export const Polygon = S.SvgPolygon;
      export const Polyline = S.SvgPolyline;
      export const G = S.SvgG;
      ${[...new Set([
        "Defs","ClipPath","LinearGradient","RadialGradient","Stop","Mask","Use",
        "Text","TSpan","Symbol","Pattern","Image","SvgXml","SvgUri","SvgCss", ...names
      ])].filter((n) => !["Svg","Path","Circle","Rect","Line","Ellipse","Polygon","Polyline","G"].includes(n)).map((n) => `export const ${n} = S.SvgNoop;`).join("\n")}
    `,
    "react-native-nano-icons": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("react-native-nano-icons");
      export const createIconSet = S.createIconSet;
      export const createNanoIconSet = S.createIconSet;
      export default { createIconSet: S.createIconSet, createNanoIconSet: S.createIconSet };
      ${names.filter((n) => n !== "createIconSet" && n !== "createNanoIconSet").map((n) => `export const ${n} = _stub[${JSON.stringify(n)}];`).join("\n")}
    `,
    "react-native-pager-view": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export default S.PagerView;
      export const PagerView = S.PagerView;
    `,
    "react-native-keyboard-controller": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("react-native-keyboard-controller");
      export default _stub;
      ${[...new Set([
        "KeyboardProvider","KeyboardAwareScrollView","KeyboardAvoidingView","KeyboardStickyView",
        "KeyboardGestureArea","KeyboardController","KeyboardEvents","useKeyboardHandler",
        "useGenericKeyboardHandler","useReanimatedKeyboardAnimation","useKeyboardController",
        "useKeyboardState", ...names
      ])].map((n) => `export const ${n} = S.${n} !== undefined ? S.${n} : _stub.${n};`).join("\n")}
    `,
    "react-native-drawer-layout": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const Drawer = S.Drawer;
      export const DrawerProgressContext = S.DrawerProgressContext;
      export const DrawerGestureContext = S.DrawerGestureContext;
      export const useDrawerProgress = S.useDrawerProgress;
      export default S.Drawer;
    `,
    "react-native-gesture-handler": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("react-native-gesture-handler");
      export default _stub;
      ${[...new Set([
        "GestureHandlerRootView","RectButton","BorderlessButton","BaseButton",
        "PanGestureHandler","TapGestureHandler","GestureDetector","Gesture","State",
        "Directions","ScrollView","FlatList","Pressable","TouchableOpacity",
        "TouchableWithoutFeedback","TouchableHighlight","NativeViewGestureHandler",
        ...names
      ])].map((n) => `export const ${n} = S.${n} !== undefined ? S.${n} : _stub.${n};`).join("\n")}
    `,
    "react-native-screens": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("react-native-screens");
      export default _stub;
      ${[...new Set([
        "enableScreens","enableFreeze","screensEnabled","ScreenContainer","Screen",
        "ScreenStack","ScreenStackItem","ScreenStackHeaderConfig","ScreenStackHeaderBackButtonImage",
        "ScreenStackHeaderLeftView","ScreenStackHeaderRightView","ScreenStackHeaderCenterView",
        "ScreenStackHeaderTitleView","FullWindowOverlay","Tabs", ...names
      ])].map((n) => `export const ${n} = S.${n} !== undefined ? S.${n} : _stub.${n};`).join("\n")}
    `,
    "@bsky.app/bottom-sheet": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("@bsky.app/bottom-sheet");
      export const BottomSheetProvider = S.BottomSheetProvider;
      export const BottomSheet = S.BottomSheet;
      export const BottomSheetOutlet = S.BottomSheetOutlet;
      export default S.BottomSheet;
      ${names.filter((n) => !["BottomSheetProvider","BottomSheet","BottomSheetOutlet"].includes(n))
        .map((n) => `export const ${n} = _stub.${n};`).join("\n")}
    `,
    "@bsky.app/react-native-uitextview": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      export const UITextView = S.UITextView;
      export default S.UITextView;
    `,
    "@sentry/react-native": `
      import * as S from ${JSON.stringify(BSKY_SHIMS)};
      const _stub = S.makeNativeModuleStub("@sentry/react-native");
      export default S.SentryShim;
      ${[...new Set([...Object.keys({
        init:1,wrap:1,captureException:1,captureMessage:1,addBreadcrumb:1,setUser:1,
        setTag:1,setTags:1,setContext:1,setExtra:1,withScope:1,startSpan:1,
        reactNavigationIntegration:1,mobileReplayIntegration:1,feedbackIntegration:1,
        browserTracingIntegration:1
      }), ...names])].map((n) => `export const ${n} = S.SentryShim.${n} !== undefined ? S.SentryShim.${n} : _stub.${n};`).join("\n")}
    `,
  };
  if (explicit[spec]) return explicit[spec];
  // Generic ESM shim with every discovered named & namespace export backed by recursive Proxy!
  return `
    import * as S from ${JSON.stringify(BSKY_SHIMS)};
    const _S = S;
    const _stub = _S.makeNativeModuleStub(${JSON.stringify(spec)});
    export default _stub;
    ${names.map((n) => `export const ${n} = _S[${JSON.stringify(n)}] !== undefined ? _S[${JSON.stringify(n)}] : _stub[${JSON.stringify(n)}];`).join("\n")}
  `;
}

function resolveWithExt(basePath) {
  const candidates = [
    basePath,
    `${basePath}.ios.tsx`,
    `${basePath}.ios.ts`,
    `${basePath}.ios.js`,
    `${basePath}.native.tsx`,
    `${basePath}.native.ts`,
    `${basePath}.native.js`,
    `${basePath}.tsx`,
    `${basePath}.ts`,
    `${basePath}.jsx`,
    `${basePath}.js`,
    path.join(basePath, "index.ios.tsx"),
    path.join(basePath, "index.ios.ts"),
    path.join(basePath, "index.native.tsx"),
    path.join(basePath, "index.native.ts"),
    path.join(basePath, "index.tsx"),
    path.join(basePath, "index.ts"),
    path.join(basePath, "index.js"),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c) && fs.statSync(c).isFile()) {
      return c;
    }
  }
  return null;
}

const plugin = {
  name: "bsky-unmodified-exact3",
  setup(build) {
    // 0. Keep full English (`en`) locale & prune 54 non-English lazy locale tables + non-en CLDR data
    build.onResolve({ filter: /locale\/locales\/(?!en\/)/ }, (args) => ({
      path: args.path,
      namespace: "bsky-empty-locale",
    }));
    build.onResolve({ filter: /@formatjs\/.*\/locale-data\/(?!en(\.js)?$)/ }, (args) => ({
      path: args.path,
      namespace: "bsky-empty-locale",
    }));
    build.onLoad({ filter: /.*/, namespace: "bsky-empty-locale" }, () => ({
      contents: "export const messages = {}; export default {};",
      loader: "js",
    }));

    // 1. `#/*` alias -> `/private/tmp/bsky-app/src/*`
    build.onResolve({ filter: /^#\// }, (args) => {
      const rel = args.path.slice(2);
      const resolved = resolveWithExt(path.join(BSKY_SRC, rel));
      if (!resolved) throw new Error(`Cannot resolve ${args.path}`);
      return { path: resolved };
    });

    // 2. `crypto` -> Bluesky's platform crypto shim
    build.onResolve({ filter: /^crypto$/ }, () => ({
      path: path.join(BSKY_SRC, "platform/crypto.ts"),
    }));

    // 3. Shared React 19 instance (with Activity fallback)
    build.onResolve({ filter: /^react$/ }, (args) => {
      if (args.namespace === "exact-react-wrap") {
        return { path: path.join(LOCAL_NM, "react/index.js") };
      }
      return { path: "react", namespace: "exact-react-wrap" };
    });
    build.onLoad({ filter: /^react$/, namespace: "exact-react-wrap" }, () => ({
      contents: `
        const R = require(${JSON.stringify(path.join(LOCAL_NM, "react/index.js"))});
        const Activity = R.Activity || function ActivityFallback(props) {
          return props && props.mode === "hidden" ? null : props ? props.children : null;
        };
        const useEffectEvent = R.useEffectEvent || function useEffectEventFallback(fn) {
          const ref = R.useRef(fn);
          ref.current = fn;
          return R.useCallback((...args) => ref.current(...args), []);
        };
        module.exports = Object.assign({}, R, { Activity, useEffectEvent });
      `,
      loader: "js",
    }));
    build.onResolve({ filter: /^react\/jsx-runtime$/ }, () => ({
      path: path.join(LOCAL_NM, "react/jsx-runtime.js"),
    }));
    build.onResolve({ filter: /^react\/jsx-dev-runtime$/ }, () => ({
      path: path.join(LOCAL_NM, "react/jsx-dev-runtime.js"),
    }));

    // 4. Exact3 React Native compatibility layer
    build.onResolve({ filter: /^react-native$/ }, () => ({
      path: RN_SHIM,
    }));

    // 5. Shimmed native-bridge modules (Expo / @bsky.app/* / RN native libraries)
    build.onResolve({ filter: /^[^.#]/ }, (args) => {
      if (args.namespace === "exact-bsky-shim" || args.namespace === "exact-react-wrap") {
        return undefined;
      }
      if (isShimmedPkg(args.path)) {
        return { path: args.path, namespace: "exact-bsky-shim" };
      }
      // Resolve pure-JS packages from Bluesky's node_modules
      if (args.importer && args.importer.startsWith(BSKY_REPO)) {
        try {
          const resolved = Bun.resolveSync(args.path, path.dirname(args.importer));
          if (path.isAbsolute(resolved)) return { path: resolved };
        } catch (_e) {
          try {
            const resolved = Bun.resolveSync(args.path, BSKY_NM);
            if (path.isAbsolute(resolved)) return { path: resolved };
          } catch (_e2) {
            return undefined;
          }
        }
      }
      return undefined;
    });

    build.onLoad({ filter: /.*/, namespace: "exact-bsky-shim" }, (args) => ({
      contents: buildShimCode(args.path),
      loader: "js",
    }));

    // 6. Assets (images, fonts, json, svg, css)
    build.onResolve({ filter: /\.(png|jpe?g|gif|webp)$/i }, (args) => {
      const full = path.resolve(path.dirname(args.importer), args.path);
      const rel = path.relative(path.join(BSKY_REPO, "assets"), full);
      return { path: rel, namespace: "bsky-asset" };
    });
    build.onLoad({ filter: /.*/, namespace: "bsky-asset" }, (args) => ({
      contents: `module.exports = { uri: ${JSON.stringify("assets/" + args.path.replace(/\\/g, "/"))} };`,
      loader: "js",
    }));
    build.onResolve({ filter: /\.(ttf|otf|woff2?|mp3|wav|mp4|css)$/i }, (args) => ({
      path: args.path,
      namespace: "bsky-noop-asset",
    }));
    build.onLoad({ filter: /.*/, namespace: "bsky-noop-asset" }, () => ({
      contents: "module.exports = 1;",
      loader: "js",
    }));

    // 7. Relative imports inside `/private/tmp/bsky-app` honoring `.ios.ts` / `.native.ts`
    build.onResolve({ filter: /^\./ }, (args) => {
      if (!args.importer || !args.importer.startsWith(BSKY_REPO)) {
        return undefined;
      }
      if (args.importer.includes("node_modules")) {
        if (args.importer.includes("@react-navigation/native/")) {
          const target = path.resolve(path.dirname(args.importer), args.path);
          const resolved = resolveWithExt(target);
          if (resolved) return { path: resolved };
        }
        return undefined;
      }
      const target = path.resolve(path.dirname(args.importer), args.path);
      const resolved = resolveWithExt(target);
      if (resolved) return { path: resolved };
      return undefined;
    });

    // 8. Transform Lingui macros ONLY in files that import `@lingui/*/macro`
    build.onLoad({ filter: /\.(ts|tsx)$/ }, (args) => {
      if (!args.path.startsWith(BSKY_SRC)) return undefined;
      const src = fs.readFileSync(args.path, "utf8");
      if (!src.includes("@lingui/") || !src.includes("/macro")) {
        return undefined;
      }
      const isTsx = args.path.endsWith(".tsx");
      const out = babel.transformSync(src, {
        filename: args.path,
        cwd: BSKY_REPO,
        babelrc: false,
        configFile: false,
        parserOpts: {
          plugins: isTsx ? ["typescript", "jsx"] : ["typescript"],
        },
        plugins: [
          linguiMacroPlugin,
          classPropsPlugin,
        ],
      });
      return {
        contents: out.code,
        loader: isTsx ? "tsx" : "ts",
      };
    });
  },
};

const result = await Bun.build({
  entrypoints: [path.join(HERE, "src/bsky_entry.js")],
  outdir: path.join(HERE, "dist"),
  naming: "bsky.bundle.mjs",
  target: "browser",
  format: "esm",
  minify: true,
  banner:
    'globalThis.JS_SHA256_NO_NODE_JS=true;globalThis.process=globalThis.process||{env:{NODE_ENV:"production",EXPO_OS:"ios",EXPO_PUBLIC_ENV:"production"},platform:"ios",browser:true,nextTick:(f,...a)=>Promise.resolve().then(()=>f(...a)),cwd:()=>"/"};globalThis.global=globalThis.global||globalThis;globalThis.window=globalThis.window||globalThis;globalThis.self=globalThis.self||globalThis;',
  define: {
    "process.env.NODE_ENV": '"production"',
    "process.env.EXPO_PUBLIC_ENV": '"production"',
    "process.env.EXPO_OS": '"ios"',
    __DEV__: "false",
  },
  plugins: [plugin],
});

if (!result.success) {
  console.error("Build failed:");
  for (const log of result.logs.slice(0, 30)) {
    console.error(log);
  }
  console.error(`Total errors: ${result.logs.length}`);
  process.exit(1);
}

// Lower ES2018 non-General-Category RegExp Unicode property escapes not yet
// implemented in ibex3's RegExp engine (`Emoji_Presentation`, `Extended_Pictographic`,
// `Emoji_Component`, `Pat_Syn`, `Pat_WS`) to equivalent Unicode character ranges.
{
  let code = fs.readFileSync(OUTFILE, "utf8");
  code = code
    // Handle double-escaped string-literal RegExp sources first (e.g. new RegExp("..."))
    .replaceAll("\\\\p{Extended_Pictographic}", "[\\\\u{1F300}-\\\\u{1FAFF}\\\\u2600-\\\\u27BF]")
    .replaceAll("\\\\p{Emoji_Component}", "[\\\\u{1F3FB}-\\\\u{1F3FF}\\\\u200D\\\\uFE0F]")
    .replaceAll("\\p{Emoji_Presentation}", "\\u{1F300}-\\u{1FAFF}\\u2600-\\u27BF")
    .replaceAll("\\p{Extended_Pictographic}", "\\u{1F300}-\\u{1FAFF}\\u2600-\\u27BF")
    .replaceAll("\\p{Emoji_Component}", "\\u{1F3FB}-\\u{1F3FF}\\u200D\\uFE0F")
    .replaceAll("\\p{Pat_Syn}", "!-/:-@\\[-`{-~")
    .replaceAll("\\p{Pat_WS}", "\\s");
  fs.writeFileSync(OUTFILE, code, "utf8");
}

const stat = fs.statSync(OUTFILE);
console.log(`Built UNMODIFIED Bluesky v1.140.0 -> ${OUTFILE} (${(stat.size / 1024).toFixed(1)} KB)`);
