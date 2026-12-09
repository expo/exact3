// Bundles the UNMODIFIED upstream `callstack/react-native-paper` v6 Example app
// (43 Material Design 3 screens + real `@react-navigation` v8 drawer/stack/tabs)
// into a single ESM bundle ready for Exact3's `ibex-compile` -> `.ibc`.

import fs from "node:fs";
import path from "node:path";

const PAPER_REPO = process.env.RN_PAPER_REPO;
if (!PAPER_REPO) {
  console.error("Set RN_PAPER_REPO to a local checkout of react-native-paper.");
  process.exit(1);
}
const PAPER_SRC = path.join(PAPER_REPO, "src");
const PAPER_EXAMPLE_SRC = path.join(PAPER_REPO, "example/src");
const PAPER_EXAMPLE_ASSETS = path.join(PAPER_REPO, "example/assets");
const DEPS_NM = process.env.RN_PAPER_DEPS || path.join(PAPER_REPO, "node_modules");
const HERE = path.dirname(new URL(import.meta.url).pathname);
const LOCAL_NM = path.join(HERE, "node_modules");
const RN_SHIM = path.join(HERE, "src/react-native.js");
const COMM_SHIM = path.join(HERE, "src/rn-community-shims.js");
const OUTFILE = path.join(HERE, "dist/rn_paper.bundle.mjs");

