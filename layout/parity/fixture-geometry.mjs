// Complete the text-free source fixtures in independent viewports. An outer
// page waits for its frames and their natural images before taking a reading.
import { readings } from "./browser-page.mjs";

function escape(value) {
    return String(value).replaceAll("&", "&amp;").replaceAll('"', "&quot;").replaceAll("<", "&lt;");
}

function style(css) {
    return css.split(";").filter(Boolean).map(declaration => {
        let [name, value] = declaration.split(":");
        name = name.replace(/^border-(style|width|color)-(left|right|top|bottom)$/, "border-$2-$1");
        if (/^(font-size|(?:column|row)-gap|border-(?:(?:left|top|bottom|right)-)?width)$/.test(name)
            && /^-?[0-9.]+$/.test(value)) value += "px";
        return name + ":" + value;
    }).join(";");
}

function page({nodes}) {
    const tags = {View:"div", Canvas:"canvas", Svg:"svg", Image:"img", WebView:"iframe", Video:"video"};
    function box({id, parent, kind, css, text, intrinsic, viewBox, popover}) {
        const tag = tags[kind];
        if (!tag || text) throw Error("expected a text-free block or replaced element");
        const attrs = [`data-node="${id}"`];
        if (kind === "Image") {
            attrs.push('alt=""');
            if (intrinsic) {
                const [w,h] = intrinsic;
                attrs.push(`data-natural="${w},${h}" src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='${w}' height='${h}'/%3E"`);
            }
        }
        if (viewBox) attrs.push('viewBox="' + escape(viewBox) + '"');
        let declarations = style(css);
        if (parent === null && !css.split(";").some(d => d.startsWith("display:")))
            declarations = "display:flow-root;" + declarations;
        if (popover) {
            attrs.push('popover="manual"');
            declarations = "all:unset;display:block;position:fixed;" + declarations;
        }
        attrs.push('style="' + escape(declarations) + '"');
        const children = nodes.filter(n => n.parent === id).map(box).join("");
        return "<"+tag+" "+attrs.join(" ")+">"+children+(tag === "img" ? "" : "</"+tag+">");
    }
    return '<!doctype html><meta charset=utf-8><style>body{margin:0}*{box-sizing:content-box;font:16px/18px monospace;scrollbar-width:none}img,canvas,video,iframe,svg{display:block}iframe{border:0}</style>' + box(nodes[0]);
}

function measure() {
    const captures = Array.from(document.querySelectorAll("iframe"), view => {
        const doc = view.contentDocument;
        for (const box of doc.querySelectorAll("[popover]")) box.showPopover();
        return Array.from(doc.querySelectorAll("[data-node]"), box => {
            if (box.dataset.natural && box.dataset.natural !== [box.naturalWidth,box.naturalHeight].join(","))
                throw Error("image did not acquire its source size");
            if (box.getClientRects().length !== 1) throw Error("expected a single visible rectangle");
            const r = box.getBoundingClientRect();
            const rect = [r.x,r.y,r.width,r.height];
            const css = doc.defaultView.getComputedStyle(box);
            const scrolls = [css.overflowX,css.overflowY].some(v => ["auto","scroll","hidden"].includes(v));
            let scroll = null;
            if (scrolls) {
                // Gutters are absent. The padding box is the port, including
                // the fraction that the integer client getters cannot express.
                const [l,t,e,b] = ["Left","Top","Right","Bottom"].map(s => parseFloat(css["border"+s+"Width"]));
                const port = [l,t,r.width-l-e,r.height-t-b];
                if (Math.round(port[2]) !== box.clientWidth || Math.round(port[3]) !== box.clientHeight)
                    throw Error("client getter disagrees with padding box");
                scroll = [port,[box.scrollWidth,box.scrollHeight]];
            }
            return [+box.dataset.node,rect,scroll];
        });
    });
    const output = document.createElement("pre");
    output.id = "readings";
    output.textContent = JSON.stringify(captures);
    document.body.replaceChildren(output);
}

const docs = await Bun.stdin.json();
const frames = docs.map(doc => {
    const [w,h] = doc.offer;
    return `<iframe style="border:0;width:${w}px;height:${h}px" srcdoc="${escape(page(doc))}"></iframe>`;
});
console.log(readings("<!doctype html><body>" + frames.join("") + "<script>window.onload=" + measure.toString() + "</script>"));
