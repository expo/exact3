# React Native (React 19 Mutation Mode) on Exact3 (`ibex3` + `CoreLayoutDriver` + `exact-scene`)

Standalone architectural trial (`trials/react-ibex`) running **real upstream React 19.0.0 + `react-reconciler@0.31.0` in Mutation Mode (`supportsMutation: true`)** and a **`react-native` compatibility layer** inside Exact3's `ibex3` VM, behind `exact_engine_api::Engine`, driving `exact-core-layout` + `exact-scene` on both macOS and ARM64 iOS devices.

## Key files

- `js-pkg/src/exact-reconciler.js` — Upstream `react-reconciler@0.31.0` Mutation Mode `HostConfig` (`supportsMutation: true`, batched flush in `resetAfterCommit` over the direct zero-JSON `__exact_commit` flat op array).
- `js-pkg/src/{react-native,rn-platform,rn-style}.js` — `react-native` compatibility layer (`View`, `SafeAreaView`, `Text`, `Pressable`, `Touchable*`, `TextInput`, `Button`, `Switch`, `ActivityIndicator`, `Image`, `Modal`, `ScrollView`, `FlatList`, `SectionList`, `RefreshControl`, `StatusBar`, `Animated`, `StyleSheet`, `Platform`, `Dimensions`, `useWindowDimensions`, `PixelRatio`, `Appearance`, `useColorScheme`, `Alert`, `AppState`, `Keyboard`, `Linking`, `AppRegistry`).
- `js-pkg/src/rn_tester.tsx` — 10-screen RNTester Explorer app (Components + APIs tabs, search bar, Light/Dark theme).
- `src/{commit_seam,compiler,engine,tree,style}.rs` — Rust `ReactEngine` implementing `exact_engine_api::Engine` with zero-JSON direct `ShapeId`-cached commit decoding and incremental `SceneTree::apply_batch`.
- `src/contract_bench.rs`, `src/device_bench.rs`, `src/bin/precompile.rs` — Comparative Contract `CoreEngine` vs RN Compat benchmark suite and offline `.ibc`/`.plan` precompiler.
- `src/ios_ffi.rs`, `ios/{ReactIbexBridge.h,SvgRenderer.swift,main.swift,Info.plist,build_ios.sh}` — Zero-compiler ARM64 iOS staticlib (`--no-default-features --features ios-embed`) + UIKit `SceneDelegate` host (`RNTesterExact.app`) + native SVG renderer.

## Rebuild bundles, precompile artifacts & run benchmarks

```sh
bun install --cwd trials/react-ibex/js-pkg
bun run --cwd trials/react-ibex/js-pkg build

# Precompile .ibc & .plan artifacts for zero-compiler mobile embedding
cargo run --release --manifest-path trials/react-ibex/Cargo.toml --bin precompile

# Host tests and identical device suite on macOS
cargo test --release --manifest-path trials/react-ibex/Cargo.toml --lib
cargo run --release --manifest-path trials/react-ibex/Cargo.toml -- --device-suite-json

# Cross-compile ARM64 iOS app bundle (requires aarch64-apple-ios target + Xcode iPhoneOS SDK)
sh trials/react-ibex/ios/build_ios.sh
```
