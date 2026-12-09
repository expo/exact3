// RNTester Explorer App running on React 19 + react-reconciler (Mutation Mode) + ibex3
// over the Exact3 `react-native` compatibility layer.

import React, { memo, useCallback, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Animated,
  Appearance,
  AppRegistry,
  Button,
  FlatList,
  Image,
  Modal,
  PixelRatio,
  Platform,
  Pressable,
  SafeAreaView,
  ScrollView,
  SectionList,
  StatusBar,
  StyleSheet,
  Switch,
  Text,
  TextInput,
  TouchableOpacity,
  View,
  useColorScheme,
  useWindowDimensions,
  __exactNotifyResize,
} from "react-native";

interface ExampleDef {
  id: string;
  title: string;
  description: string;
  category: "components" | "apis";
  render: () => React.ReactElement;
}

// ── 1. ViewExample ────────────────────────────────────────────────────────────

function ViewExample() {
  const [dir, setDir] = useState<"row" | "column">("row");
  return (
    <View testID="ex-view" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>Flexbox Layout & Borders</Text>
      <Button
        testID="ex-view-toggle-dir"
        title={`Direction: ${dir}`}
        onPress={() => setDir((d) => (d === "row" ? "column" : "row"))}
      />
      <View
        testID="ex-view-stage"
        style={[styles.stageBox, { flexDirection: dir, justifyContent: "space-between", gap: 8 }]}
      >
        <View style={[styles.swatch, { backgroundColor: "#3b82f6" }]}>
          <Text style={styles.swatchText}>A</Text>
        </View>
        <View style={[styles.swatch, { backgroundColor: "#10b981" }]}>
          <Text style={styles.swatchText}>B</Text>
        </View>
        <View style={[styles.swatch, { backgroundColor: "#f59e0b" }]}>
          <Text style={styles.swatchText}>C</Text>
        </View>
      </View>
    </View>
  );
}

// ── 2. TextExample ────────────────────────────────────────────────────────────

function TextExample() {
  const [size, setSize] = useState(16);
  return (
    <View testID="ex-text" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>Typography & Weights</Text>
      <Text testID="ex-text-sample" style={{ fontSize: size, fontWeight: "700", color: "#1d4ed8" }}>
        Dynamic font size: {size}pt
      </Text>
      <Text style={{ fontSize: 13, color: "#475569" }}>
        Regular 400 • Medium 500 • Bold 700 rendered via exact-scene Text + Font rows.
      </Text>
      <View style={styles.rowGap}>
        <Button testID="ex-text-inc" title="Larger (+2pt)" onPress={() => setSize((s) => s + 2)} />
        <Button testID="ex-text-reset" title="Reset" color="#64748b" onPress={() => setSize(16)} />
      </View>
    </View>
  );
}

// ── 3. TextInputExample ───────────────────────────────────────────────────────

function TextInputExample() {
  const [text, setText] = useState("Hello RNTester");
  const [submitted, setSubmitted] = useState("");
  return (
    <View testID="ex-textinput" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>Controlled TextInput</Text>
      <TextInput
        testID="ex-input-field"
        value={text}
        placeholder="Type something..."
        onChangeText={setText}
        onSubmitEditing={() => setSubmitted(text)}
        style={styles.input}
      />
      <Text testID="ex-input-status" style={styles.muted}>
        Length: {text.length} • Submitted: {submitted || "(none)"}
      </Text>
      <Button testID="ex-input-clear" title="Clear" color="#ef4444" onPress={() => setText("")} />
    </View>
  );
}

// ── 4. PressableExample ───────────────────────────────────────────────────────

