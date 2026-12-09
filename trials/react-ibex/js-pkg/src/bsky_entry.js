// Entry point mounting UNMODIFIED production Bluesky (`bluesky-social/social-app` v1.140.0)
// directly inside Exact3 (ibex3 + exact-core-layout + exact-scene).

import "./polyfill.js";
import "./bsky-web-polyfills.js";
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
import BskyApp from "#/App";

class BskyErrorBoundary extends React.Component {
  constructor(props) {
    super(props);
    this.state = { error: null };
  }
  static getDerivedStateFromError(error) {
    return { error };
  }
  componentDidCatch(error, info) {
    console.error("BSKY_ERR:", String(error), info && info.componentStack);
  }
  render() {
    if (this.state.error) {
      return React.createElement(
        View,
        { style: { flex: 1, padding: 16, backgroundColor: "#fef2f2" } },
        React.createElement(
          Text,
          { style: { fontSize: 16, fontWeight: "700", color: "#991b1b" } },
          "Bluesky Error"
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

function BskyRoot() {
  const { width, height } = useWindowDimensions();
  return React.createElement(
    View,
    { testID: "bsky-root", style: [styles.root, { width, height }] },
    React.createElement(BskyErrorBoundary, null, React.createElement(BskyApp, null))
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
    flexDirection: "column",
    backgroundColor: "#ffffff",
  },
});

AppRegistry.registerComponent("Bluesky", () => BskyRoot);
const root = AppRegistry.mountRegistered("Bluesky");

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
