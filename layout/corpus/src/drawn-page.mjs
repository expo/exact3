import { readings } from "../../parity/browser-page.mjs";

const face = Buffer.from(
  await Bun.file(
    new URL("../data/flow-square.ttf", import.meta.url),
  ).arrayBuffer(),
);

// This copy keeps the metrics, outlines and shaping tables. Only the cmap
// changes: letters select the face's blank (one-em) space glyph, so every
// visible pixel of text in the second rendering belongs to a hyphen.
function hyphenFace(font) {
  const out = Buffer.from(font);
  const tables = {};
  for (let i = 12; i < 12 + 16 * font.readUInt16BE(4); i += 16) {
    tables[font.toString("ascii", i, i + 4)] = [
      i,
      font.readUInt32BE(i + 8),
      font.readUInt32BE(i + 12),
    ];
  }
  const cmap = tables.cmap[1];
  const sub = cmap + font.readUInt32BE(cmap + 8);
  if (font.readUInt16BE(sub) !== 4)
    throw Error("expected the square face's segmented cmap");
  const count = font.readUInt16BE(sub + 6) / 2;
  for (let i = 0; i < count - 1; i++) {
    const end = sub + 14 + i * 2;
    const c = font.readUInt16BE(end);
    const start = end + count * 2 + 2;
    const delta = start + count * 2;
    if (
      font.readUInt16BE(start) !== c ||
      font.readUInt16BE(delta + count * 2) !== 0
    )
      throw Error("expected one glyph per segment");
    if (![45, 0xad, 0x2010].includes(c))
      out.writeUInt16BE((1 - c) & 65535, delta);
  }
  const checksum = (offset, length) => {
    let sum = 0;
    for (let i = offset; i < offset + length; i += 4)
      sum = (sum + out.readUInt32BE(i)) >>> 0;
    return sum;
  };
  out.writeUInt32BE(0, tables.head[1] + 8);
  for (const [i, offset, length] of Object.values(tables))
    out.writeUInt32BE(checksum(offset, length), i + 4);
  out.writeUInt32BE(
    (0xb1b0afba - checksum(0, out.length)) >>> 0,
    tables.head[1] + 8,
  );
  return out;
}
const fontRule = (name, font, extra = "") =>
  `@font-face{font-family:${name};src:url(data:font/ttf;base64,${font.toString("base64")});${extra}}`;
const css =
  fontRule("Square", face) + fontRule("DoubleSquare", face, "size-adjust:200%");

