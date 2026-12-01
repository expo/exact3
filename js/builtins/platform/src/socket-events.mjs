import { URL } from "exact:url";
import { DOMException, Event, EventTarget, attribute } from "exact:events";
import { open, send, close, receive } from "exact:socket";

// A socket that is an event target: listeners, events of their own
// classes, DOMException refusals, and binary frames taken and sent. Its
// WebSocket stands in the place of exact:socket's, whose host operations
// it uses.

// apply(f, receiver, list) as Reflect.apply, bound before application code runs.
const apply = Function.prototype.call.bind(Function.prototype.apply);
const then = Promise.prototype.then;
const tag = Function.prototype.call.bind(Object.prototype.toString);
let next = 0;

class MessageEvent extends Event {
    #data;
    constructor(type, init = undefined) {
        super(type, init);
        this.#data = init?.data ?? null;
    }
    get data() { return this.#data; }
    get origin() { return ""; }
    get lastEventId() { return ""; }
    get source() { return null; }
    get ports() { return []; }
}

class CloseEvent extends Event {
    #code;
    #reason;
    #clean;
    constructor(type, init = undefined) {
        super(type, init);
        this.#code = Number(init?.code ?? 0);
        this.#reason = String(init?.reason ?? "");
        this.#clean = Boolean(init?.wasClean);
    }
    get code() { return this.#code; }
    get reason() { return this.#reason; }
    get wasClean() { return this.#clean; }
}

class ErrorEvent extends Event {
    #error;
    #message;
    constructor(type, init = undefined) {
        super(type, init);
        this.#error = init?.error;
        this.#message = String(init?.message ?? "");
    }
    get error() { return this.#error; }
    get message() { return this.#message; }
    get filename() { return ""; }
    get lineno() { return 0; }
    get colno() { return 0; }
}

// The length of a reason as UTF-8: a close frame holds at most 123 bytes of it.
function length(text) {
    let bytes = 0;
    for (const point of text) {
        const code = point.codePointAt(0);
        bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    }
    return bytes;
}

class WebSocket extends EventTarget {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSING = 2;
    static CLOSED = 3;
    #id;
    #url;
    #state = 0;
    #binary = "blob";

    constructor(url, protocols = []) {
        super();
        let parsed;
        try {
            parsed = new URL(String(url));
        } catch {
            throw new DOMException("expected a ws: or wss: url", "SyntaxError");
        }
        if (parsed.protocol === "http:") parsed.protocol = "ws:";
        if (parsed.protocol === "https:") parsed.protocol = "wss:";
        if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") {
            throw new DOMException("expected a ws: or wss: url", "SyntaxError");
        }
        if (parsed.hash) throw new DOMException("hash", "SyntaxError");
        if (typeof protocols === "string" || Array.from(protocols).length) {
            throw new TypeError("WebSocket subprotocols are not offered: name the protocol in the URL");
        }
        this.#url = parsed.href;
        if (next === Number.MAX_SAFE_INTEGER) throw new RangeError("Socket identities exhausted");
        this.#id = next + 1;
        const pending = open(this.#id, this.#url);
        next = this.#id;
        apply(then, pending, [answer => {
            // An attempt the program abandoned is answered with null, and
            // is closed by then. Null for any other is no connection.
            if (this.#state !== 0) return;
            if (answer === null) return this.#fail(new TypeError("The host opened no connection"));
            this.#state = 1;
            this.#listen();
            this.dispatchEvent(new Event("open"));
        }, error => {
            if (this.#state !== 0) return;
            this.#fail(error);
        }]);
    }

    // A connection that was not made: an error, then an unclean close.
    #fail(error) {
        this.#state = 3;
        this.dispatchEvent(new ErrorEvent("error", { error, message: String(error) }));
        this.dispatchEvent(new CloseEvent("close", { code: 1006, reason: "", wasClean: false }));
    }

    // One receive is outstanding while the socket is open or closing: the
    // host completes it with the next frame the server sent, with the
    // server's close, or with null once the program's own close has finished.
    #listen() {
        apply(then, receive(this.#id), [frame => {
            if (this.#state === 3) return;
            if (typeof frame !== "string" && tag(frame) !== "[object ArrayBuffer]") {
                // Null once the socket is over. The program's own close has
                // finished, and its completion says so; or the host has
                // retired the socket with nothing to tell, and nothing is
                // told. The server's close is a record of code and reason.
                // Anything else is a connection lost.
                if (frame === null) {
                    if (this.#state === 1) this.#state = 3;
                    return;
                }
                if (typeof frame === "object" && typeof frame.code === "number") {
                    this.#state = 3;
                    this.dispatchEvent(new CloseEvent("close", { code: frame.code, reason: frame.reason, wasClean: true }));
                    return;
                }
                close(this.#id, 1002, "");
                return this.#fail(new TypeError("The host answered a receive with no frame"));
            }
            // A frame that arrives after the program began to close is dropped.
            if (this.#state === 1) {
                if (typeof frame !== "string" && this.#binary !== "arraybuffer") {
                    // Refused by name as the turn's own failure, in a
                    // later job: the socket goes on listening.
                    queueMicrotask(() => {
                        throw new TypeError('A binary frame is delivered as an ArrayBuffer: set binaryType = "arraybuffer" before it arrives');
                    });
                } else {
                    this.dispatchEvent(new MessageEvent("message", { data: frame }));
                }
            }
            this.#listen();
        }, error => {
            if (this.#state === 3) return;
            this.#fail(error);
        }]);
    }

    get url() { return this.#url; }
    get readyState() { return this.#state; }
    get bufferedAmount() { return 0; }
    get protocol() { return ""; }
    get extensions() { return ""; }
    get binaryType() { return this.#binary; }
    set binaryType(value) { if (value === "blob" || value === "arraybuffer") this.#binary = value; }
    get onopen() { return attribute(this, "open"); }
    set onopen(value) { attribute(this, "open", value ?? null); }
    get onmessage() { return attribute(this, "message"); }
    set onmessage(value) { attribute(this, "message", value ?? null); }
    get onerror() { return attribute(this, "error"); }
    set onerror(value) { attribute(this, "error", value ?? null); }
    get onclose() { return attribute(this, "close"); }
    set onclose(value) { attribute(this, "close", value ?? null); }

    send(message) {
        if (arguments.length === 0) throw new TypeError("WebSocket.send takes a message");
        if (this.#state === 0) throw new DOMException("Sent before connected.", "InvalidStateError");
        if (this.#state !== 1) return;
        const name = typeof message === "object" && message !== null ? tag(message) : "";
        // Bytes are lent to the host: a whole buffer as it is, a view's part as a copy.
        if (name === "[object ArrayBuffer]") send(this.#id, message);
        else if (name === "[object DataView]" || name.endsWith("Array]")) {
            const whole = message.byteOffset === 0 && message.byteLength === message.buffer.byteLength;
            send(this.#id, whole ? message.buffer : message.buffer.slice(message.byteOffset, message.byteOffset + message.byteLength));
        } else send(this.#id, String(message));
    }

    close(code = undefined, reason = undefined) {
        if (code !== undefined) {
            code = Number(code);
            if (code !== 1000 && !(code >= 3000 && code <= 4999)) throw new DOMException("invalid code", "InvalidAccessError");
        }
        const text = reason === undefined ? "" : String(reason);
        const bytes = length(text);
        if (bytes > 123) throw new DOMException(`Reason must be less than 123 bytes; received ${bytes}`, "SyntaxError");
        if (this.#state >= 2) return;
        const status = code === undefined ? 1005 : code;
        const connecting = this.#state === 0;
        const pending = close(this.#id, status, text);
        if (connecting) {
            // The attempt is abandoned: the host answers nobody for it.
            this.#fail(new DOMException("WebSocket was closed before the connection was established", "AbortError"));
            return;
        }
        this.#state = 2;
        apply(then, pending, [() => {
            if (this.#state === 3) return;
            this.#state = 3;
            this.dispatchEvent(new CloseEvent("close", { code: status, reason: text, wasClean: true }));
        }, error => {
            if (this.#state === 3) return;
            this.#fail(error);
        }]);
    }
    get [Symbol.toStringTag]() { return "WebSocket"; }
}

globalThis.WebSocket = WebSocket;
