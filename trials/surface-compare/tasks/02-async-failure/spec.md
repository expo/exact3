# Asynchronous failure: notes that load and save over a network that fails

Build a list of notes kept on a server.

- At launch the app reads the notes with `loadNotes()`, which answers a list
  of records: `id` (a string) and `text` (a string). Each note shows as
  `note-<id>` with its text.
- If that read fails, `load-error` shows `Could not load notes.` with a
  button `retry`; pressing it reads the notes again, and on success the
  notes show and the error is gone.
- A text field `draft`, labelled `New note`, and a button `add`. Pressing
  `add` with a draft that is not blank once trimmed sends
  `addNote(<trimmed draft>)`, which answers the new note; once it lands the
  list is read again, so the new note shows, and the draft is emptied.
- If the save fails, `save-error` shows `Could not save. Try again.`, the
  draft keeps its text, and pressing `add` again retries; a later success
  removes the error.
