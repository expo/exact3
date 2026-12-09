// Idiomatic React Native application running unmodified on Exact3 via the `react-native`
// compatibility layer + React 19 + react-reconciler (Mutation Mode) + ibex3.

import React, { memo, useCallback, useEffect, useMemo, useState } from "react";
import {
  AppRegistry,
  Button,
  Dimensions,
  FlatList,
  Platform,
  Pressable,
  SafeAreaView,
  StyleSheet,
  Switch,
  Text,
  TextInput,
  View,
  __exactNotifyResize,
} from "react-native";
import { recordComponentRender } from "./exact-reconciler.js";

interface Task {
  id: number;
  title: string;
  done: boolean;
}

type Filter = "all" | "active" | "done";

const TaskRow = memo(function TaskRow(props: {
  item: Task;
  onToggle: (id: number) => void;
  onDelete: (id: number) => void;
}) {
  recordComponentRender();
  const { item, onToggle, onDelete } = props;
  return (
    <View testID={`task-row-${item.id}`} style={[styles.row, item.done && styles.rowDone]}>
      <Pressable
        testID={`task-toggle-${item.id}`}
        accessibilityLabel={item.done ? `Reopen ${item.title}` : `Complete ${item.title}`}
        onPress={() => onToggle(item.id)}
        style={styles.rowMain}
      >
        <Text style={[styles.rowTitle, item.done && styles.rowTitleDone]}>
          {item.done ? "[x] " : "[ ] "}
          {item.title}
        </Text>
      </Pressable>
      <Pressable
        testID={`task-delete-${item.id}`}
        onPress={() => onDelete(item.id)}
        style={styles.deleteBtn}
      >
        <Text style={styles.deleteLabel}>Delete</Text>
      </Pressable>
    </View>
  );
});

const INITIAL_TASKS: Task[] = [
  { id: 1, title: "Import from 'react-native'", done: true },
  { id: 2, title: "StyleSheet + FlatList + Switch", done: true },
  { id: 3, title: "Measure against Contract CoreEngine", done: false },
];

