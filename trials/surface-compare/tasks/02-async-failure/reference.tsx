type Note = { id: string; text: string };

function App() {
  const draft = state("");
  const notes = resource<Note[]>(loadNotes());
  const added = mutation<Note>({ refreshes: [notes], then: saved });

  function setDraft(value: string) {
    draft = value;
  }
  function add() {
    if (draft.trim() !== "") {
      send(added, addNote(draft.trim()));
    }
  }
  function saved() {
    draft = "";
  }
  function retry() {
    refresh(notes);
  }

  return (
    <column gap={8} padding={16}>
      {failed(notes) ? (
        <>
          <text role="alert" testId="load-error">Could not load notes.</text>
          <button onPress={retry} testId="retry">Retry</button>
        </>
      ) : (
        notes.map((n) => <text key={n.id} testId={`note-${n.id}`}>{n.text}</text>)
      )}
      <input value={draft} onInput={setDraft} aria-label="New note" testId="draft" />
      <button onPress={add} testId="add">Add</button>
      {failed(added) && <text role="alert" testId="save-error">Could not save. Try again.</text>}
    </column>
  );
}
