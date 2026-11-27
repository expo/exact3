# Canvas pixel reference

`chrome-158.0.8127.36.hex` is the original Chrome 158.0.8127.36 Canvas 2D capture, stored as one hex row per 64-pixel row. The 13 scenes follow the order in `canvas-pixels.html` and `../support/scenes.rs`. Each byte comes from `getImageData` in RGBA order, before premultiplication.

Open `canvas-pixels.html` in Chrome and save the text of the `rgba` element, or run Chrome with `--headless --dump-dom file://<absolute-path-to-canvas-pixels.html>` and take the text between the `pre` tags. Use a fresh profile. Keep GPU acceleration enabled. The page requests readback-optimized canvases after the first two scenes. Chrome 158.0.8127.37 reproduces the same 212,992 bytes, with SHA-256 `af9dd8cb8e4223f6bc9de4576e529e3eb654b94f93200d02550382fc94aa38b6`.
