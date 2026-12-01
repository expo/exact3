import { URL } from "exact:url";

function open(id, url) {}
function send(id, message) {}
function close(id, code, reason) {}
function receive(id) {}

// apply(f, receiver, list) as Reflect.apply, bound before application code runs.
const apply = Function.prototype.call.bind(Function.prototype.apply);
const then = Promise.prototype.then;
let next = 0;

class WebSocket {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSING = 2;
    static CLOSED = 3;
    #id;
    #state = 0;
    onopen = null;
    onmessage = null;
    onclose = null;
    onerror = null;
    bufferedAmount = 0;
    binaryType = "arraybuffer";

    constructor(url, protocols = []) {
        const parsed = new URL(String(url));
        if (parsed.protocol === "http:") parsed.protocol = "ws:";
        if (parsed.protocol === "https:") parsed.protocol = "wss:";
        if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") throw new SyntaxError("Expected a WebSocket URL");
        if (parsed.hash) throw new SyntaxError("A WebSocket URL has no fragment");
        if (typeof protocols === "string" || Array.from(protocols).length) {
            throw new TypeError("WebSocket subprotocols are not offered");
        }
        this.url = parsed.href;
        this.protocol = "";
        this.extensions = "";
        if (next === Number.MAX_SAFE_INTEGER) throw new RangeError("Socket identities exhausted");
        this.#id = next + 1;
        const pending = open(this.#id, this.url);
        next = this.#id;
        apply(then, pending, [() => {
            if (this.#state !== 0) return;
            this.#state = 1;
            this.#listen();
            this.onopen?.({ type: "open" });
        }, error => {
            this.#state = 3;
            this.onerror?.({ type: "error", message: String(error) });
        }]);
    }

    // One receive is outstanding while the socket is open: the host completes
    // it with the next frame the server sent, the server's close (its code,
    // reason and whether it closed cleanly), or null once the socket closed.
    #listen() {
        apply(then, receive(this.#id), [data => {
            if (data === null) return;
            if (typeof data !== "string") {
                if (this.#state === 3) return;
                this.#state = 3;
                this.onclose?.({ type: "close", code: data.code, reason: data.reason, wasClean: data.wasClean });
                return;
            }
            if (this.#state === 1) this.onmessage?.({ type: "message", data });
            this.#listen();
        }, error => {
            this.#state = 3;
            this.onerror?.({ type: "error", message: String(error) });
        }]);
    }

    get readyState() { return this.#state; }

    send(message) {
        if (this.#state === 0) throw new TypeError("WebSocket is still connecting");
        if (this.#state !== 1) return;
        if (typeof message !== "string") throw new TypeError("WebSocket sends text frames; a byte frame is not offered");
        send(this.#id, message);
    }

    close(code = undefined, reason = "") {
        if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) {
            throw new TypeError("Invalid WebSocket close code");
        }
        if (this.#state >= 2) return;
        const message = String(reason);
        const status = code === undefined ? 1005 : code;
        const pending = close(this.#id, status, message);
        this.#state = 2;
        apply(then, pending, [() => {
            this.#state = 3;
            this.onclose?.({ type: "close", code: status, reason: message, wasClean: true });
        }, error => {
            this.#state = 3;
            this.onerror?.({ type: "error", message: String(error) });
        }]);
    }
}

globalThis.WebSocket = WebSocket;
