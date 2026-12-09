// React Native compatibility layer for Exact3
// (React 19 Mutation Mode -> ibex3 -> CoreLayoutDriver -> exact-scene -> native UIKit host).

import React, { useEffect, useMemo, useRef, useState } from "react";
import { createExactRoot } from "./exact-reconciler.js";
import {
  AccessibilityInfo,
  ActionSheetIOS,
  Alert,
  AppState,
  Appearance,
  BackHandler,
  DevSettings,
  DeviceEventEmitter,
  DeviceInfo,
  Dimensions,
  DynamicColorIOS,
  Easing,
  I18nManager,
  InteractionManager,
  Keyboard,
  LayoutAnimation,
  Linking,
  LogBox,
  NativeComponentRegistry,
  NativeEventEmitter,
  NativeModules,
  PanResponder,
  PermissionsAndroid,
  PixelRatio,
  Platform,
  PlatformColor,
  PushNotificationIOS,
  RootTagContext,
  Share,
  ToastAndroid,
  TurboModuleRegistry,
  UIManager,
  Vibration,
  __exactDispatchOpenURL,
  __exactNotifyResize,
  codegenNativeCommands,
  findNodeHandle,
  processColor,
  unstable_TextAncestorContext,
  unstable_batchedUpdates,
  useColorScheme,
  useVerticalBarEdgeIOS,
  useWindowDimensions,
} from "./rn-platform.js";
import {
  AnimatedNode,
  AnimatedValue,
  AnimatedValueXY,
  StyleSheet,
  createAnimatedComponent,
  makeParallelAnim,
  makeSequenceAnim,
  normalizeStyle,
  resolveColorValue,
  runSpringAnimation,
  runTimingAnimation,
  useAnimatedValue,
} from "./rn-style.js";

export * from "./rn-platform.js";
export { StyleSheet, useAnimatedValue } from "./rn-style.js";

// Custom native component implementation for RN 0.89's `RNTesterTabsIOS`
function RNTesterTabsIOSHost(props) {
  const { tabs = [], selectedTab, tabBarHidden, onTabPress, children, style } = props;
  const scheme = useColorScheme();
  const isDark = scheme === "dark";
  const barBg = isDark ? "#1c1c1e" : "#f8f8f8";
  const borderCol = isDark ? "#38383a" : "#c6c6c8";

  return React.createElement(
    View,
    { style: [{ flex: 1, flexDirection: "column" }, style] },
    React.createElement(View, { style: { flex: 1, flexDirection: "column" } }, children),
    !tabBarHidden
      ? React.createElement(
          View,
          {
            style: {
              height: 82,
              paddingBottom: 26,
              paddingTop: 5,
              flexDirection: "row",
              backgroundColor: barBg,
              borderTopWidth: 0.5,
              borderTopColor: borderCol,
              alignItems: "center",
            },
          },
          tabs.map((tab) => {
            const active = tab.key === selectedTab;
            const tint = active ? "#007aff" : isDark ? "#8e8e93" : "#7c7c80";
            return React.createElement(
              Pressable,
              {
                key: tab.key,
                testID: tab.testID,
                onPress: () => {
                  if (typeof onTabPress === "function") {
                    onTabPress({ nativeEvent: { key: tab.key } });
                  }
                },
                style: {
                  flex: 1,
                  height: 50,
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 2,
                },
              },
              React.createElement(Image, {
                source: { uri: `sf://${tab.systemImage || "circle"}` },
                style: { width: 24, height: 24, tintColor: tint },
              }),
              React.createElement(
                Text,
                { style: { fontSize: 10.5, fontWeight: active ? "500" : "400", color: tint } },
                tab.title
              )
            );
          })
        )
      : null
  );
}

