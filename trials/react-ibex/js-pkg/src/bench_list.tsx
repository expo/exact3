import React, { memo, useCallback, useState } from "react";
import { createExactRoot, recordComponentRender } from "./exact-reconciler.js";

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
    <box
      testId={`row-${item.id}`}
      style={{
        display: "flex",
        flexDirection: "row",
        justifyContent: "space-between",
        alignItems: "center",
        padding: 8,
        borderWidth: 1,
        borderColor: "#e2e8f0",
      }}
    >
      <text testId={`row-text-${item.id}`} style={{ fontSize: 14, color: "#0f172a" }}>
        {item.label}: {item.count}
      </text>
      <button testId={`row-btn-${item.id}`} onPress={() => onBump(item.id)}>
        +1
      </button>
    </box>
  );
});

function makeInitial(): RowItem[] {
  const items: RowItem[] = [];
  for (let i = 0; i < 100; i++) {
    items.push({ id: i, label: `Item ${i}`, count: 0 });
  }
  return items;
}

function BenchListApp() {
  recordComponentRender();
  const [items, setItems] = useState<RowItem[]>(makeInitial);

  const handleBump = useCallback((id: number) => {
    setItems((prev) =>
      prev.map((item) =>
        item.id === id ? { ...item, count: item.count + 1 } : item
      )
    );
  }, []);

  return (
    <box
      testId="bench-root"
      style={{ display: "flex", flexDirection: "column", gap: 4, padding: 12, width: "100%" }}
    >
      {items.map((item) => (
        <BenchRow key={item.id} item={item} onBump={handleBump} />
      ))}
    </box>
  );
}

const root = createExactRoot(BenchListApp);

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
