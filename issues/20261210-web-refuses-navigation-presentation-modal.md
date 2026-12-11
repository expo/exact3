# Static web refuses `navigationPresentation="modal"` even though `exact check` recommends it for web+iOS modals

**Status:** Open
**Systems:** Static web emitter (`web/src/`), Contract compiler diagnostic (`lower-dialog-role`)
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P2

### Summary
`exact check`'s `[lower-dialog-role]` diagnostic explicitly instructs authors:
> "A modal you lay out (a form, an editor) is a sheet, a route with `navigationPresentation="modal"`: UIKit's sheet on iOS, closed by Escape on the web, the page under it inert."

However, building an app that uses `navigationPresentation="modal"` (e.g. `dogfood/apps/12-nav-tabs-modal`) with `exact --static-web build` fails with `web.static-required`:
```
property navigationPresentation projection: this property needs host behaviour beyond an HTML attribute
```
This is a direct contradiction between the compiler's own guidance and the shipping web host (`exact-static-web`).

### Expected behavior
`exact-static-web` should project `navigationPresentation="modal"` routes as a modal sheet/dialog (closed by Escape, page beneath inert) as documented by `[lower-dialog-role]`.