export function requireNativeComponent(viewName) {
  if (viewName === "RNTesterTabsIOS") {
    return RNTesterTabsIOSHost;
  }
  return function NativeViewStub(props) {
    return React.createElement(
      View,
      { style: [{ padding: 8, backgroundColor: "#e2e8f0", borderRadius: 6 }, props.style] },
      props.children ||
        React.createElement(Text, { style: { fontSize: 12, color: "#475569" } }, `[Native: ${viewName}]`)
    );
  };
}


export function codegenNativeComponent(name) {
  return requireNativeComponent(name);
}

// ── Core React Native Components ──────────────────────────────────────────────

export const View = React.forwardRef(function View(props, _ref) {
  const { style, testID, accessibilityLabel, accessibilityRole, onLayout, children } = props;
  const normStyle = normalizeStyle(style, true);
  return React.createElement(
    "box",
    {
      style: normStyle,
      testId: testID,
      label: accessibilityLabel || props["aria-label"],
      role: accessibilityRole || props.role,
      onLayout,
    },
    children
  );
});

export function SafeAreaView(props) {
  const { style, testID, onLayout, children } = props;
  const normStyle = normalizeStyle([{ width: "100%" }, style], true);
  return React.createElement("box", { style: normStyle, testId: testID, onLayout }, children);
}

export function KeyboardAvoidingView(props) {
  return React.createElement(View, props);
}

export function InputAccessoryView(props) {
  return React.createElement(View, props);
}

export function DrawerLayoutAndroid(props) {
  return React.createElement(View, props);
}

export function experimental_LayoutConformance(props) {
  return React.createElement(View, props);
}

function hasElementChild(children) {
  if (
    children == null ||
    typeof children === "boolean" ||
    typeof children === "string" ||
    typeof children === "number"
  ) {
    return false;
  }
  if (Array.isArray(children)) {
    for (let i = 0; i < children.length; i++) {
      if (hasElementChild(children[i])) return true;
    }
    return false;
  }
  return React.isValidElement(children);
}

function wrapInlineNodes(children, inheritedStyle) {
  if (children == null || typeof children === "boolean") return null;
  if (typeof children === "string" || typeof children === "number") {
    return React.createElement("text", { style: inheritedStyle }, String(children));
  }
  if (Array.isArray(children)) {
    return children.map((c, idx) =>
      typeof c === "string" || typeof c === "number"
        ? React.createElement("text", { key: `__t_${idx}`, style: inheritedStyle }, String(c))
        : c
    );
  }
  return children;
}

export const Text = React.forwardRef(function Text(props, _ref) {
  const {
    style,
    testID,
    accessibilityLabel,
    accessibilityRole,
    onPress,
    onLayout,
    numberOfLines,
    children,
  } = props;
  const normStyle = normalizeStyle(style, false);
  if (hasElementChild(children)) {
    const boxStyle = normalizeStyle(
      [style, { display: "flex", flexDirection: "row", flexWrap: "wrap", alignItems: "baseline" }],
      true
    );
    return React.createElement(
      "box",
      {
        style: boxStyle,
        testId: testID,
        label: accessibilityLabel,
        onPress,
        onLayout,
      },
      wrapInlineNodes(children, normStyle)
    );
  }
  const tag = accessibilityRole === "header" ? "heading" : "text";
  return React.createElement(
    tag,
    {
      style: normStyle,
      testId: testID,
      label: accessibilityLabel,
      role: accessibilityRole === "header" ? undefined : accessibilityRole,
      level: accessibilityRole === "header" ? 1 : undefined,
      numberOfLines,
      onPress,
      onLayout,
    },
    children
  );
});

export const Pressable = React.forwardRef(function Pressable(props, _ref) {
  const {
    style,
    testID,
    accessibilityLabel,
    accessibilityRole,
    onPress,
    onLayout,
    disabled,
    children,
  } = props;
  const resolvedStyle =
    typeof style === "function" ? style({ pressed: false }) : style;
  const resolvedChildren =
    typeof children === "function" ? children({ pressed: false }) : children;
  const normStyle = normalizeStyle(resolvedStyle, true);
  return React.createElement(
    "pressable",
    {
      style: normStyle,
      testId: testID,
      label: accessibilityLabel || props["aria-label"],
      role: accessibilityRole || props.role,
      onPress,
      onLayout,
      disabled: Boolean(disabled || props["aria-disabled"]),
    },
    resolvedChildren
  );
});