function PressableExample() {
  const [taps, setTaps] = useState(0);
  const [disabled, setDisabled] = useState(false);
  return (
    <View testID="ex-pressable" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>Pressable & TouchableOpacity</Text>
      <Text testID="ex-pressable-count" style={styles.valueText}>
        Press count: {taps}
      </Text>
      <Pressable
        testID="ex-pressable-btn"
        disabled={disabled}
        onPress={() => setTaps((n) => n + 1)}
        style={({ pressed }) => [
          styles.primaryBtn,
          disabled && { backgroundColor: "#94a3b8" },
          pressed && { backgroundColor: "#1d4ed8" },
        ]}
      >
        <Text style={styles.primaryBtnText}>{disabled ? "Disabled" : "Tap Pressable"}</Text>
      </Pressable>
      <TouchableOpacity
        testID="ex-touchable-toggle"
        onPress={() => setDisabled((d) => !d)}
        style={styles.secondaryBtn}
      >
        <Text style={styles.secondaryBtnText}>
          {disabled ? "Enable Pressable" : "Disable Pressable"}
        </Text>
      </TouchableOpacity>
    </View>
  );
}

// ── 5. SwitchAndControlsExample ───────────────────────────────────────────────

function SwitchExample() {
  const [wifi, setWifi] = useState(true);
  const [bt, setBt] = useState(false);
  return (
    <View testID="ex-switch" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>Switch, Image & ActivityIndicator</Text>
      <View style={styles.settingRow}>
        <Text style={styles.label}>Wi-Fi ({wifi ? "ON" : "OFF"})</Text>
        <Switch testID="ex-switch-wifi" value={wifi} onValueChange={setWifi} />
      </View>
      <View style={styles.settingRow}>
        <Text style={styles.label}>Bluetooth ({bt ? "ON" : "OFF"})</Text>
        <Switch testID="ex-switch-bt" value={bt} onValueChange={setBt} />
      </View>
      <View style={styles.rowGap}>
        <Image
          testID="ex-image"
          source={{ uri: "exact://icon/rntester" }}
          accessibilityLabel="RN Icon"
          style={{ width: 56, height: 36 }}
        />
        <ActivityIndicator testID="ex-spinner" size="small" color="#2563eb" />
      </View>
    </View>
  );
}

// ── 6. FlatListExample ────────────────────────────────────────────────────────

interface ListRowData {
  id: number;
  title: string;
  likes: number;
}

const FlatListRow = memo(function FlatListRow(props: {
  item: ListRowData;
  onLike: (id: number) => void;
}) {
  const { item, onLike } = props;
  return (
    <View testID={`ex-flat-row-${item.id}`} style={styles.listRow}>
      <Text testID={`ex-flat-label-${item.id}`} style={styles.label}>
        {item.title} ({item.likes})
      </Text>
      <Pressable
        testID={`ex-flat-like-${item.id}`}
        onPress={() => onLike(item.id)}
        style={styles.chip}
      >
        <Text style={styles.chipText}>+1</Text>
      </Pressable>
    </View>
  );
});

function FlatListExample() {
  const [items, setItems] = useState<ListRowData[]>(() =>
    Array.from({ length: 12 }, (_, i) => ({ id: i + 1, title: `Row #${i + 1}`, likes: 0 }))
  );
  const handleLike = useCallback((id: number) => {
    setItems((prev) => prev.map((r) => (r.id === id ? { ...r, likes: r.likes + 1 } : r)));
  }, []);
  const renderItem = useCallback(
    ({ item }: { item: ListRowData }) => <FlatListRow item={item} onLike={handleLike} />,
    [handleLike]
  );
  return (
    <View testID="ex-flatlist" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>FlatList (12 memoized rows)</Text>
      <FlatList
        testID="ex-flatlist-list"
        data={items}
        renderItem={renderItem}
        keyExtractor={(r: ListRowData) => String(r.id)}
        contentContainerStyle={{ gap: 6 }}
      />
    </View>
  );
}

// ── 7. SectionListExample ─────────────────────────────────────────────────────

function SectionListExample() {
  const sections = useMemo(
    () => [
      { title: "Core Views", data: ["View", "Text", "ScrollView"] },
      { title: "Controls", data: ["Pressable", "TextInput", "Switch"] },
    ],
    []
  );
  return (
    <View testID="ex-sectionlist" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>SectionList</Text>
      <SectionList
        testID="ex-sectionlist-list"
        sections={sections}
        keyExtractor={(item: string) => item}
        renderSectionHeader={({ section }: { section: { title: string } }) => (
          <View style={styles.secHeader}>
            <Text style={styles.secHeaderText}>{section.title}</Text>
          </View>
        )}
        renderItem={({ item }: { item: string }) => (
          <View style={styles.listRow}>
            <Text style={styles.label}>{item}</Text>
          </View>
        )}
        contentContainerStyle={{ gap: 4 }}
      />
    </View>
  );
}

