// Bundles upstream `packages/rn-tester`
// with Flow type stripping, class-properties lowering, iOS platform resolution,
// asset mapping, and Exact3's RN compatibility layer.

import fs from "node:fs";
import path from "node:path";
import * as babel from "@babel/core";
import hermesSyntaxPlugin from "babel-plugin-syntax-hermes-parser";
import flowStripPlugin from "@babel/plugin-transform-flow-strip-types";
import classPropertiesPlugin from "@babel/plugin-transform-class-properties";

const UPSTREAM_PKG = process.env.RN_TESTER_PKG;
if (!UPSTREAM_PKG) {
  console.error("Set RN_TESTER_PKG to a local packages/rn-tester directory.");
  process.exit(1);
}
const UPSTREAM_JS = path.join(UPSTREAM_PKG, "js");
const HERE = path.dirname(new URL(import.meta.url).pathname);
const NODE_MODULES = path.join(HERE, "node_modules");
const RN_SHIM = path.join(HERE, "src/react-native.js");
const INTERNALS_SHIM = path.join(HERE, "src/rn-internals-shim.js");
const OUTFILE = path.join(HERE, "dist/upstream_rntester.bundle.mjs");

if (!fs.existsSync(path.join(UPSTREAM_JS, "RNTesterAppShared.js"))) {
  console.error(`Missing upstream RNTester at ${UPSTREAM_JS}`);
  process.exit(1);
}

const INTERNALS_EXPORTS = {
  "react-native/Libraries/ReactNative/ReactNativeFeatureFlags": "ReactNativeFeatureFlags",
  "react-native/src/private/featureflags/ReactNativeFeatureFlags": "ReactNativeFeatureFlags",
  "react-native/Libraries/NativeComponent/NativeComponentRegistry": "NativeComponentRegistry",
  "react-native/Libraries/Core/Devtools/openURLInBrowser": "openURLInBrowser",
  "react-native/Libraries/Utilities/infoLog": "infoLog",
  "react-native/Libraries/Image/nativeImageSource": "nativeImageSource",
  "react-native/Libraries/Text/TextAncestor": "TextAncestor",
  "react-native/Libraries/Interaction/JSEventLoopWatchdog": "JSEventLoopWatchdog",
  "react-native/Libraries/Components/UnimplementedViews/UnimplementedView": "UnimplementedView",
  "react-native/Libraries/TurboModule/samples/NativeSampleTurboModule": "NativeSampleTurboModule",
  "react-native/Libraries/NewAppScreen": "NewAppScreen",
  "@react-native/new-app-screen": "NewAppScreen",
  "react-native/Libraries/vendor/emitter/EventEmitter": "StubEventEmitter",
  "react-native/src/private/webapis/performance/Performance": "Performance",
  "react-native/src/private/webapis/performance/PerformanceObserver": "PerformanceObserver",
  "react-native/unstable-internals-do-not-use": "UnstableInternals",
  "react-native/react-private-interface": "UnstableInternals",
  "@react-native/oss-library-example": "OSSLibraryExample",
};