export const TouchableOpacity = Pressable;
export const TouchableHighlight = Pressable;
export const TouchableWithoutFeedback = Pressable;
export const TouchableNativeFeedback = Pressable;

export function Button(props) {
  const { title, onPress, color, disabled, testID, accessibilityLabel } = props;
  return React.createElement(
    "button",
    {
      testId: testID,
      label: accessibilityLabel,
      onPress,
      disabled: Boolean(disabled),
      style: {
        paddingLeft: 10,
        paddingRight: 10,
        paddingTop: 8,
        paddingBottom: 8,
        backgroundColor: "transparent",
        color: disabled ? "#cdcdcd" : resolveColorValue(color) || "#007aff",
        fontSize: 18,
        fontWeight: 400,
      },
    },
    String(title ?? "")
  );
}

export const TextInput = React.forwardRef(function TextInput(props, ref) {
  const {
    value,
    defaultValue,
    placeholder,
    onChangeText,
    onSubmitEditing,
    editable,
    style,
    testID,
    accessibilityLabel,
  } = props;
  React.useImperativeHandle(ref, () => ({
    focus() {},
    blur() {},
    clear() {
      if (typeof onChangeText === "function") onChangeText("");
    },
    isFocused: () => false,
  }));
  const normStyle = normalizeStyle(style, false);
  return React.createElement("field", {
    testId: testID,
    label: accessibilityLabel,
    value:
      value !== undefined
        ? String(value)
        : defaultValue !== undefined
        ? String(defaultValue)
        : "",
    placeholder: placeholder !== undefined ? String(placeholder) : undefined,
    onChange: onChangeText,
    onSubmit: onSubmitEditing,
    disabled: editable === false,
    style: normStyle,
  });
});

export const ScrollView = React.forwardRef(function ScrollView(props, ref) {
  const { style, contentContainerStyle, horizontal, testID, onLayout, children } = props;
  React.useImperativeHandle(ref, () => ({
    scrollTo() {},
    scrollToEnd() {},
    flashScrollIndicators() {},
    getScrollResponder() {
      return this;
    },
  }));
  const normStyle = normalizeStyle(
    [
      horizontal ? { flexDirection: "row" } : { flexDirection: "column" },
      style,
      contentContainerStyle,
    ],
    true
  );
  return React.createElement(
    "scroll",
    { style: normStyle, testId: testID, isHorizontal: Boolean(horizontal), onLayout },
    children
  );
});

export function RefreshControl(_props) {
  return null;
}

export function StatusBar(_props) {
  return null;
}
StatusBar.setBarStyle = () => {};
StatusBar.setHidden = () => {};
StatusBar.setBackgroundColor = () => {};
StatusBar.setTranslucent = () => {};
StatusBar.setNetworkActivityIndicatorVisible = () => {};
StatusBar.pushStackEntry = () => ({});
StatusBar.popStackEntry = () => {};
StatusBar.replaceStackEntry = () => ({});
StatusBar.currentHeight = 0;