if (!fs.existsSync(path.join(PAPER_EXAMPLE_SRC, "index.tsx"))) {
  console.error(`Missing react-native-paper at ${PAPER_REPO}`);
  process.exit(1);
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

const VIRTUAL_SHIMS = {
  "react-native-safe-area-context": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const SafeAreaProvider = C.SafeAreaProvider;
    export const SafeAreaView = C.SafeAreaView;
    export const SafeAreaInsetsContext = C.SafeAreaInsetsContext;
    export const SafeAreaFrameContext = C.SafeAreaFrameContext;
    export const SafeAreaConsumer = C.SafeAreaConsumer;
    export const initialWindowMetrics = C.initialWindowMetrics;
    export const useSafeAreaInsets = C.useSafeAreaInsets;
    export const useSafeAreaFrame = C.useSafeAreaFrame;
    export default C;
  `,
  "react-native-reanimated": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export default C.ReanimatedDefault;
    export const Easing = C.Easing;
    export const ReduceMotion = C.ReduceMotion;
    export const Extrapolation = C.Extrapolation;
    export const useSharedValue = C.useSharedValue;
    export const useDerivedValue = C.useDerivedValue;
    export const useAnimatedStyle = C.useAnimatedStyle;
    export const useAnimatedReaction = C.useAnimatedReaction;
    export const useAnimatedRef = C.useAnimatedRef;
    export const useReducedMotion = C.useReducedMotion;
    export const isSharedValue = C.isSharedValue;
    export const makeMutable = C.makeMutable;
    export const withTiming = C.withTiming;
    export const withSpring = C.withSpring;
    export const withDelay = C.withDelay;
    export const withRepeat = C.withRepeat;
    export const withSequence = C.withSequence;
    export const cancelAnimation = C.cancelAnimation;
    export const interpolate = C.interpolate;
    export const interpolateColor = C.interpolateColor;
    export const cubicBezier = C.cubicBezier;
    export const linear = C.linear;
    export const measure = C.measure;
    export const runOnJS = C.runOnJS;
    export const runOnUI = C.runOnUI;
  `,
  "react-native-worklets": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const scheduleOnRN = C.scheduleOnRN;
    export const scheduleOnUI = C.scheduleOnUI;
    export const isUIRuntime = C.isUIRuntime;
    export const runOnJS = C.runOnJS;
    export const runOnUI = C.runOnUI;
    export default C;
  `,
  "react-native-drawer-layout": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const Drawer = C.Drawer;
    export const DrawerProgressContext = C.DrawerProgressContext;
    export const useDrawerProgress = C.useDrawerProgress;
    export default C.Drawer;
  `,
  "react-native-gesture-handler": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const GestureHandlerRootView = C.GestureHandlerRootView;
    export const RectButton = C.RectButton;
    export const BorderlessButton = C.BorderlessButton;
    export const BaseButton = C.BaseButton;
    export const PanGestureHandler = C.PanGestureHandler;
    export const TapGestureHandler = C.TapGestureHandler;
    export const GestureDetector = C.GestureDetector;
    export const Gesture = C.Gesture;
    export const State = C.State;
    export const Directions = C.Directions;
    export default C;
  `,
  "react-native-screens": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const enableScreens = C.enableScreens;
    export const enableFreeze = C.enableFreeze;
    export const screensEnabled = C.screensEnabled;
    export const ScreenContainer = C.ScreenContainer;
    export const Screen = C.Screen;
    export const ScreenStack = C.ScreenStack;
    export const ScreenStackItem = C.ScreenStackItem;
    export const ScreenStackHeaderConfig = C.ScreenStackHeaderConfig;
    export const ScreenStackHeaderBackButtonImage = C.ScreenStackHeaderBackButtonImage;
    export const ScreenStackHeaderLeftView = C.ScreenStackHeaderLeftView;
    export const ScreenStackHeaderRightView = C.ScreenStackHeaderRightView;
    export const ScreenStackHeaderCenterView = C.ScreenStackHeaderCenterView;
    export const ScreenStackHeaderTitleView = C.ScreenStackHeaderTitleView;
    export const FullWindowOverlay = C.FullWindowOverlay;
    export const Tabs = C.Tabs;
    export default C;
  `,
  "@react-native-masked-view/masked-view": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export default C.MaskedView;
  `,
  "@react-native-async-storage/async-storage": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export default C.AsyncStorage;
  `,
  "@react-native-vector-icons/material-design-icons": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const MaterialDesignIcons = C.MaterialDesignIcon;
    export default C.MaterialDesignIcon;
  `,
  "@react-navigation/material-symbols": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const MaterialSymbol = C.MaterialDesignIcon;
    export default C.MaterialDesignIcon;
  `,
  "expo-font": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const useFonts = C.useFonts;
    export const isLoaded = () => true;
    export const loadAsync = () => Promise.resolve();
    export default C;
  `,
  "expo-keep-awake": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const useKeepAwake = C.useKeepAwake;
    export default C;
  `,
  "expo-splash-screen": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const preventAutoHideAsync = C.SplashScreen.preventAutoHideAsync;
    export const hideAsync = C.SplashScreen.hideAsync;
    export const hide = C.SplashScreen.hide;
    export default C.SplashScreen;
  `,
  "expo-status-bar": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const StatusBar = C.ExpoStatusBar;
    export default C.ExpoStatusBar;
  `,
  "expo-updates": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const reloadAsync = C.Updates.reloadAsync;
    export const checkForUpdateAsync = C.Updates.checkForUpdateAsync;
    export default C.Updates;
  `,
  "expo-constants": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const ExecutionEnvironment = C.ExecutionEnvironment;
    export default C.ExpoConstants;
  `,
  "expo-crypto": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const randomUUID = C.ExpoCrypto.randomUUID;
    export default C.ExpoCrypto;
  `,
  "react-native-vector-icons/MaterialCommunityIcons": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export default C.MaterialDesignIcon;
  `,
  "@expo/vector-icons/MaterialCommunityIcons": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export default C.MaterialDesignIcon;
  `,
  "@expo/vector-icons": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export const MaterialCommunityIcons = C.MaterialDesignIcon;
    export const MaterialIcons = C.MaterialDesignIcon;
    export const Ionicons = C.MaterialDesignIcon;
    export default C;
  `,
  "react-native-safe-area-view": `
    import * as C from ${JSON.stringify(COMM_SHIM)};
    export default C.SafeAreaView;
  `,
};

const plugin = {
  name: "rn-paper-unmodified",
  setup(build) {
    // 1. Entry alias to unmodified `callstack/react-native-paper/example/src`
    build.onResolve({ filter: /^@rn-paper-example\// }, (args) => {
      const rel = args.path.slice("@rn-paper-example/".length);
      const resolved = resolveWithExt(path.join(PAPER_EXAMPLE_SRC, rel));
      if (!resolved) throw new Error(`Cannot resolve ${args.path}`);
      return { path: resolved };
    });

    // 2. Unmodified `react-native-paper` source directly from repo
    build.onResolve({ filter: /^react-native-paper$/ }, () => ({
      path: path.join(PAPER_SRC, "index.tsx"),
    }));
    build.onResolve({ filter: /^react-native-paper\/package\.json$/ }, () => ({
      path: path.join(PAPER_REPO, "package.json"),
    }));

    // 3. Single shared React 19 instance (with React 19.2+ `Activity` fallback for @react-navigation v8)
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
        module.exports = Object.assign({}, R, { Activity });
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

    // 5. Native-bridge RN community package shims
    for (const pkg of Object.keys(VIRTUAL_SHIMS)) {
      const esc = pkg.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      build.onResolve({ filter: new RegExp(`^${esc}(/.*)?$`) }, () => ({
        path: pkg,
        namespace: "exact-comm-shim",
      }));
    }
    build.onLoad({ filter: /.*/, namespace: "exact-comm-shim" }, (args) => ({
      contents: VIRTUAL_SHIMS[args.path] || "export default {};",
      loader: "js",
    }));

    // 6. Use @react-navigation/native-stack pure-JS NativeStackView (renders custom Appbar.Header + active screen directly!)
    build.onResolve({ filter: /\/views\/NativeStackView(\.js)?$/ }, (args) => {
      if (args.importer && args.importer.includes("@react-navigation/native-stack")) {
        const jsPath = path.join(
          DEPS_NM,
          "@react-navigation/native-stack/lib/module/views/NativeStackView.js"
        );
        if (fs.existsSync(jsPath)) return { path: jsPath };
      }
      return undefined;
    });

    // 7. Resolve pure-JS upstream npm deps from `/private/tmp/rn-paper-deps/node_modules`
    build.onResolve(
      {
        filter:
          /^(@react-navigation\/|@callstack\/|color$|fast-deep-equal$|use-latest-callback$|escape-string-regexp$|query-string$|nanoid|react-is$|use-sync-external-store|warn-once$|filter-obj$|split-on-first$|decode-uri-component$|strict-uri-encode$)/,
      },
      (args) => {
        try {
          const resolved = Bun.resolveSync(args.path, DEPS_NM);
          return { path: resolved };
        } catch (_e) {
          return undefined;
        }
      }
    );

    // 8. Assets (images & fonts) from unmodified `example/assets/`
    build.onResolve({ filter: /\.(png|jpe?g|gif|webp)$/i }, (args) => {
      const full = path.resolve(path.dirname(args.importer), args.path);
      const rel = path.relative(PAPER_EXAMPLE_ASSETS, full);
      return { path: rel, namespace: "paper-asset" };
    });
    build.onLoad({ filter: /.*/, namespace: "paper-asset" }, (args) => {
      const uri = `assets/${args.path.replace(/\\/g, "/")}`;
      return {
        contents: `module.exports = { uri: ${JSON.stringify(uri)} };`,
        loader: "js",
      };
    });
    build.onResolve({ filter: /\.(ttf|otf|woff2?)$/i }, (args) => ({
      path: args.path,
      namespace: "paper-font",
    }));
    build.onLoad({ filter: /.*/, namespace: "paper-font" }, () => ({
      contents: "module.exports = 1;",
      loader: "js",
    }));

    // 9. Relative imports inside `/private/tmp/rn-paper` honoring `.ios.ts`/`.native.ts`
    build.onResolve({ filter: /^\./ }, (args) => {
      if (!args.importer || !args.importer.startsWith(PAPER_REPO)) {
        return undefined;
      }
      const target = path.resolve(path.dirname(args.importer), args.path);
      const resolved = resolveWithExt(target);
      if (resolved) return { path: resolved };
      return undefined;
    });
  },
};

const result = await Bun.build({
  entrypoints: [path.join(HERE, "src/rn_paper_entry.js")],
  outdir: path.join(HERE, "dist"),
  naming: "rn_paper.bundle.mjs",
  target: "browser",
  format: "esm",
  minify: true,
  define: {
    "process.env.NODE_ENV": '"production"',
    __DEV__: "false",
  },
  plugins: [plugin],
});

if (!result.success) {
  console.error("Build failed:");
  for (const log of result.logs) {
    console.error(log);
  }
  process.exit(1);
}

const stat = fs.statSync(OUTFILE);
console.log(`Built UNMODIFIED react-native-paper Example -> ${OUTFILE} (${(stat.size / 1024).toFixed(1)} KB)`);
