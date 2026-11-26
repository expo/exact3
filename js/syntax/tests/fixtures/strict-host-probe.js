/*---
description: An absent host name is usable in a guarded branch.
flags: [module]
---*/
export const browser = typeof window !== "undefined" ? window.document : null;
