import {
  createContext,
  createExactRoot,
  memo,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  useRoute,
} from "exact-react";

interface Task {
  id: number;
  title: string;
  done: boolean;
}

type Filter = "all" | "active" | "done";

interface Theme {
  bg: string;
  surface: string;
  border: string;
  text: string;
  muted: string;
  accent: string;
  accentText: string;
  doneBg: string;
}

const LIGHT_THEME: Theme = {
  bg: "#f6f7fb",
  surface: "#ffffff",
  border: "#dfe3ec",
  text: "#111827",
  muted: "#64748b",
  accent: "#2563eb",
  accentText: "#ffffff",
  doneBg: "#ecfdf5",
};

const ThemeContext = createContext<Theme>(LIGHT_THEME);

const TaskRow = memo(function TaskRow(props: {
  task: Task;
  onToggle: (id: number) => void;
  onDelete: (id: number) => void;
}) {
  const theme = useContext(ThemeContext);
  const { task, onToggle, onDelete } = props;

  return (
    <box
      testId={`task-row-${task.id}`}
      style={{
        display: "flex",
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        padding: 12,
        gap: 10,
        backgroundColor: task.done ? theme.doneBg : theme.surface,
        borderWidth: 1,
        borderColor: theme.border,
        borderRadius: 10,
      }}
    >
      <pressable
        testId={`task-toggle-${task.id}`}
        label={task.done ? `Mark ${task.title} active` : `Complete ${task.title}`}
        onPress={() => onToggle(task.id)}
        style={{
          display: "flex",
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          flexGrow: 1,
        }}
      >
        <text
          style={{
            fontSize: 15,
            fontWeight: task.done ? 400 : 600,
            color: task.done ? theme.muted : theme.text,
          }}
        >
          {task.done ? "[x] " : "[ ] "}
          {task.title}
        </text>
      </pressable>
      <button
        testId={`task-delete-${task.id}`}
        onPress={() => onDelete(task.id)}
        style={{
          paddingLeft: 10,
          paddingRight: 10,
          paddingTop: 6,
          paddingBottom: 6,
          backgroundColor: "#fee2e2",
          borderRadius: 6,
        }}
      >
        Delete
      </button>
    </box>
  );
});

const INITIAL_TASKS: Task[] = [
  { id: 1, title: "Compile TSX to ibex3 bytecode", done: true },
  { id: 2, title: "Solve CSS Flexbox in CoreLayoutDriver", done: true },
  { id: 3, title: "Publish minimal exact-scene deltas", done: false },
];

function TaskApp() {
  const theme = useContext(ThemeContext);
  const { url, navigate } = useRoute();
  const [tasks, setTasks] = useState<Task[]>(INITIAL_TASKS);
  const [draft, setDraft] = useState<string>("");
  const [nextId, setNextId] = useState<number>(4);
  const [effectRuns, setEffectRuns] = useState<number>(0);

  const filter: Filter =
    url === "/active" ? "active" : url === "/done" ? "done" : "all";

  useEffect(() => {
    setEffectRuns((n) => n + 1);
  }, [tasks.length, filter]);

  const visibleTasks = useMemo(() => {
    if (filter === "active") return tasks.filter((t) => !t.done);
    if (filter === "done") return tasks.filter((t) => t.done);
    return tasks;
  }, [tasks, filter]);

  const remaining = useMemo(
    () => tasks.filter((t) => !t.done).length,
    [tasks]
  );

  const handleToggle = useCallback((id: number) => {
    setTasks((prev) =>
      prev.map((t) => (t.id === id ? { ...t, done: !t.done } : t))
    );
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

  return (
    <ThemeContext.Provider value={LIGHT_THEME}>
      <box
        testId="app-root"
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 14,
          padding: 18,
          backgroundColor: theme.bg,
          width: "100%",
        }}
      >
        <box
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 4,
          }}
        >
          <heading
            testId="app-title"
            level={1}
            style={{ fontSize: 22, fontWeight: 700, color: theme.text }}
          >
            React on Exact3 (ibex3)
          </heading>
          <text
            testId="summary-text"
            style={{ fontSize: 13, color: theme.muted }}
          >
            {remaining} remaining / {tasks.length} total (route: {url}, effects: {effectRuns})
          </text>
        </box>

        <box
          style={{
            display: "flex",
            flexDirection: "row",
            gap: 8,
            alignItems: "center",
          }}
        >
          <field
            testId="draft-input"
            value={draft}
            placeholder="Add a task..."
            onChange={setDraft}
            style={{
              flexGrow: 1,
              padding: 10,
              backgroundColor: theme.surface,
              borderWidth: 1,
              borderColor: theme.border,
              borderRadius: 8,
              fontSize: 15,
              color: theme.text,
            }}
          />
          <button
            testId="add-btn"
            onPress={handleAdd}
            style={{
              paddingLeft: 14,
              paddingRight: 14,
              paddingTop: 10,
              paddingBottom: 10,
              backgroundColor: theme.accent,
              borderRadius: 8,
            }}
          >
            Add
          </button>
        </box>

        <box
          style={{
            display: "flex",
            flexDirection: "row",
            gap: 8,
          }}
        >
          {(["all", "active", "done"] as Filter[]).map((tab) => {
            const active = filter === tab;
            const targetUrl = tab === "all" ? "/" : `/${tab}`;
            return (
              <button
                key={tab}
                testId={`filter-${tab}`}
                onPress={() => navigate(targetUrl)}
                style={{
                  paddingLeft: 12,
                  paddingRight: 12,
                  paddingTop: 6,
                  paddingBottom: 6,
                  backgroundColor: active ? theme.accent : theme.surface,
                  borderWidth: 1,
                  borderColor: active ? theme.accent : theme.border,
                  borderRadius: 999,
                }}
              >
                {tab}
              </button>
            );
          })}
        </box>

        <box
          testId="task-list"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
          }}
        >
          {visibleTasks.length === 0 ? (
            <box
              testId="empty-state"
              style={{
                padding: 20,
                backgroundColor: theme.surface,
                borderWidth: 1,
                borderColor: theme.border,
                borderRadius: 10,
              }}
            >
              <text style={{ fontSize: 14, color: theme.muted }}>
                No tasks in this view.
              </text>
            </box>
          ) : (
            visibleTasks.map((task) => (
              <TaskRow
                key={task.id}
                task={task}
                onToggle={handleToggle}
                onDelete={handleDelete}
              />
            ))
          )}
        </box>
      </box>
    </ThemeContext.Provider>
  );
}

const root = createExactRoot(TaskApp);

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