// ── 8. ModalExample ───────────────────────────────────────────────────────────

function ModalExample() {
  const [open, setOpen] = useState(false);
  return (
    <View testID="ex-modal" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>Modal & Alert</Text>
      <View style={styles.rowGap}>
        <Button testID="ex-modal-open" title="Open Modal" onPress={() => setOpen(true)} />
        <Button
          testID="ex-alert-btn"
          title="Show Alert"
          color="#64748b"
          onPress={() => Alert.alert("RNTester", "Alert API bridged to Exact3")}
        />
      </View>
      <Modal testID="ex-modal-dialog" visible={open}>
        <Text style={styles.sectionTitle}>Modal Content</Text>
        <Text style={styles.muted}>Rendered as a native Exact3 scene subtree.</Text>
        <Button testID="ex-modal-close" title="Close" onPress={() => setOpen(false)} />
      </Modal>
    </View>
  );
}

// ── 9. AnimatedExample ────────────────────────────────────────────────────────

function AnimatedExample() {
  const progress = useRef(new Animated.Value(0.25)).current;
  const [step, setStep] = useState(25);
  const barWidth = progress.interpolate({ inputRange: [0, 1], outputRange: [40, 300] });

  const advance = () => {
    const next = step >= 100 ? 25 : step + 25;
    setStep(next);
    Animated.timing(progress, { toValue: next / 100, duration: 180 }).start();
  };

  return (
    <View testID="ex-animated" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>Animated.Value & interpolate</Text>
      <Text testID="ex-animated-pct" style={styles.muted}>
        Progress: {step}%
      </Text>
      <View style={styles.track}>
        <Animated.View
          testID="ex-animated-bar"
          style={{ width: barWidth, height: 18, backgroundColor: "#2563eb", borderRadius: 6 }}
        />
      </View>
      <Button testID="ex-animated-step" title="Animate +25%" onPress={advance} />
    </View>
  );
}

// ── 10. Platform & Appearance API Example ─────────────────────────────────────

function AppearanceExample() {
  const scheme = useColorScheme();
  const dims = useWindowDimensions();
  return (
    <View testID="ex-appearance" style={styles.exampleBox}>
      <Text style={styles.sectionTitle}>Appearance, Dimensions & Platform</Text>
      <Text testID="ex-appearance-info" style={styles.label}>
        OS: {Platform.OS} {Platform.Version} • Scheme: {scheme} • {dims.width}×{dims.height} @{PixelRatio.get()}x
      </Text>
      <Button
        testID="ex-appearance-toggle"
        title={`Switch to ${scheme === "dark" ? "light" : "dark"}`}
        onPress={() => Appearance.setColorScheme(scheme === "dark" ? "light" : "dark")}
      />
    </View>
  );
}

const EXAMPLES: ExampleDef[] = [
  { id: "view", title: "View", description: "Flexbox containers, borders, gaps", category: "components", render: () => <ViewExample /> },
  { id: "text", title: "Text", description: "Typography, weights, dynamic sizing", category: "components", render: () => <TextExample /> },
  { id: "textinput", title: "TextInput", description: "Controlled input & submit events", category: "components", render: () => <TextInputExample /> },
  { id: "pressable", title: "Pressable", description: "Pressable, TouchableOpacity, disabled", category: "components", render: () => <PressableExample /> },
  { id: "switch", title: "Switch & Image", description: "Switch, Image, ActivityIndicator", category: "components", render: () => <SwitchExample /> },
  { id: "flatlist", title: "FlatList", description: "Keyed memoized list updates", category: "components", render: () => <FlatListExample /> },
  { id: "sectionlist", title: "SectionList", description: "Grouped sections with headers", category: "components", render: () => <SectionListExample /> },
  { id: "modal", title: "Modal & Alert", description: "Overlay modal & Alert API", category: "apis", render: () => <ModalExample /> },
  { id: "animated", title: "Animated", description: "Animated.Value, timing, interpolate", category: "apis", render: () => <AnimatedExample /> },
  { id: "appearance", title: "Appearance & Dimensions", description: "useColorScheme, useWindowDimensions", category: "apis", render: () => <AppearanceExample /> },
];