function resolveWithPlatform(basePath) {
  const candidates = [
    basePath,
    `${basePath}.ios.js`,
    `${basePath}.native.js`,
    `${basePath}.js`,
    path.join(basePath, "index.ios.js"),
    path.join(basePath, "index.native.js"),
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
  name: "upstream-rntester-089",
  setup(build) {
    build.onResolve({ filter: /^@rn-tester\// }, (args) => {
      const rel = args.path.slice("@rn-tester/".length);
      const resolved = resolveWithPlatform(path.join(UPSTREAM_JS, rel));
      if (!resolved) throw new Error(`Cannot resolve ${args.path}`);
      return { path: resolved };
    });

    build.onResolve({ filter: /^react$/ }, () => ({
      path: path.join(NODE_MODULES, "react/index.js"),
    }));
    build.onResolve({ filter: /^react\/jsx-runtime$/ }, () => ({
      path: path.join(NODE_MODULES, "react/jsx-runtime.js"),
    }));
    build.onResolve({ filter: /^react\/jsx-dev-runtime$/ }, () => ({
      path: path.join(NODE_MODULES, "react/jsx-dev-runtime.js"),
    }));
    build.onResolve({ filter: /^nullthrows$/ }, () => ({
      path: path.join(NODE_MODULES, "nullthrows/nullthrows.js"),
    }));
    build.onResolve({ filter: /^react-native$/ }, () => ({
      path: RN_SHIM,
    }));

    build.onResolve({ filter: /^react-native\/Libraries\/Utilities\/Platform$/ }, () => ({
      path: "rn-virtual:Platform",
      namespace: "rn-virtual",
    }));
    build.onResolve({ filter: /^react-native\/Libraries\/StyleSheet\/StyleSheet$/ }, () => ({
      path: "rn-virtual:StyleSheet",
      namespace: "rn-virtual",
    }));
    build.onResolve({ filter: /^react-native\/Libraries\/Lists\/(FlatList|SectionList|VirtualizedList)$/ }, (args) => ({
      path: `rn-virtual:${path.basename(args.path)}`,
      namespace: "rn-virtual",
    }));
    build.onResolve({ filter: /^react-native\/Libraries\/TurboModule\/TurboModuleRegistry$/ }, () => ({
      path: "rn-virtual:TurboModuleRegistry",
      namespace: "rn-virtual",
    }));
    build.onResolve({ filter: /^react-native\/Libraries\/Utilities\/codegenNativeComponent$/ }, () => ({
      path: "rn-virtual:codegenNativeComponent",
      namespace: "rn-virtual",
    }));
    build.onResolve({ filter: /^react-native\/Libraries\/Utilities\/codegenNativeCommands$/ }, () => ({
      path: "rn-virtual:codegenNativeCommands",
      namespace: "rn-virtual",
    }));

    build.onResolve(
      { filter: /^(react-native\/|@react-native\/|react-native-test-library-)/ },
      (args) => ({ path: args.path, namespace: "rn-internal" })
    );

    build.onLoad({ filter: /.*/, namespace: "rn-virtual" }, (args) => {
      const sym = args.path.replace(/^rn-virtual:/, "");
      if (sym === "TurboModuleRegistry") {
        return {
          contents: `import { TurboModuleRegistry } from ${JSON.stringify(RN_SHIM)}; export const get = TurboModuleRegistry.get; export const getEnforcing = TurboModuleRegistry.getEnforcing; export default TurboModuleRegistry;`,
          loader: "js",
        };
      }
      return {
        contents: `import { ${sym} } from ${JSON.stringify(RN_SHIM)}; export default ${sym}; export { ${sym} };`,
        loader: "js",
      };
    });

    build.onLoad({ filter: /.*/, namespace: "rn-internal" }, (args) => {
      if (args.path.includes("NativeCxxModuleExample") || args.path.includes("NativeSampleTurboModule")) {
        return {
          contents: `import * as S from ${JSON.stringify(INTERNALS_SHIM)}; export default S.NativeSampleTurboModule; export const EnumInt = S.EnumInt; export const EnumNone = S.EnumNone;`,
          loader: "js",
        };
      }
      if (args.path.startsWith("react-native-test-library-")) {
        return {
          contents: `import * as S from ${JSON.stringify(INTERNALS_SHIM)}; export default S.OSSLibraryExample; export const SampleNativeComponent = S.SampleNativeComponent; export const SampleNativeComponentCommands = S.SampleNativeComponentCommands; export const NativeSampleModule = S.NativeSampleModule;`,
          loader: "js",
        };
      }
      const key = INTERNALS_EXPORTS[args.path];
      if (key) {
        return {
          contents: `import * as S from ${JSON.stringify(INTERNALS_SHIM)}; const V = S.${key}; export default V; export * from ${JSON.stringify(INTERNALS_SHIM)};`,
          loader: "js",
        };
      }
      return {
        contents: `import * as S from ${JSON.stringify(INTERNALS_SHIM)}; export default S.default; export * from ${JSON.stringify(INTERNALS_SHIM)};`,
        loader: "js",
      };
    });

    build.onResolve({ filter: /\.(png|jpe?g|gif|webp)$/i }, (args) => {
      const full = path.resolve(path.dirname(args.importer), args.path);
      const rel = path.relative(path.join(UPSTREAM_JS, "assets"), full);
      return { path: rel, namespace: "rn-asset" };
    });

    build.onLoad({ filter: /.*/, namespace: "rn-asset" }, (args) => {
      const uri = `assets/${args.path.replace(/\\/g, "/")}`;
      return {
        contents: `module.exports = { uri: ${JSON.stringify(uri)} };`,
        loader: "js",
      };
    });

    build.onResolve({ filter: /^\./ }, (args) => {
      if (!args.importer || !args.importer.startsWith(UPSTREAM_PKG)) {
        return undefined;
      }
      if (
        args.path.includes("react-native/Libraries/") ||
        args.path.includes("NativeCxxModuleExample") ||
        args.path.includes("NativeSampleTurboModule")
      ) {
        return { path: args.path, namespace: "rn-internal" };
      }
      const target = path.resolve(path.dirname(args.importer), args.path);
      const resolved = resolveWithPlatform(target);
      if (resolved) {
        return { path: resolved };
      }
      return undefined;
    });

    build.onLoad({ filter: /\.js$/ }, (args) => {
      if (!args.path.startsWith(UPSTREAM_PKG)) {
        return undefined;
      }
      const source = fs.readFileSync(args.path, "utf8");
      const out = babel.transformSync(source, {
        filename: args.path,
        babelrc: false,
        configFile: false,
        plugins: [
          hermesSyntaxPlugin,
          [flowStripPlugin, { allowDeclareFields: true }],
          classPropertiesPlugin,
        ],
      });
      return {
        contents: out.code,
        loader: "jsx",
      };
    });
  },
};

const result = await Bun.build({
  entrypoints: [path.join(HERE, "src/upstream_rntester_entry.js")],
  outdir: path.join(HERE, "dist"),
  naming: "upstream_rntester.bundle.mjs",
  target: "browser",
  format: "esm",
  minify: true,
  define: {
    "process.env.NODE_ENV": '"production"',
    "__DEV__": "false",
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
console.log(`Built RN 0.89 ${OUTFILE} (${(stat.size / 1024).toFixed(1)} KB)`);
