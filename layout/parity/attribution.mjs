// Measures recorded turns' pages in the pinned browser for the attribution
// test (`tests/suite/attribution.rs`). Each request line is `{"pages": [html,
// ...]}`; the reply is, a page, each element named `n<id>` in document order:
// its id, its border box relative to the page origin (null for a box with no
// client rectangle), its scroll size in whole pixels, its computed border
// widths (top, right, bottom, left), its offset in the containing box and its number of client rectangles. The prerequisites are the layout
// corpus's: the pinned Ahem by digest and the pinned headless browser.
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

const pin = "Google Chrome for Testing 156.0.8078.4";
const fontDigest = "b719ecb31c5b21fc573c03f6421c74ac63c271a5a3ff841e34f9705fb94b8448";
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));

function prerequisites() {
    const fontPath = join(process.env.EXACT_WPT_DIR ?? join(tmpdir(), "wpt"), "fonts", "Ahem.ttf");
    if (!existsSync(fontPath)) throw new Error("Set EXACT_WPT_DIR to the pinned web-platform-tests checkout");
    const font = readFileSync(fontPath);
    if (createHash("sha256").update(font).digest("hex") !== fontDigest) {
        throw new Error("Use the pinned Ahem.ttf in the web-platform-tests checkout");
    }
    const cache = process.env.PLAYWRIGHT_BROWSERS_PATH
        ?? join(process.env.XDG_CACHE_HOME ?? join(homedir(), ".cache"), "ms-playwright");
    const candidates = process.env.EXACT_CORPUS_CHROME
        ? [process.env.EXACT_CORPUS_CHROME]
        : [
            "chrome-headless-shell",
            ...(existsSync(cache) ? readdirSync(cache) : [])
                .filter(entry => entry.startsWith("chromium_headless_shell-"))
                .map(entry => join(cache, entry, "chrome-headless-shell-linux64", "chrome-headless-shell")),
        ];
    for (const candidate of candidates) {
        if (!Bun.which(candidate)) continue;
        const version = Bun.spawnSync([candidate, "--version"], { timeout: 5000 });
        if (version.exitCode === 0 && version.stdout.toString().trim() === pin) {
            return { chrome: candidate, font };
        }
    }
    throw new Error(`Set EXACT_CORPUS_CHROME to a headless executable reporting ${pin}`);
}

async function endpoint(profile) {
    const details = join(profile, "DevToolsActivePort");
    for (let i = 0; i < 240; i++) {
        if (existsSync(details)) {
            const [port] = readFileSync(details, "utf8").trim().split("\n");
            const response = await fetch(`http://127.0.0.1:${port}/json/list`, {
                proxy: "",
                signal: AbortSignal.timeout(5000),
            });
            const pages = await response.json();
            if (pages.length === 1 && pages[0].type === "page") return pages[0].webSocketDebuggerUrl;
        }
        await delay(50);
    }
    throw new Error("Pinned browser did not open a DevTools page");
}

async function connect(url) {
    const ws = new WebSocket(url);
    const opened = Promise.withResolvers();
    const pending = new Map();
    let lastId = 0;
    ws.addEventListener("open", opened.resolve, { once: true });
    ws.addEventListener("error", () => opened.reject(new Error("DevTools socket error")), { once: true });
    ws.addEventListener("message", msg => {
        const { id, result, error } = JSON.parse(msg.data);
        const request = pending.get(id);
        if (!request) return;
        pending.delete(id);
        if (error) request.reject(new Error(error.message));
        else request.resolve(result);
    });
    const deadline = (promise, message) => {
        let timer;
        return Promise.race([
            promise,
            new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(message)), 60000); }),
        ]).finally(() => clearTimeout(timer));
    };
    await deadline(opened.promise, "DevTools socket did not open");
    return {
        close: () => ws.close(),
        call(method, params) {
            const id = ++lastId;
            const request = Promise.withResolvers();
            pending.set(id, request);
            ws.send(JSON.stringify({ id, method, params }));
            return deadline(request.promise, `DevTools timed out in ${method}`);
        },
    };
}

