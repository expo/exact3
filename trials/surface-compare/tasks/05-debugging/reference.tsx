type Item = { name: string; price: number };

function App() {
  const items = state<Item[]>([]);
  const message = state("");

  function add(name: string, price: number) {
    const next = items.concat([{ name, price } as Item]);
    items = next;
    message = `Added ${name} (${next.length} items)`;
  }
  function clear() {
    items = [];
    message = "Cart cleared";
  }

  return (
    <column gap={8} padding={16}>
      <button onPress={() => add("Tea", 3)} testId="add-tea">Add tea</button>
      <button onPress={() => add("Cake", 5)} testId="add-cake">Add cake</button>
      <text testId="count">{`${items.length} items`}</text>
      <text testId="total">Total: {sum(items.map((i) => i.price))}</text>
      <text role="status" testId="message">{message}</text>
      <button onPress={clear} testId="clear">Clear</button>
    </column>
  );
}