export function Switch(props) {
  const {
    value,
    onValueChange,
    onChange,
    disabled,
    trackColor,
    thumbColor,
    ios_backgroundColor,
    style,
    testID,
  } = props;
  const on = Boolean(value);
  const trackOn = resolveColorValue(trackColor && trackColor.true) || "#34c759";
  // Match native iOS UISwitch: off-state fill uses ios_backgroundColor or standard system gray.
  const trackOff = resolveColorValue(ios_backgroundColor) || "#e9e9ea";
  const thumb = resolveColorValue(thumbColor) || "#ffffff";
  const normStyle = normalizeStyle(
    [
      style,
      {
        width: 51,
        height: 31,
        backgroundColor: on ? trackOn : trackOff,
        borderRadius: 16,
        opacity: disabled ? 0.5 : 1.0,
      },
    ],
    false
  );

  return React.createElement("button", {
    testId: testID,
    disabled: Boolean(disabled),
    isSwitch: true,
    switchOn: on,
    trackColorOn: trackOn,
    trackColorOff: trackOff,
    thumbColor: thumb,
    onPress: () => {
      if (disabled) return;
      const next = !on;
      if (typeof onChange === "function") onChange({ nativeEvent: { value: next } });
      if (typeof onValueChange === "function") onValueChange(next);
    },
    style: normStyle,
  });
}

export function ActivityIndicator(props) {
  const { color, size, testID, animating, style } = props;
  const dim = size === "large" ? 36 : typeof size === "number" ? size : 20;
  const outerStyle = normalizeStyle(
    [{ alignItems: "center", justifyContent: "center" }, style],
    true
  );
  return React.createElement(
    "box",
    { testId: testID, style: outerStyle },
    animating === false
      ? React.createElement("box", { style: { width: dim, height: dim } })
      : React.createElement("box", {
          isSpinner: true,
          spinnerColor: resolveColorValue(color) || "#999999",
          style: { width: dim, height: dim },
        })
  );
}

export const Image = React.forwardRef(function Image(props, _ref) {
  const { style, source, src, resizeMode, accessibilityLabel, testID, onLayout } = props;
  const resolved = Array.isArray(source) ? source[0] : source;
  const uri =
    src
      ? String(src)
      : resolved && typeof resolved === "object" && resolved.uri
      ? String(resolved.uri)
      : typeof resolved === "string"
      ? resolved
      : "";
  const flatStyle = StyleSheet.flatten(style) || {};
  const tintColor = resolveColorValue(flatStyle.tintColor);
  const mode = resizeMode || flatStyle.resizeMode || "cover";
  const hasRealSource = uri.length > 0;
  const isAbsFillW =
    flatStyle.position === "absolute" &&
    flatStyle.left !== undefined &&
    flatStyle.right !== undefined;
  const isAbsFillH =
    flatStyle.position === "absolute" &&
    flatStyle.top !== undefined &&
    flatStyle.bottom !== undefined;
  const hasFlex = flatStyle.flex !== undefined || flatStyle.flexGrow !== undefined;
  const fallbackStyle = {};
  if (flatStyle.width === undefined && !isAbsFillW && !hasFlex) {
    fallbackStyle.width = hasRealSource ? 48 : 64;
  }
  if (flatStyle.height === undefined && !isAbsFillH && !hasFlex) {
    fallbackStyle.height = hasRealSource ? 48 : 64;
  }
  if (!hasRealSource) {
    fallbackStyle.backgroundColor = "#e2e8f0";
    fallbackStyle.borderRadius = 8;
  }
  const normStyle = normalizeStyle([fallbackStyle, style], true);
  return React.createElement("box", {
    style: normStyle,
    testId: testID,
    label: accessibilityLabel || undefined,
    role: "image",
    imageUri: uri || undefined,
    resizeMode: mode,
    tintColor,
    onLayout,
  });
});
Image.resolveAssetSource = (src) =>
  src && typeof src === "object" ? src : { uri: String(src || ""), width: 48, height: 48 };
Image.getSize = (_uri, ok) => ok && ok(100, 100);
Image.prefetch = () => Promise.resolve(true);
Image.queryCache = () => Promise.resolve({});

export function ImageBackground(props) {
  const { style, source, resizeMode, children, testID } = props;
  const resolved = Array.isArray(source) ? source[0] : source;
  const uri = resolved && typeof resolved === "object" && resolved.uri ? String(resolved.uri) : "";
  const normStyle = normalizeStyle(style, true);
  return React.createElement(
    "box",
    { style: normStyle, testId: testID, imageUri: uri || undefined, resizeMode: resizeMode || "cover" },
    children
  );
}

