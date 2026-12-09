// Shared FlatList benchmark app (100 or 500 rows) used for apples-to-apples
// comparison against Exact3 Contract CoreEngine.

import React, { memo, useCallback, useState } from "react";
import {
  AppRegistry,
  FlatList,
  Pressable,
  SafeAreaView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { recordComponentRender } from "./exact-reconciler.js";

interface RowItem {
  id: number;
  label: string;
  count: number;
}

const BenchRow = memo(function BenchRow(props: {
  item: RowItem;
  onBump: (id: number) => void;
}) {
  recordComponentRender();
  const { item, onBump } = props;
  return (
    <View testID={`row-${item.id}`} style={styles.row}>
      <Text testID={`row-text-${item.id}`} style={styles.label}>
        {item.label}: {item.count}
      </Text>
      <Pressable
        testID={`row-btn-${item.id}`}
        onPress={() => onBump(item.id)}
        style={styles.btn}
      >
        <Text style={styles.btnText}>+1</Text>
      </Pressable>
    </View>
  );
});

declare const __RN_BENCH_COUNT__: number;
const ROW_COUNT = typeof __RN_BENCH_COUNT__ === "number" ? __RN_BENCH_COUNT__ : 100;

function makeInitial(): RowItem[] {
  const items: RowItem[] = [];
  for (let i = 0; i < ROW_COUNT; i++) {
    items.push({ id: i, label: `Item ${i}`, count: 0 });
  }
  return items;
}

function RnBenchList() {
  recordComponentRender();
  const [items, setItems] = useState<RowItem[]>(makeInitial);

  const handleBump = useCallback((id: number) => {
    setItems((prev) =>
      prev.map((item) =>
        item.id === id ? { ...item, count: item.count + 1 } : item
      )
    );
  }, []);

  const renderItem = useCallback(
    ({ item }: { item: RowItem }) => <BenchRow item={item} onBump={handleBump} />,
    [handleBump]
  );

  const keyExtractor = useCallback((item: RowItem) => String(item.id), []);

  return (
    <SafeAreaView testID="bench-root" style={styles.root}>
      <FlatList
        testID="bench-list"
        data={items}
        renderItem={renderItem}
        keyExtractor={keyExtractor}
        contentContainerStyle={styles.list}
      />
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
    padding: 12,
  },
  list: {
    gap: 4,
  },
  row: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    padding: 8,
    borderWidth: 1,
    borderColor: "#e2e8f0",
  },
  label: {
    fontSize: 14,
    color: "#0f172a",
  },
  btn: {
    paddingHorizontal: 10,
    paddingVertical: 4,
    backgroundColor: "#e2e8f0",
    borderRadius: 6,
  },
  btnText: {
    fontSize: 13,
    color: "#0f172a",
  },
});

AppRegistry.registerComponent("RnBenchList", () => RnBenchList);
const root = AppRegistry.mountRegistered("RnBenchList");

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
export function getMetrics() {
  return JSON.stringify(root.getMetrics());
}