// ── RNTester Root Shell ───────────────────────────────────────────────────────

function RNTesterApp() {
  const scheme = useColorScheme();
  const isDark = scheme === "dark";
  const [tab, setTab] = useState<"components" | "apis">("components");
  const [query, setQuery] = useState("");
  const [activeId, setActiveId] = useState<string | null>(null);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return EXAMPLES.filter(
      (ex) =>
        ex.category === tab &&
        (!q || ex.title.toLowerCase().includes(q) || ex.description.toLowerCase().includes(q))
    );
  }, [tab, query]);

  const activeExample = useMemo(
    () => (activeId ? EXAMPLES.find((e) => e.id === activeId) || null : null),
    [activeId]
  );

  const bg = isDark ? "#0f172a" : "#f6f7fb";
  const fg = isDark ? "#f8fafc" : "#111827";
  const cardBg = isDark ? "#1e293b" : "#ffffff";
  const border = isDark ? "#334155" : "#dfe3ec";

  return (
    <SafeAreaView testID="rntester-root" style={[styles.screen, { backgroundColor: bg }]}>
      <StatusBar barStyle={isDark ? "light-content" : "dark-content"} />

      <View style={styles.topBar}>
        <Text testID="rntester-header" accessibilityRole="header" style={[styles.headerTitle, { color: fg }]}>
          {activeExample ? activeExample.title : `RNTester • React ${React.version}`}
        </Text>
        {activeExample ? (
          <Button testID="rntester-back" title="Back" color="#64748b" onPress={() => setActiveId(null)} />
        ) : (
          <Pressable
            testID="rntester-theme-btn"
            onPress={() => Appearance.setColorScheme(isDark ? "light" : "dark")}
            style={[styles.chip, { backgroundColor: cardBg, borderColor: border, borderWidth: 1 }]}
          >
            <Text style={{ fontSize: 12, color: fg }}>{isDark ? "Light" : "Dark"}</Text>
          </Pressable>
        )}
      </View>

      {activeExample ? (
        <ScrollView testID="rntester-detail" contentContainerStyle={{ gap: 12 }}>
          {activeExample.render()}
        </ScrollView>
      ) : (
        <View style={{ flex: 1, gap: 10 }}>
          <TextInput
            testID="rntester-search"
            value={query}
            placeholder="Search RNTester examples..."
            onChangeText={setQuery}
            style={[styles.input, { backgroundColor: cardBg, borderColor: border, color: fg }]}
          />

          <View style={styles.rowGap}>
            <Pressable
              testID="tab-components"
              onPress={() => setTab("components")}
              style={[styles.tabBtn, tab === "components" && styles.tabBtnActive]}
            >
              <Text style={[styles.tabLabel, tab === "components" && styles.tabLabelActive]}>
                Components (7)
              </Text>
            </Pressable>
            <Pressable
              testID="tab-apis"
              onPress={() => setTab("apis")}
              style={[styles.tabBtn, tab === "apis" && styles.tabBtnActive]}
            >
              <Text style={[styles.tabLabel, tab === "apis" && styles.tabLabelActive]}>
                APIs (3)
              </Text>
            </Pressable>
          </View>

          <FlatList
            testID="rntester-list"
            data={filtered}
            keyExtractor={(ex: ExampleDef) => ex.id}
            contentContainerStyle={{ gap: 8 }}
            renderItem={({ item }: { item: ExampleDef }) => (
              <Pressable
                testID={`open-example-${item.id}`}
                onPress={() => setActiveId(item.id)}
                style={[styles.exampleCard, { backgroundColor: cardBg, borderColor: border }]}
              >
                <Text style={[styles.cardTitle, { color: fg }]}>{item.title}</Text>
                <Text style={styles.muted}>{item.description}</Text>
              </Pressable>
            )}
            ListEmptyComponent={
              <View style={[styles.exampleCard, { backgroundColor: cardBg, borderColor: border }]}>
                <Text style={styles.muted}>No matching examples.</Text>
              </View>
            }
          />
        </View>
      )}
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, padding: 16, gap: 12 },
  topBar: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 },
  headerTitle: { fontSize: 20, fontWeight: "700" },
  input: {
    padding: 10,
    backgroundColor: "#ffffff",
    borderWidth: 1,
    borderColor: "#dfe3ec",
    borderRadius: 8,
    fontSize: 15,
    color: "#111827",
  },
  rowGap: { flexDirection: "row", alignItems: "center", gap: 8 },
  tabBtn: {
    paddingHorizontal: 12,
    paddingVertical: 7,
    borderRadius: 999,
    borderWidth: 1,
    borderColor: "#cbd5e1",
    backgroundColor: "#ffffff",
  },
  tabBtnActive: { backgroundColor: "#2563eb", borderColor: "#2563eb" },
  tabLabel: { fontSize: 13, fontWeight: "600", color: "#334155" },
  tabLabelActive: { color: "#ffffff" },
  exampleCard: { padding: 12, borderRadius: 10, borderWidth: 1, gap: 3 },
  cardTitle: { fontSize: 15, fontWeight: "600" },
  exampleBox: {
    padding: 14,
    backgroundColor: "#ffffff",
    borderRadius: 12,
    borderWidth: 1,
    borderColor: "#dfe3ec",
    gap: 10,
  },
  sectionTitle: { fontSize: 16, fontWeight: "700", color: "#0f172a" },
  label: { fontSize: 14, color: "#0f172a" },
  muted: { fontSize: 12, color: "#64748b" },
  valueText: { fontSize: 15, fontWeight: "600", color: "#1d4ed8" },
  stageBox: { padding: 10, backgroundColor: "#f1f5f9", borderRadius: 8 },
  swatch: { paddingHorizontal: 18, paddingVertical: 12, borderRadius: 8, alignItems: "center" },
  swatchText: { fontSize: 14, fontWeight: "700", color: "#ffffff" },
  primaryBtn: { padding: 12, borderRadius: 8, backgroundColor: "#2563eb", alignItems: "center" },
  primaryBtnText: { fontSize: 14, fontWeight: "600", color: "#ffffff" },
  secondaryBtn: { padding: 10, borderRadius: 8, backgroundColor: "#e2e8f0", alignItems: "center" },
  secondaryBtnText: { fontSize: 13, fontWeight: "600", color: "#0f172a" },
  settingRow: { flexDirection: "row", alignItems: "center", justifyContent: "space-between" },
  listRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    padding: 10,
    backgroundColor: "#f8fafc",
    borderRadius: 8,
    borderWidth: 1,
    borderColor: "#e2e8f0",
  },
  secHeader: { paddingHorizontal: 8, paddingVertical: 5, backgroundColor: "#e2e8f0", borderRadius: 6 },
  secHeaderText: { fontSize: 12, fontWeight: "700", color: "#334155" },
  chip: { paddingHorizontal: 10, paddingVertical: 5, borderRadius: 999, backgroundColor: "#dbeafe" },
  chipText: { fontSize: 12, fontWeight: "600", color: "#1d4ed8" },
  track: { padding: 4, backgroundColor: "#e2e8f0", borderRadius: 8 },
});

AppRegistry.registerComponent("RNTesterApp", () => RNTesterApp);
const root = AppRegistry.mountRegistered("RNTesterApp");

export const reactVersion = React.version;
export function mount(url: string) {
  return root.mount(url);
}
export function navigate(url: string) {
  return root.navigate(url);
}
export function dispatch(nodeId: number, eventKind: string, payload: string) {
  return root.dispatch(nodeId, eventKind, payload);
}
export function onResize(width: number, height: number) {
  __exactNotifyResize(width, height);
}
export function getMetrics() {
  return JSON.stringify(root.getMetrics());
}