export function Modal(props) {
  const { visible, transparent, onRequestClose, onShow, testID, children } = props;
  useEffect(() => {
    if (visible && typeof onShow === "function") {
      onShow();
    }
  }, [visible, onShow]);
  if (!visible) return null;
  return React.createElement(
    "box",
    {
      testId: testID || "rn-modal",
      isModal: true,
      onPress: transparent && typeof onRequestClose === "function" ? onRequestClose : undefined,
      style: {
        display: "flex",
        flexDirection: "column",
        padding: 18,
        backgroundColor: transparent ? "rgba(0,0,0,0.45)" : "#ffffff",
        borderRadius: transparent ? 0 : 14,
        gap: 10,
      },
    },
    children
  );
}

const NOOP_SEPARATORS = {
  highlight() {},
  unhighlight() {},
  updateProps() {},
};

function renderSlot(slot) {
  if (!slot) return null;
  if (React.isValidElement(slot)) return slot;
  if (typeof slot === "function") return React.createElement(slot, null);
  return null;
}

export const FlatList = React.forwardRef(function FlatList(props, ref) {
  const {
    data,
    renderItem,
    keyExtractor,
    ListHeaderComponent,
    ListFooterComponent,
    ListEmptyComponent,
    ItemSeparatorComponent,
    style,
    contentContainerStyle,
    horizontal,
    initialNumToRender,
    maxToRenderPerBatch,
    testID,
  } = props;

  React.useImperativeHandle(ref, () => ({
    scrollToOffset() {},
    scrollToIndex() {},
    scrollToItem() {},
    scrollToEnd() {},
    flashScrollIndicators() {},
  }));

  const items = Array.isArray(data) ? data : [];
  // Window very large lists (> 80 rows) when no explicit full-render cap is asked
  const explicitCap =
    typeof maxToRenderPerBatch === "number" && maxToRenderPerBatch > 0
      ? maxToRenderPerBatch
      : typeof initialNumToRender === "number" && initialNumToRender > 0 && items.length > 80
      ? Math.max(initialNumToRender, 30)
      : items.length;
  const limit = Math.min(items.length, explicitCap);

  const renderedRows = useMemo(() => {
    if (limit === 0) {
      return renderSlot(ListEmptyComponent);
    }
    const out = [];
    for (let i = 0; i < limit; i++) {
      const item = items[i];
      const key =
        typeof keyExtractor === "function"
          ? String(keyExtractor(item, i))
          : item && item.key != null
          ? String(item.key)
          : item && item.id != null
          ? String(item.id)
          : String(i);
      const element = renderItem({ item, index: i, separators: NOOP_SEPARATORS });
      if (element != null) {
        out.push(
          React.isValidElement(element)
            ? React.cloneElement(element, { key })
            : React.createElement(React.Fragment, { key }, element)
        );
      }
      if (ItemSeparatorComponent && i + 1 < limit) {
        out.push(React.createElement(ItemSeparatorComponent, { key: `__sep_${key}` }));
      }
    }
    return out;
  }, [items, limit, renderItem, keyExtractor, ListEmptyComponent, ItemSeparatorComponent]);

  const normStyle = normalizeStyle(
    [
      horizontal ? { flexDirection: "row" } : { flexDirection: "column" },
      style,
      contentContainerStyle,
    ],
    true
  );

  return React.createElement(
    "scroll",
    { style: normStyle, testId: testID, isHorizontal: Boolean(horizontal) },
    renderSlot(ListHeaderComponent),
    renderedRows,
    renderSlot(ListFooterComponent)
  );
});

