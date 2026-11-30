// Sample every authored box at each recorded point, from front to back.
import { readFileSync } from "node:fs";
import { readings } from "./browser-page.mjs";

const fixture = new URL("../../kernel/tests/it/fixtures/browser_paint_order.tsv", import.meta.url);
const rows = readFileSync(fixture, "utf8").trimEnd().split("\n").map(line => line.split("\t"));
// Each row carries the same document and probes the replay will consume.
function paintFamily() {
    const rows = [];
    const root = "position:relative;width:120px;height:100px";
    const probes = [];
    for (let y = 5; y < 80; y += 10) {
        for (let x = 5; x < 100; x += 10) probes.push(x + "," + y);
    }
    const add = (name, children) => rows.push([name, root, children.join(" & "), probes.join(" ")]);
    for (const mode of ["flex", "grid"]) {
        const parent = "2>1>display:" + mode + ";height:40px;width:80px";
        for (const after of [false, true]) {
            const block = "4>1>height:40px;width:70px;" + (after ? "margin-top:-20px" : "margin-bottom:-20px");
            const items = [parent, "3>2>width:60px;height:40px", "5>3>width:30px;height:30px"];
            add("phase/" + mode + "/" + after, after ? [...items, block] : [block, ...items]);
        }
        for (const order of [-2, 0, 2]) {
            for (const itemOrder of [-1, 1]) {
                for (const first of [false, true]) {
                    const absolute = "3>2>position:absolute;left:0;top:0;width:60px;height:40px;order:" + order;
                    const item = "4>2>position:relative;width:50px;height:40px;order:" + itemOrder;
                    add(["order", mode, order, itemOrder, first].join("/"),
                        [parent, ...(first ? [absolute, item] : [item, absolute])]);
                }
            }
        }
        for (const pos of ["fixed", "sticky", "relative", "absolute"]) {
            for (const z of ["auto", "0"]) {
                add(["context", mode, pos, z].join("/"), [
                    parent, "3>2>width:60px;height:40px", "4>1>position:" + pos +
                        ";top:0;left:0;width:60px;height:40px;z-index:" + z +
                        (pos === "sticky" || pos === "relative" ? ";margin-top:-40px" : ""),
                    "5>4>position:absolute;left:0;top:0;width:40px;height:30px;z-index:-1",
                ]);
            }
        }
    }
    return rows;
}

function capture(rows) {
    const captures = [];
    for (const [name, rootCss, children, probes, bare] of rows) {
        const root = document.createElement("div");
        root.style.cssText = rootCss;
        root.dataset.node = "1";
        document.body.replaceChildren(root);
        const nodes = new Map([["1", root]]);
        for (const child of children.split(" & ")) {
            const [id, parent, css] = child.split(">");
            const box = document.createElement("div");
            box.dataset.node = id;
            box.style.cssText = css;
            nodes.get(parent).append(box);
            nodes.set(id, box);
        }
        const r = root.getBoundingClientRect();
        const stacks = probes.split(" ").map(p => {
            const [x, y] = p.split(",").map(Number);
            return document.elementsFromPoint(r.x+x, r.y+y)
                .filter(e => e.dataset.node).map(e => e.dataset.node);
        });
        if (bare !== undefined && stacks.map(s => s[0]).join(" ") !== bare) throw new Error(name);
        captures.push([...(bare === undefined ? [name, rootCss, children, probes] : [name]), ...stacks.map(s => s.join(","))].join("\t"));
    }
    for (const overflow of (rows[0].length === 4 ? [] : ["hidden","visible"])) {
        const root = document.createElement("div");
        root.dataset.node = "1";
        root.style.cssText="width:100px;height:100px";
        root.innerHTML='<div data-node="2" style="position:relative;width:30px;height:30px;overflow:'+overflow+';border:2px solid"><div data-node="3" style="position:absolute;left:20px;top:10px;width:50px;height:20px"></div></div>';
        document.body.replaceChildren(root);
        const stacks = [25,33,60].map(x=>document.elementsFromPoint(x,18).filter(e=>e.dataset.node).map(e=>e.dataset.node));
        captures.push(["clip/"+overflow,...stacks.map(s=>s.join(","))].join("\t"));
    }
    document.body.replaceChildren();
    const out = document.createElement("pre");
    out.id = "readings";
    out.textContent = encodeURIComponent(captures.join("\n"));
    document.body.append(out);
}

function topLayer(ports) {
    const rows = [];
    for (const width of [32, 96]) {
        for (const left of [21, 87]) {
            document.body.innerHTML = `<div style="position:relative;left:5px;top:9px;width:8px;height:8px;overflow:hidden"><div id="box" popover="manual" style="position:fixed;inset:auto;left:${left}px;top:20px;width:${width}px;height:15px;margin:0;border:0;padding:0"></div></div>`;
            const box = document.getElementById("box");
            box.showPopover();
            const r = box.getBoundingClientRect();
            if (document.elementsFromPoint(left+1,21)[0] !== box) throw new Error("clipped top layer");
            rows.push([width,left,r.x,r.y,r.width,r.height].join("\t"));
        }
    }
    for (const activation of [[3, 4], [4, 3]]) {
        document.body.innerHTML = '<div data-node="1" style="width:320px;height:480px"><div data-node="2" style="position:absolute;inset:0;z-index:1000"></div></div>';
        const root = document.querySelector('[data-node="1"]');
        for (const id of [3,4]) {
            const box = document.createElement("div");
            box.dataset.node = id;
            box.popover = "manual";
            box.style.cssText = "all:unset;position:fixed;inset:auto;left:0;top:0;width:40px;height:40px";
            root.append(box);
        }
        for (const id of activation) root.querySelector('[data-node="'+id+'"]').showPopover();
        const order = document.elementsFromPoint(4,4).filter(e => e.dataset.node).map(e => e.dataset.node);
        rows.push(["stack/"+activation.join(","),order.join(",")].join("\t"));
    }
    for (const [name, nodes] of ports) {
        document.body.replaceChildren();
        const boxes = new Map();
        for (const [id,parent,,css,,native] of nodes) {
            const box = document.createElement("div");
            (boxes.get(parent) ?? document.body).append(box);
            box.style.cssText = css;
            boxes.set(id,box);
            if (native?.host_block) {
                box.popover = "manual";
                box.style.cssText = "all:unset;display:block;position:fixed;" + css;
                box.showPopover();
                const r = box.getBoundingClientRect();
                if (document.elementsFromPoint(r.x+1,r.y+1)[0] !== box) throw new Error(name);
                rows.push([name,id,r.x,r.y,r.width,r.height].join("\t"));
            }
        }
    }
    const out = document.createElement("pre");
    out.id = "readings";
    out.textContent = rows.join("\n");
    document.body.replaceChildren(out);
}

const top = process.argv.includes("--top-layer");
const inputs = top ? readFileSync(new URL("cases/browser_columns.cases",import.meta.url),"utf8")
        .split("\n").filter(l=>l.startsWith("[")).map(l=>JSON.parse(l)).filter(p=>p[3]==="top-layer") : process.argv.includes("--family") ? paintFamily() : rows;
const result = readings('<!doctype html><style>*{box-sizing:content-box;font:16px/18px monospace}body{margin:0}</style><body><script>(' + (process.argv.includes('--top-layer') ? topLayer : capture) + ')(' + JSON.stringify(inputs) + ')</script>');
console.log(top ? result : decodeURIComponent(result));
