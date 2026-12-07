# Terminal startup leaves the shell in raw mode if its first screen write fails

**Status:** Open  
**Systems:** Unix terminal host  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1184  
**Lenses:** Halfway failure and unwinding · Asymmetric pairs  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the built Kanban app on a disposable pseudoterminal.

Start an interactive app with terminal input and output connected to a pipe whose receiver has closed. `tui-kanban` returned `BrokenPipe` and exited. Reading the input terminal settings before and after the child showed that canonical input, echo and signal handling were all enabled before launch and all disabled after exit. The shell using that terminal inherits the altered settings.

`RawGuard::enter` changes the terminal attributes at line 50, then performs three fallible screen operations. It constructs the guard at line 65, after the last fallible operation. An early return therefore skips the restoration in `Drop`. Both inline and full-screen entry use this sequence. [Unix terminal setup](../host/terminal/src/term/unix.rs)

Arm restoration immediately after changing the terminal settings. Exercise startup with a failed output write and check the original attributes from the parent process after the child exits.