export const VirtualizedList = React.forwardRef(function VirtualizedList(props, ref) {
  const { data, getItem, getItemCount } = props;
  const items = useMemo(() => {
    if (Array.isArray(data)) return data;
    if (typeof getItemCount === "function" && typeof getItem === "function") {
      const n = getItemCount(data);
      const out = [];
      for (let i = 0; i < n; i++) out.push(getItem(data, i));
      return out;
    }
    return [];
  }, [data, getItem, getItemCount]);
  return React.createElement(FlatList, { ...props, data: items, ref });
});

export const SectionList = React.forwardRef(function SectionList(props, ref) {
  const {
    sections,
    renderItem,
    renderSectionHeader,
    renderSectionFooter,
    keyExtractor,
    ListHeaderComponent,
    ListFooterComponent,
    ListEmptyComponent,
    ItemSeparatorComponent,
    style,
    contentContainerStyle,
    testID,
  } = props;

  React.useImperativeHandle(ref, () => ({
    scrollToLocation() {},
    flashScrollIndicators() {},
  }));

  const list = Array.isArray(sections) ? sections : [];
  const rendered = useMemo(() => {
    if (list.length === 0) return renderSlot(ListEmptyComponent);
    const out = [];
    for (let s = 0; s < list.length; s++) {
      const section = list[s];
      if (!section) continue;
      const secKey = section.key || section.title || String(s);
      if (typeof renderSectionHeader === "function") {
        const hdr = renderSectionHeader({ section });
        if (hdr) {
          out.push(
            React.isValidElement(hdr)
              ? React.cloneElement(hdr, { key: `__hdr_${secKey}` })
              : React.createElement(React.Fragment, { key: `__hdr_${secKey}` }, hdr)
          );
        }
      }
      const data = Array.isArray(section.data) ? section.data : [];
      const itemRenderer = section.renderItem || renderItem;
      for (let i = 0; i < data.length; i++) {
        const item = data[i];
        const key =
          typeof keyExtractor === "function"
            ? String(keyExtractor(item, i))
            : item && item.key != null
            ? `${secKey}_${item.key}`
            : `${secKey}_${i}`;
        const el = itemRenderer({ item, index: i, section, separators: NOOP_SEPARATORS });
        if (el) {
          out.push(
            React.isValidElement(el)
              ? React.cloneElement(el, { key })
              : React.createElement(React.Fragment, { key }, el)
          );
        }
        if (ItemSeparatorComponent && i + 1 < data.length) {
          out.push(React.createElement(ItemSeparatorComponent, { key: `__sep_${key}` }));
        }
      }
      if (typeof renderSectionFooter === "function") {
        const ftr = renderSectionFooter({ section });
        if (ftr) {
          out.push(
            React.isValidElement(ftr)
              ? React.cloneElement(ftr, { key: `__ftr_${secKey}` })
              : React.createElement(React.Fragment, { key: `__ftr_${secKey}` }, ftr)
          );
        }
      }
    }
    return out;
  }, [
    list,
    renderItem,
    renderSectionHeader,
    renderSectionFooter,
    keyExtractor,
    ListEmptyComponent,
    ItemSeparatorComponent,
  ]);

  const normStyle = normalizeStyle(
    [{ flexDirection: "column" }, style, contentContainerStyle],
    true
  );

  return React.createElement(
    "scroll",
    { style: normStyle, testId: testID },
    renderSlot(ListHeaderComponent),
    rendered,
    renderSlot(ListFooterComponent)
  );
});


