# Navigation: a library with a screen for each book

Build a small library app whose every screen has its own address.

- Three books: `Atlas` (id 1), `Harbor` (id 2) and `Orchard` (id 3).
- The home screen is at `/`. It shows `heading` with the text `Library`, and
  a button `open-<id>` for each book, labelled with the book's title.
- A book's screen is at `/book/<id>`. It shows `title` with the book's title,
  a button `back` that returns to the screen before it, and a button `next`
  that shows the next book (after Orchard comes Atlas) *in place of* the
  current one, so that `back` from any book returns to the home screen.
- Opening `/book/2` directly shows Harbor's screen.
- An id that names no book shows `title` with `Not found`.
- The home screen shows `recent` with `Last opened: <title>` once a book's
  screen has been shown by a button press; before that, `recent` is absent.