// These functions run inside the measured page.
async function loadFont({base64, width, height}) {
    const style = document.createElement("style");
    style.textContent = `
        @font-face { font-family: Ahem; src: url(data:font/ttf;base64,${base64}); }
        html, body { margin: 0; height: 100%; overflow: hidden; font: 16px Ahem; }
    `;
    document.head.append(style);
    const faces = await document.fonts.load("16px Ahem", "X");
    await document.fonts.ready;
    if (faces.length !== 1 || faces[0].status !== "loaded") throw new Error("Ahem did not load");
    if (document.compatMode !== "CSS1Compat" || devicePixelRatio !== 1 ||
        innerWidth !== width || innerHeight !== height) {
        throw new Error(`Measurement needs a standards-mode ${width} × ${height} viewport`);
    }
    return "ready";
}

function measurePages({pages, fullAdvance, fragments, textRanges}) {
    return pages.map(html => {
        // Parsed as XML, so a button inside a button stays where the turn
        // puts it (the HTML parser would close the outer one).
        const parsed = new DOMParser().parseFromString(html, "application/xhtml+xml");
        if (parsed.querySelector("parsererror")) throw new Error("A page is not well-formed XML");
        const root = parsed.documentElement;
        if (+root.dataset.width !== innerWidth || +root.dataset.height !== innerHeight) {
            throw new Error("The viewport differs from the recorded offer");
        }
        document.body.replaceChildren(document.importNode(root, true));
        const boxes = document.body.querySelectorAll("[id^=n]");
        if (fullAdvance) {
            for (const box of boxes) {
                if (Array.from(box.childNodes).some(n => n.nodeType === Node.TEXT_NODE && n.length)) {
                    box.style.letterSpacing = "0px";
                }
            }
        }
        if (textRanges !== undefined) {
            const text = document.getElementById("n" + textRanges).lastChild;
            if (text.nodeType !== Node.TEXT_NODE) throw new Error("Missing trailing text node");
            const range = document.createRange();
            const rects = () => Array.from(range.getClientRects(), r => [r.x, r.y, r.width, r.height]);
            range.selectNodeContents(text);
            const fields = [rects()];
            let start = 0;
            for (const character of text.data) {
                range.setStart(text, start);
                start += character.length;
                range.setEnd(text, start);
                fields.push(rects());
            }
            return fields;
        }
        if (fragments) {
            return Array.from(boxes, box => [
                Number(box.id.slice(1)),
                Array.from(box.getClientRects(), r => [r.x, r.y, r.width, r.height]),
            ]);
        }
        return Array.from(boxes, box => {
            const style = getComputedStyle(box);
            const rect = box.getBoundingClientRect();
            const rects = box.getClientRects().length;
            // In-flow offsets are local to the parent. An absolute box is
            // laid out in its positioned ancestor, or the initial viewport.
            const container = style.position === "absolute" ? box.offsetParent : box.parentElement;
            const origin = container?.getBoundingClientRect();
            const located = rects === 1 && (!container || container.getClientRects().length === 1);
            let minimum = null;
            if (rects === 1 && [style.overflowX, style.overflowY].some(v => ["hidden", "scroll", "auto"].includes(v))) {
                const [left, top] = [box.scrollLeft, box.scrollTop];
                box.scrollTo({left: -Number.MAX_SAFE_INTEGER, top: -Number.MAX_SAFE_INTEGER, behavior: "instant"});
                minimum = [box.scrollLeft, box.scrollTop];
                box.scrollTo({left, top, behavior: "instant"});
            }
            return {
                minimum,
                o: located ? [rect.x - (origin?.x ?? 0), rect.y - (origin?.y ?? 0)] : null,
                id: Number(box.id.slice(1)),
                f: rects > 0 ? [rect.x, rect.y, rect.width, rect.height] : null,
                s: [box.scrollWidth, box.scrollHeight],
                r: rects,
                pieces: rects > 1 ? Array.from(box.getClientRects(), r => [r.x, r.y, r.width, r.height]) : [],
                b: ["Top", "Right", "Bottom", "Left"].map(side => parseFloat(style[`border${side}Width`])),
            };
        });
    });
}

