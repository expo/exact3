// The fixture capture owns this profile. Read the anonymous item's border
// from the flex overlay of the same document, without wrapping its text,
// and each scroller's client rectangle (`--ports` ids), its scrollport.
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { on, once } from "node:events";

const [directory, ...ids] = process.argv.slice(2);
const split = ids.includes("--ports") ? ids.indexOf("--ports") : ids.length;
const [owners, scrollers] = [ids.slice(0, split), ids.slice(split + 1)];
const profiles = readdirSync(directory).filter(name => name.startsWith("layout-attribution-"));
if (profiles.length !== 1) throw Error("expected the fixture capture's browser");
const port = readFileSync(join(directory, profiles[0], "DevToolsActivePort"), "utf8").split("\n")[0];
const response = await fetch(`http://127.0.0.1:${port}/json/list`, { proxy: "", signal: AbortSignal.timeout(5000) });
const targets = (await response.json()).filter(t => t.type === "page");
if (targets.length !== 1) throw Error("expected the fixture page");
const socket = new WebSocket(targets[0].webSocketDebuggerUrl);
const deadline = AbortSignal.timeout(10000);
const messages = on(socket, "message", { signal: deadline });
let sequence = 0;
async function call(method, params = {}) {
    const id = ++sequence;
    socket.send(JSON.stringify({id, method, params}));
    for (;;) {
        const {value: [message]} = await messages.next();
        const reply = JSON.parse(message.data);
        if (reply.id === id) {
            if (reply.error) throw Error(reply.error.message);
            return reply.result;
        }
    }
}
try {
    await once(socket, "open", { signal: AbortSignal.timeout(5000) });
    await call("DOM.enable");
    await call("Overlay.enable");
    const {root} = await call("DOM.getDocument");
    const items = {};
    const origins = {};
    for (const owner of owners) {
        const {nodeId} = await call("DOM.querySelector", {nodeId: root.nodeId, selector: "#n" + owner});
        const {highlight} = await call("Overlay.getHighlightObjectForTest", {nodeId});
        const {model} = await call("DOM.getBoxModel", {nodeId});
        origins[owner] = model.content.slice(0, 2);
        const lines = highlight.flexInfo?.[0]?.lines;
        if (lines?.length !== 1 || lines[0].length !== 1) throw Error("expected one anonymous flex item");
        const path = lines[0][0].itemBorder;
        const [,x,y,,right,,,,bottom] = path;
        if (JSON.stringify(path) !== JSON.stringify(["M",x,y,"L",right,y,"L",right,bottom,"L",x,bottom,"Z"]))
            throw Error("expected a rectangular item border");
        items[owner] = [x, y, right-x, bottom-y];
    }
    const expression = `${JSON.stringify(scrollers)}.map(id => {
        const e = document.getElementById("n" + id);
        return [e.clientLeft, e.clientTop, e.clientWidth, e.clientHeight];
    })`;
    const {result} = await call("Runtime.evaluate", {expression, returnByValue: true});
    const ports = Object.fromEntries(scrollers.map((id, i) => [id, result.value[i]]));
    console.log(JSON.stringify({items, ports, origins}));
} finally {
    socket.close();
}
