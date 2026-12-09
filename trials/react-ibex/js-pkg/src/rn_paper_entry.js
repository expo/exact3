// Entry point mounting the UNMODIFIED upstream `callstack/react-native-paper`
// Material Design 3 Example app (`example/src/index.tsx` + React Navigation v8)
// directly inside Exact3 (ibex3 + exact-core-layout + exact-scene).

import "./polyfill.js";
import React from "react";
import {
  Appearance,
  AppRegistry,
  StyleSheet,
  Text,
  View,
  useWindowDimensions,
  __exactNotifyResize,
  __exactDispatchOpenURL,
} from "react-native";
import { SafeAreaProvider } from "react-native-safe-area-context";
import PaperExample from "@rn-paper-example/index.tsx";

class PaperErrorBoundary extends React.Component {
  constructor(props) {
    super(props);
    this.state = { error: null };
  }
  static getDerivedStateFromError(error) {
    return { error };
  }
  componentDidCatch(error, info) {
    console.error("PAPER_ERR:", String(error), info && info.componentStack);
  }
  render() {
    if (this.state.error) {
      return React.createElement(
        View,
        { style: { flex: 1, padding: 16, backgroundColor: "#fef2f2" } },
        React.createElement(
          Text,
          { style: { fontSize: 16, fontWeight: "700", color: "#991b1b" } },
          "PaperExample Error"
        ),
        React.createElement(
          Text,
          { style: { fontSize: 12, color: "#7f1d1d", marginTop: 8 } },
          String(
            this.state.error && this.state.error.message
              ? this.state.error.message
              : this.state.error
          )
        )
      );
    }
    return this.props.children;
  }
}

function PaperRoot() {
  const { width, height } = useWindowDimensions();
  return React.createElement(
    View,
    { testID: "rn-paper-root", style: [styles.root, { width, height }] },
    React.createElement(
      SafeAreaProvider,
      null,
      React.createElement(PaperErrorBoundary, null, React.createElement(PaperExample, null))
    )
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
    flexDirection: "column",
    backgroundColor: "#fffbfe",
  },
});

AppRegistry.registerComponent("PaperExample", () => PaperRoot);
const root = AppRegistry.mountRegistered("PaperExample");

export const reactVersion = React.version;
export function mount(url) {
  return root.mount(url);
}
export function navigate(url) {
  return root.navigate(url);
}
export function dispatch(nodeId, eventKind, payload) {
  return root.dispatch(nodeId, eventKind, payload);
}
export function tick(nowMs) {
  return root.tick(nowMs);
}
export function hasPendingTimers() {
  return root.hasPendingTimers();
}
export function onResize(width, height) {
  __exactNotifyResize(width, height);
}
export function setColorScheme(scheme) {
  Appearance.setColorScheme(scheme);
}
export function openURL(url) {
  __exactDispatchOpenURL(url);
}
export function getMetrics() {
  return JSON.stringify(root.getMetrics());
}
