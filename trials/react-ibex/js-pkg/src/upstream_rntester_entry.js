// Entry point mounting upstream `packages/rn-tester/js/RNTesterAppShared.js`
// directly inside Exact3.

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
import RNTesterApp from "@rn-tester/RNTesterAppShared.js";

class ExampleErrorBoundary extends React.Component {
  constructor(props) {
    super(props);
    this.state = { error: null };
  }
  static getDerivedStateFromError(error) {
    return { error };
  }
  render() {
    if (this.state.error) {
      return React.createElement(
        View,
        { style: { flex: 1, padding: 16, backgroundColor: "#fef2f2" } },
        React.createElement(
          Text,
          { style: { fontSize: 16, fontWeight: "700", color: "#991b1b" } },
          "RNTester Error"
        ),
        React.createElement(
          Text,
          { style: { fontSize: 12, color: "#7f1d1d" } },
          String(this.state.error && this.state.error.message ? this.state.error.message : this.state.error)
        )
      );
    }
    return this.props.children;
  }
}

function UpstreamRNTesterRoot() {
  const { width, height } = useWindowDimensions();
  return React.createElement(
    View,
    {
      testID: "upstream-rntester-root",
      style: [styles.root, { width, height }],
    },
    React.createElement(ExampleErrorBoundary, null, React.createElement(RNTesterApp, null))
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
    flexDirection: "column",
    backgroundColor: "#f2f2f7",
  },
});

AppRegistry.registerComponent("RNTesterApp", () => UpstreamRNTesterRoot);
const root = AppRegistry.mountRegistered("RNTesterApp");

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
