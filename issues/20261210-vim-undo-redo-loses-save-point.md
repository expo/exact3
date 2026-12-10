# Undoing to the saved contents still blocks Vim’s quit command

**Open · P2 · terminal Vim**

Reviewed at `c8fd61b7eb`. LLP 1184 covers two sources of truth and asymmetric pairs.

**Verification** Ran edit, undo, save and redo sequences on a loaded file.

Open a file containing `original`, insert one character, then undo. The buffer contained `original` again and reported `dirty = true`. In a second sequence, save an edited version, undo and redo. The contents again matched the saved file and the dirty flag was again true. `:q` consults this flag and reports E37.

Undo and redo both set the flag unconditionally. Keep the saved history position or equivalent revision identity and derive the modified state after either operation. Cover a new edit that branches from an earlier undo point as well. [Undo and redo](../apps/vim/src/buffer.rs#L377) · [Quit guard](../apps/vim/src/lib.rs#L400)