async function observe(docs, inkFace) {
  const main = document.querySelector("main");
  const letters = "xabcdWi中文אב‐";
  for (const name of ["Square", "DoubleSquare"])
    await document.fonts.load("16px " + name, letters);
  const probe = document.createElement("span");
  main.append(probe);
  const widths = [];
  for (const c of letters) {
    probe.textContent = c;
    const measure = (name) => {
      probe.style.font = "16px " + name + ", serif";
      return probe.getBoundingClientRect().width;
    };
    const pair = [measure("Square"), measure("DoubleSquare")];
    if (pair[0] !== 16 || pair[1] !== 32)
      throw Error("glyph coverage " + c + " " + pair);
    widths.push(pair);
  }
  const rect = (r) => [r.x, r.y, r.width, r.height].map((n) => n * 64);
  async function ink(html, bounds) {
    const pad = 64;
    const left = Math.min(0, ...bounds.map((r) => Math.floor(r[0] / 64))) - pad;
    const top = Math.min(0, ...bounds.map((r) => Math.floor(r[1] / 64))) - pad;
    const right =
      Math.max(16, ...bounds.map((r) => Math.ceil((r[0] + r[2]) / 64))) + 32;
    const bottom =
      Math.max(16, ...bounds.map((r) => Math.ceil((r[1] + r[3]) / 64))) + pad;
    const w = right - left,
      h = bottom - top;
    const style = inkFace + "*{border-color:transparent!important;color:black}";
    const xml = new XMLSerializer().serializeToString(html);
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><foreignObject width="${w}" height="${h}"><div xmlns="http://www.w3.org/1999/xhtml" style="position:relative;left:${-left}px;top:${-top}px;font:16px Square"><style>${style}</style>${xml}</div></foreignObject></svg>`;
    const img = new Image();
    img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
    await img.decode();
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    const ctx = canvas.getContext("2d");
    ctx.drawImage(img, 0, 0);
    const data = ctx.getImageData(0, 0, w, h).data;
    const found = [];
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        if (data[4 * (y * w + x) + 3] < 128) continue;
        // Each glyph in the bundled face fills its sixteen-pixel em.
        if (x + 16 > w || y + 16 > h) throw Error("clipped discretionary ink");
        for (let j = y; j < y + 16; j++)
          for (let i = x; i < x + 16; i++) {
            const alpha = 4 * (j * w + i) + 3;
            if (data[alpha] < 128)
              throw Error(
                "incomplete discretionary glyph " +
                  [x, y, i, j, data[alpha], left, top],
              );
            data[alpha] = 0;
          }
        found.push([(x + left) * 64, (y + top) * 64, 1024, 1024]);
      }
    return found;
  }
  async function read(html) {
    main.innerHTML = html;
    const boxes = [...main.querySelectorAll("[data-box]")];
    const text = boxes.map((box) =>
      box.firstChild?.nodeType === Node.TEXT_NODE ? box.firstChild : null,
    );
    const contents = boxes.map((box) => box.style.display === "contents");
    for (const [i, box] of boxes.entries())
      if (contents[i]) {
        if (box.style.whiteSpace === "pre") {
          text[i] = document.createElement("br");
          box.replaceWith(text[i]);
        } else box.replaceWith(...box.childNodes);
      }
    const bounds = [];
    const records = boxes.map((box, i) => {
      const r = {};
      if (!contents[i]) {
        if (getComputedStyle(box).display === "inline") {
          r.pieces = [...box.getClientRects()].map(rect);
          bounds.push(...r.pieces);
        } else {
          r.frame = rect(box.getBoundingClientRect());
          r.scroll = [box.scrollWidth, box.scrollHeight];
          bounds.push(r.frame);
        }
      }
      if (text[i]) {
        const range = document.createRange();
        range.selectNode(text[i]);
        if (text[i].nodeType === Node.TEXT_NODE)
          range.selectNodeContents(text[i]);
        r.lines = [];
        for (const v of range.getClientRects()) {
          const item = rect(v);
          const last = r.lines.at(-1);
          if (last && last[1] === item[1] && last[3] === item[3]) {
            const right = Math.max(last[0] + last[2], item[0] + item[2]);
            last[0] = Math.min(last[0], item[0]);
            last[2] = right - last[0];
          } else r.lines.push(item);
        }
        bounds.push(...r.lines);
      }
      return r;
    });
    // The viewport wrapper clips at x=0. Capture the paragraph itself
    // so ink on the negative side of an RTL overflow is observable.
    return {
      boxes: records,
      ink: html.includes("\u00ad") ? await ink(boxes[0], bounds) : [],
    };
  }
  const rows = [];
  for (const doc of docs) {
    try {
      rows.push(await read(doc));
    } catch (e) {
      throw Error(e + " in " + doc);
    }
  }
  return { widths, rows };
}

export function capture(docs) {
  const args = JSON.stringify([
    docs,
    fontRule("Square", hyphenFace(face)),
  ]).replaceAll("<", "\\u003c");
  const html = `<!doctype html><meta charset=utf-8><style>${css}html,body{margin:0;font:16px Square}</style><main></main><script>onload=async()=>{const out=document.createElement("pre");out.id="readings";try{out.textContent=JSON.stringify(await (${observe})(...${args}))}catch(e){out.textContent=JSON.stringify({error:String(e)})}document.body.replaceChildren(out)}</script>`;
  const result = JSON.parse(readings(html, ["--virtual-time-budget=120000"]));
  if (result.error) throw Error(result.error);
  return result;
}
