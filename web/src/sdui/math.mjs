// Lazy Web `<math>` renderer (<= 1.2 KiB Br) over the closed MathML Core allow-list.
// Unconditionally refuses `<annotation-xml>`, `<maction>`, `<mglyph>`, `href`, `xlink:href`,
// `style`, and event attributes (`LLP 1210.000` D6.1, S3b).
const MATH_NS = "http://www.w3.org/1998/Math/MathML";
const ALLOWED_TAGS = new Set([
  "math", "mrow", "mi", "mn", "mo", "mtext", "mfrac", "msqrt", "mroot",
  "msup", "msub", "msubsup", "mtable", "mtr", "mtd",
]);
const ALLOWED_ATTRS = new Set(["display"]);
const MAX_DEPTH = 12;
const MAX_NODES = 256;

export function createSafeMathEl(doc, tag, attrs = {}) {
  if (!ALLOWED_TAGS.has(tag)) throw new Error(`DisallowedMathTag:${tag}`);
  const el = doc.createElementNS(MATH_NS, tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (!ALLOWED_ATTRS.has(k) || (tag !== "math")) throw new Error(`DisallowedMathAttr:${k}`);
    if (v !== "block" && v !== "inline") throw new Error("DisallowedMathAttrValue");
    el.setAttribute(k, v);
  }
  return el;
}

export function mountMath(doc, host, ast, display = "inline") {
  let count = 0;
  function build(node, depth) {
    if (depth > MAX_DEPTH) throw new Error("MathDepthExceeded");
    if (++count > MAX_NODES) throw new Error("MathNodeLimitExceeded");
    if (!node || typeof node !== "object") throw new Error("InvalidMathNode");
    switch (node.t) {
      case "row": {
        const el = createSafeMathEl(doc, "mrow");
        for (const c of node.items || []) el.appendChild(build(c, depth + 1));
        return el;
      }
      case "mi":
      case "mn":
      case "mo":
      case "mtext": {
        const el = createSafeMathEl(doc, node.t);
        el.textContent = String(node.v ?? "");
        return el;
      }
      case "frac": {
        const el = createSafeMathEl(doc, "mfrac");
        el.appendChild(build(node.num, depth + 1));
        el.appendChild(build(node.den, depth + 1));
        return el;
      }
      case "sqrt": {
        const el = createSafeMathEl(doc, node.index ? "mroot" : "msqrt");
        el.appendChild(build(node.body, depth + 1));
        if (node.index) el.appendChild(build(node.index, depth + 1));
        return el;
      }
      case "sup": {
        const el = createSafeMathEl(doc, "msup");
        el.appendChild(build(node.base, depth + 1));
        el.appendChild(build(node.sup, depth + 1));
        return el;
      }
      case "sub": {
        const el = createSafeMathEl(doc, "msub");
        el.appendChild(build(node.base, depth + 1));
        el.appendChild(build(node.sub, depth + 1));
        return el;
      }
      case "subsup": {
        const el = createSafeMathEl(doc, "msubsup");
        el.appendChild(build(node.base, depth + 1));
        el.appendChild(build(node.sub, depth + 1));
        el.appendChild(build(node.sup, depth + 1));
        return el;
      }
      case "delim": {
        const el = createSafeMathEl(doc, "mrow");
        if (node.open) {
          const o = createSafeMathEl(doc, "mo");
          o.textContent = String(node.open);
          el.appendChild(o);
        }
        el.appendChild(build(node.body, depth + 1));
        if (node.close) {
          const c = createSafeMathEl(doc, "mo");
          c.textContent = String(node.close);
          el.appendChild(c);
        }
        return el;
      }
      case "matrix": {
        const tbl = createSafeMathEl(doc, "mtable");
        for (const r of (node.rows || []).slice(0, 32)) {
          const tr = createSafeMathEl(doc, "mtr");
          for (const c of (r || []).slice(0, 32)) {
            const td = createSafeMathEl(doc, "mtd");
            td.appendChild(build(c, depth + 1));
            tr.appendChild(td);
          }
          tbl.appendChild(tr);
        }
        return tbl;
      }
      default:
        throw new Error(`DisallowedMathTag:${String(node.t)}`);
    }
  }
  const root = createSafeMathEl(doc, "math", { display: display === "block" ? "block" : "inline" });
  root.appendChild(build(ast, 0));
  host.appendChild(root);
  return root;
}