export const Animated = {
  Value: AnimatedValue,
  ValueXY: AnimatedValueXY,
  Node: AnimatedNode,
  View: createAnimatedComponent(View),
  Text: createAnimatedComponent(Text),
  Image: createAnimatedComponent(Image),
  ScrollView: createAnimatedComponent(ScrollView),
  FlatList: createAnimatedComponent(FlatList),
  SectionList: createAnimatedComponent(SectionList),
  createAnimatedComponent,
  timing: runTimingAnimation,
  spring: runSpringAnimation,
  decay: (value, _config) => ({
    start(cb) {
      if (typeof cb === "function") cb({ finished: true });
    },
    stop() {},
    reset() {},
  }),
  parallel: makeParallelAnim,
  sequence: makeSequenceAnim,
  stagger: (_time, anims) => makeParallelAnim(anims),
  loop: (anim, config = {}) => {
    let stopped = false;
    const maxIter = config.iterations ?? -1;
    let count = 0;
    return {
      start(cb) {
        stopped = false;
        const again = () => {
          if (stopped || (maxIter >= 0 && count >= maxIter)) {
            if (typeof cb === "function") cb({ finished: !stopped });
            return;
          }
          count += 1;
          if (anim && typeof anim.start === "function") anim.start(again);
        };
        again();
      },
      stop() {
        stopped = true;
        if (anim && anim.stop) anim.stop();
      },
      reset() {
        this.stop();
      },
    };
  },
  delay: (ms) => ({
    start(cb) {
      setTimeout(() => cb && cb({ finished: true }), Math.max(0, Number(ms) || 0));
    },
    stop() {},
  }),
  event: () => () => {},
  add: (a, b) => new AnimatedValue((a?.__getValue?.() || 0) + (b?.__getValue?.() || 0)),
  subtract: (a, b) => new AnimatedValue((a?.__getValue?.() || 0) - (b?.__getValue?.() || 0)),
  multiply: (a, b) => new AnimatedValue((a?.__getValue?.() || 0) * (b?.__getValue?.() || 0)),
  divide: (a, b) => new AnimatedValue((a?.__getValue?.() || 0) / (b?.__getValue?.() || 1)),
  modulo: (a, m) => new AnimatedValue((a?.__getValue?.() || 0) % (m || 1)),
  diffClamp: (a) => a || new AnimatedValue(0),
};

// ── AppRegistry ───────────────────────────────────────────────────────────────

const registry = new Map();

export const AppRegistry = {
  registerComponent(appKey, getComponent) {
    registry.set(appKey, getComponent);
    return appKey;
  },
  getComponent(appKey) {
    return registry.get(appKey);
  },
  mountRegistered(appKey) {
    const getter = registry.get(appKey);
    if (!getter) {
      throw new Error(`AppRegistry: component "${appKey}" is not registered`);
    }
    return createExactRoot(getter());
  },
};

export default {
  AccessibilityInfo,
  ActionSheetIOS,
  ActivityIndicator,
  Alert,
  Animated,
  AppRegistry,
  AppState,
  Appearance,
  BackHandler,
  Button,
  DevSettings,
  DeviceEventEmitter,
  DeviceInfo,
  Dimensions,
  DrawerLayoutAndroid,
  DynamicColorIOS,
  Easing,
  FlatList,
  I18nManager,
  Image,
  ImageBackground,
  InputAccessoryView,
  InteractionManager,
  Keyboard,
  KeyboardAvoidingView,
  LayoutAnimation,
  Linking,
  Modal,
  NativeComponentRegistry,
  NativeEventEmitter,
  NativeModules,
  PanResponder,
  PermissionsAndroid,
  PixelRatio,
  Platform,
  PlatformColor,
  Pressable,
  PushNotificationIOS,
  RefreshControl,
  RootTagContext,
  SafeAreaView,
  ScrollView,
  SectionList,
  Share,
  StatusBar,
  StyleSheet,
  Switch,
  Text,
  TextInput,
  ToastAndroid,
  TouchableHighlight,
  TouchableNativeFeedback,
  TouchableOpacity,
  TouchableWithoutFeedback,
  TurboModuleRegistry,
  UIManager,
  Vibration,
  View,
  VirtualizedList,
  codegenNativeCommands,
  codegenNativeComponent,
  experimental_LayoutConformance,
  findNodeHandle,
  processColor,
  requireNativeComponent,
  useAnimatedValue,
  useColorScheme,
  useVerticalBarEdgeIOS,
  useWindowDimensions,
};