function RnTaskApp() {
  recordComponentRender();
  const [tasks, setTasks] = useState<Task[]>(INITIAL_TASKS);
  const [draft, setDraft] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [compact, setCompact] = useState(false);
  const [nextId, setNextId] = useState(4);
  const [winWidth, setWinWidth] = useState(() => Dimensions.get("window").width);

  useEffect(() => {
    const sub = Dimensions.addEventListener("change", ({ window }) => {
      setWinWidth(window.width);
    });
    return () => sub.remove();
  }, []);

  const visible = useMemo(() => {
    if (filter === "active") return tasks.filter((t) => !t.done);
    if (filter === "done") return tasks.filter((t) => t.done);
    return tasks;
  }, [tasks, filter]);

  const remaining = useMemo(() => tasks.filter((t) => !t.done).length, [tasks]);

  const handleToggle = useCallback((id: number) => {
    setTasks((prev) => prev.map((t) => (t.id === id ? { ...t, done: !t.done } : t)));
  }, []);

  const handleDelete = useCallback((id: number) => {
    setTasks((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const handleAdd = useCallback(() => {
    const trimmed = draft.trim();
    if (!trimmed) return;
    setTasks((prev) => [...prev, { id: nextId, title: trimmed, done: false }]);
    setNextId((id) => id + 1);
    setDraft("");
  }, [draft, nextId]);

  const renderItem = useCallback(
    ({ item }: { item: Task }) => (
      <TaskRow item={item} onToggle={handleToggle} onDelete={handleDelete} />
    ),
    [handleToggle, handleDelete]
  );

  const keyExtractor = useCallback((item: Task) => String(item.id), []);

  const platformBadge = Platform.select({
    ios: "iOS / Exact3",
    android: "Android / Exact3",
    default: "Exact3",
  });

  return (
    <SafeAreaView testID="rn-root" style={[styles.screen, compact && styles.screenCompact]}>
      <View style={styles.header}>
        <Text testID="rn-title" accessibilityRole="header" style={styles.title}>
          React Native on Exact3 ({platformBadge})
        </Text>
        <View style={styles.metaRow}>
          <Text testID="rn-summary" style={styles.subtitle}>
            {remaining} left / {tasks.length} total • {winWidth}pt • React {React.version}
          </Text>
          <Switch testID="compact-switch" value={compact} onValueChange={setCompact} />
        </View>
      </View>

      <View style={styles.composer}>
        <TextInput
          testID="draft-input"
          value={draft}
          placeholder="Add RN task..."
          onChangeText={setDraft}
          style={styles.input}
        />
        <Button testID="add-btn" title="Add" color="#2563eb" onPress={handleAdd} />
      </View>

      <View style={styles.tabs}>
        {(["all", "active", "done"] as Filter[]).map((tab) => {
          const active = filter === tab;
          return (
            <Pressable
              key={tab}
              testID={`filter-${tab}`}
              onPress={() => setFilter(tab)}
              style={[styles.tab, active && styles.tabActive]}
            >
              <Text style={[styles.tabText, active && styles.tabTextActive]}>{tab}</Text>
            </Pressable>
          );
        })}
      </View>

      <FlatList
        testID="task-list"
        data={visible}
        renderItem={renderItem}
        keyExtractor={keyExtractor}
        contentContainerStyle={styles.listContent}
        ListEmptyComponent={
          <View testID="empty-state" style={styles.emptyBox}>
            <Text style={styles.subtitle}>No tasks here.</Text>
          </View>
        }
      />
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  screen: {
    flex: 1,
    padding: 16,
    gap: 12,
    backgroundColor: "#f6f7fb",
  },
  screenCompact: {
    padding: 8,
    gap: 6,
  },
  header: {
    gap: 4,
  },
  title: {
    fontSize: 20,
    fontWeight: "700",
    color: "#111827",
  },
  metaRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  subtitle: {
    fontSize: 13,
    color: "#64748b",
  },
  composer: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  input: {
    flex: 1,
    padding: 10,
    backgroundColor: "#ffffff",
    borderWidth: 1,
    borderColor: "#dfe3ec",
    borderRadius: 8,
    fontSize: 15,
    color: "#111827",
  },
  tabs: {
    flexDirection: "row",
    gap: 8,
  },
  tab: {
    paddingHorizontal: 12,
    paddingVertical: 6,
    borderRadius: 999,
    borderWidth: 1,
    borderColor: "#dfe3ec",
    backgroundColor: "#ffffff",
  },
  tabActive: {
    backgroundColor: "#2563eb",
    borderColor: "#2563eb",
  },
  tabText: {
    fontSize: 13,
    color: "#111827",
  },
  tabTextActive: {
    color: "#ffffff",
    fontWeight: "600",
  },
  listContent: {
    gap: 8,
  },
  row: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    padding: 12,
    gap: 10,
    backgroundColor: "#ffffff",
    borderWidth: 1,
    borderColor: "#dfe3ec",
    borderRadius: 10,
  },
  rowDone: {
    backgroundColor: "#ecfdf5",
  },
  rowMain: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
  },
  rowTitle: {
    fontSize: 15,
    fontWeight: "600",
    color: "#111827",
  },
  rowTitleDone: {
    fontWeight: "400",
    color: "#64748b",
  },
  deleteBtn: {
    paddingHorizontal: 10,
    paddingVertical: 6,
    backgroundColor: "#fee2e2",
    borderRadius: 6,
  },
  deleteLabel: {
    fontSize: 13,
    color: "#991b1b",
  },
  emptyBox: {
    padding: 20,
    backgroundColor: "#ffffff",
    borderRadius: 10,
    borderWidth: 1,
    borderColor: "#dfe3ec",
  },
});

AppRegistry.registerComponent("RnTaskApp", () => RnTaskApp);
const root = AppRegistry.mountRegistered("RnTaskApp");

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
