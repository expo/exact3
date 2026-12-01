import { readings } from "../../parity/browser-page.mjs";

// All drawable characters of the controls have one square em. This includes
// both Han characters, so their geometry is independent of installed fonts.
const font = Buffer.from(await Bun.file(new URL("../data/flow-square.ttf", import.meta.url)).arrayBuffer()).toString("base64");

async function measure(documents) {
    await document.fonts.load("16px FlowSquare", "a中");
    await document.fonts.ready;
    if (document.fonts.size !== 1 || [...document.fonts][0].status !== "loaded") throw Error("missing square face");
    const page = document.querySelector("main");
    const rect = r => [r.x, r.y, r.width, r.height].map(v => {
        if (!Number.isSafeInteger(v * 64)) throw Error("fractional layout unit");
        return v * 64;
    });
    const cases = documents.map(html => {
        page.innerHTML = html;
        const boxes = Array.from(page.querySelectorAll("[data-box]"));
        for (const box of boxes) {
            if (box.style.display === "contents") box.replaceWith(...box.childNodes);
        }
        const walker = document.createTreeWalker(page, NodeFilter.SHOW_TEXT);
        let hyphen;
        while (walker.nextNode()) {
            const text = walker.currentNode;
            const at = text.data.indexOf("\u00ad");
            if (at >= 0) {
                const r = document.createRange();
                r.setStart(text, at);
                r.setEnd(text, at + 1);
                hyphen = Array.from(r.getClientRects(), rect);
                break;
            }
        }
        const frames = boxes.map(box => {
            if (!box.getClientRects().length) return null;
            const f = { f: [...rect(box.getBoundingClientRect()), box.scrollWidth, box.scrollHeight] };
            if (getComputedStyle(box).display === "inline") f.i = Array.from(box.getClientRects(), rect);
            if (box.firstChild?.nodeType === Node.TEXT_NODE) {
                const range = document.createRange();
                range.selectNodeContents(box.firstChild);
                f.t = [];
                for (const r of range.getClientRects()) {
                    const [x, y, w, h] = rect(r);
                    const last = f.t.at(-1);
                    if (last && last[1] === y && last[3] === h) {
                        const right = Math.max(last[0] + last[2], x + w);
                        last[0] = Math.min(last[0], x);
                        last[2] = right - last[0];
                    } else f.t.push([x, y, w, h]);
                }
            }
            return f;
        });
        return { frames, hyphen };
    });
    const pre = document.createElement("pre");
    pre.id = "readings";
    pre.textContent = JSON.stringify(cases);
    document.body.replaceChildren(pre);
}

const docs = JSON.parse(await Bun.stdin.text());
const page = `<!doctype html><meta charset=utf-8><style>@font-face{font-family:FlowSquare;src:url(data:font/ttf;base64,${font})}html,body{margin:0;overflow:hidden;font:16px FlowSquare}</style><main>X中</main><script>document.body.offsetWidth;onload=()=> (${measure})(${JSON.stringify(docs).replaceAll("<", "\\u003c")});</script>`;
console.log(readings(page, ["--virtual-time-budget=10000"]));
