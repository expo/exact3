type Book = { id: string; title: string };

const nav = defineRoutes({
  home: "/",
  book: "/book/:id",
});

function titleOf(books: Book[], id: string): string {
  return first(books.filter((b) => b.id === id))?.title ?? "Not found";
}

function after(id: string): string {
  return id === "1" ? "2" : id === "2" ? "3" : "1";
}

function App() {
  const books = state<Book[]>([
    { id: "1", title: "Atlas" },
    { id: "2", title: "Harbor" },
    { id: "3", title: "Orchard" },
  ]);
  const recent = state("");
  const screen = top(nav);

  function open(id: string) {
    nav = push(nav, path("book", id));
    recent = titleOf(books, id);
  }
  function next() {
    const id = after(screen.params.id);
    nav = replace(nav, path("book", id));
    recent = titleOf(books, id);
  }
  function back() {
    nav = back(nav);
  }

  return (
    <column gap={8} padding={16}>
      {screen.name === "home" ? (
        <>
          <text testId="heading">Library</text>
          {recent !== "" && <text testId="recent">Last opened: {recent}</text>}
          {books.map((b) => (
            <button key={b.id} onPress={() => open(b.id)} testId={`open-${b.id}`}>
              {b.title}
            </button>
          ))}
        </>
      ) : (
        <>
          <text testId="title">{titleOf(books, screen.params.id)}</text>
          <button onPress={next} testId="next">Next</button>
          <button onPress={back} testId="back">Back</button>
        </>
      )}
    </column>
  );
}
