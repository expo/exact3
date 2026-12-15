const key = "dev.exact.stocktake.v1";

export async function tally({ code, change }) {
  if (change !== "list" && !/^[a-zA-Z0-9._-]{1,48}$/.test(code)) {
    throw new Error("Invalid product code");
  }
  if (!["list", "add", "remove"].includes(change)) throw new Error("Unknown stock change");
  const update = () => {
    const counts = new Map(JSON.parse(localStorage.getItem(key) ?? "[]"));
    const before = counts.get(code) ?? 0;
    const quantity = change === "list" ? 0 : Math.max(0, before + (change === "add" ? 1 : -1));
    if (before !== quantity) {
      if (quantity) counts.set(code, quantity);
      else counts.delete(code);
      localStorage.setItem(key, JSON.stringify([...counts]));
    }
    return {
      code,
      quantity: String(quantity),
      total: String([...counts.values()].reduce((a, b) => a + b, 0)),
      summary: [...counts.keys()].sort().map(id => id + "  ·  " + counts.get(id)).join("\n"),
    };
  };
  return navigator.locks ? navigator.locks.request(key, update) : update();
}