function stickyPositions(cases) {
    return cases.map(({html, scroller, offsets, boxes, outer}) => {
        document.documentElement.style.overflow = scroller ? "hidden" : "auto";
        document.body.style.overflow = scroller ? "hidden" : "visible";
        document.body.innerHTML = html;
        const port = scroller ? document.getElementById("n" + scroller) : document.scrollingElement;
        if (outer) {
            const ancestor = document.getElementById("n" + outer);
            ancestor.scrollTo(31, 57);
            if (ancestor.scrollTop !== 57) throw new Error("outer scroller did not move");
        }
        return offsets.map(([x, y]) => {
            port.scrollTo(x, y);
            const origin = scroller ? port.getBoundingClientRect() : {x: 0, y: 0};
            const at = [port.scrollLeft, port.scrollTop];
            const rects = boxes.map(id => {
                const r = document.getElementById("n" + id).getBoundingClientRect();
                return id + "=" + [r.x - origin.x + at[0], r.y - origin.y + at[1], r.width, r.height].join(",");
            });
            return at.join(",") + ":" + rects.join(" ");
        }).join("|");
    });
}

// Reachable offsets on each physical axis. Restore the inner scroller
// before measuring its parent or the next sibling.
function scrollIntervals(pages) {
    return pages.map(html => {
        document.body.innerHTML = '<style>::-webkit-scrollbar{display:none}</style>' + html;
        return Array.from(document.querySelectorAll("[data-box]"), box => {
            const style = getComputedStyle(box);
            if (![style.overflowX, style.overflowY].some(v => ["auto", "scroll", "hidden"].includes(v))) return null;
            const at = n => {
                box.scrollTo(n, n);
                return [box.scrollLeft, box.scrollTop];
            };
            const interval = [...at(-1e7), ...at(1e7)];
            at(0);
            return interval;
        });
    });
}

async function measure(chrome, font) {
    const profile = mkdtempSync(join(tmpdir(), "layout-attribution-"));
    let child;
    let cdp;
    try {
        child = Bun.spawn([
            chrome, "--headless", "--no-sandbox", "--disable-gpu", "--disable-features=OverlayScrollbar",
            "--disable-background-networking", "--disable-component-update", "--no-first-run",
            "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0",
            `--user-data-dir=${profile}`, `--disk-cache-dir=${profile}`, "about:blank",
        ], { stdout: "ignore", stderr: "ignore" });
        cdp = await connect(await endpoint(profile));
        const evaluate = async (fn, input) => {
            const response = await cdp.call("Runtime.evaluate", {
                expression: `(${fn})(${JSON.stringify(input)})`, awaitPromise: true, returnByValue: true,
            });
            if (response.exceptionDetails) {
                throw new Error(response.exceptionDetails.exception?.description ?? response.exceptionDetails.text);
            }
            return response.result.value;
        };
        const fixtureViewport = ["--scroll-controls", "--fixture-viewport"].some(flag => process.argv.includes(flag));
        const [width, height] = fixtureViewport ? [800, 600] : [320, 480];
        await cdp.call("Emulation.setDeviceMetricsOverride", {
            width, height, deviceScaleFactor: 1, mobile: false,
        });
        const markup = `<!doctype html><meta http-equiv="Content-Security-Policy"
            content="default-src 'none'; font-src data:; img-src data:; style-src 'unsafe-inline'">
            <title>Layout attribution</title>`;
        await cdp.call("Page.navigate", { url: `data:text/html,${encodeURIComponent(markup)}` });
        for (let i = 0; i < 100; i++) {
            try {
                if (await evaluate(() => document.title, null) === "Layout attribution") break;
            } catch (error) {
                if (!/context|navigat/i.test(error.message)) throw error;
            }
            await delay(20);
        }
        process.stdout.write(await evaluate(loadFont, { base64: font.toString("base64"), width, height }) + "\n");
        const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
        for await (const line of lines) {
            const { pages, intervals, fullAdvance, fragments, textRanges, sticky } = JSON.parse(line);
            let value;
            try {
                if (sticky) value = await evaluate(stickyPositions, sticky);
                else if (intervals) value = await evaluate(scrollIntervals, intervals);
                else value = await evaluate(measurePages, { pages, fullAdvance, fragments, textRanges });
            } catch (error) {
                value = { error: error.message };
            }
            await new Promise((resolve, reject) => {
                process.stdout.write(JSON.stringify(value) + "\n", error => error ? reject(error) : resolve());
            });
        }
    } finally {
        cdp?.close();
        if (child) {
            child.kill();
            await child.exited;
        }
        rmSync(profile, { recursive: true, force: true });
    }
}

try {
    const { chrome, font } = prerequisites();
    if (process.argv.includes("--probe")) console.log(pin);
    else await measure(chrome, font);
} catch (error) {
    console.error(error);
    process.exit(1);
}
