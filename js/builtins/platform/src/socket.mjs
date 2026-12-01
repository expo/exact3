import { URL } from "exact:url";

function open(id, url) {}
function send(id, message) {}
function close(id, code, reason) {}
function receive(id) {}

// This module is a socket of text frames with its four handler attributes.
// A socket that is an event target, with listeners and events of their own
// classes, and that takes and sends binary frames, is exact:socket-events,
// whose WebSocket stands in this one's place where a program links it.
const STATES = { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 };
let next = 0;

// A refusal under the name its DOMException has.
function fault(name, message) {
    const error = new Error(message);
    error.name = name;
    return error;
}

// Surfaces from a later job of the same turn, as the turn's own failure.
function report(error) {
    queueMicrotask(() => { throw error; });
}

// A record of an event's fields, to the handler of its type. A handler's
// exception does not stop the socket.
function emit(socket, type, event) {
    const handler = socket["on" + type];
    if (typeof handler !== "function") return;
    event.type = type;
    event.target = socket;
    try {
        handler.call(socket, event);
    } catch (error) {
        report(error);
    }
}

// A connection that was not made, or was lost: an error, then an unclean close.
function fail(socket, error) {
    emit(socket, "error", { error, message: String(error) });
    emit(socket, "close", { code: 1006, reason: "", wasClean: false });
}

class WebSocket {
    #id;
    #state = 0;

    constructor(url, protocols) {
        let parsed;
        try {
            parsed = new URL(String(url));
            parsed.protocol = parsed.protocol.replace("http", "ws");
        } catch {}
        if (parsed?.protocol !== "ws:" && parsed?.protocol !== "wss:") throw fault("SyntaxError", "expected a ws: or wss: url");
        if (parsed.hash) throw fault("SyntaxError", "hash");
        if (protocols !== undefined && String(protocols) !== "") {
            throw new TypeError("WebSocket subprotocols are not offered");
        }
        this.url = parsed.href;
        if (next === Number.MAX_SAFE_INTEGER) throw new RangeError("Socket identities exhausted");
        this.#id = next + 1;
        const pending = open(this.#id, this.url);
        next = this.#id;
        this.#run(pending, null);
    }

    // The life of a connection, from its open; and the end of one, from
    // the program's own close, which has finished when the host says so.
    // One receive is outstanding while the socket is open or closing: the
    // host completes it with the next frame the server sent, with the
    // server's close, or with null once the program's own close has finished.
    async #run(pending, closed) {
        try {
            // An attempt the program abandoned is answered with null, and
            // is closed by then. Null for any other is no connection.
            const answer = await pending;
            if (closed !== null) {
                if (this.#state === 3) return;
                this.#state = 3;
                return emit(this, "close", closed);
            }
            if (this.#state !== 0) return;
            if (answer === null) throw new TypeError("The host opened no connection");
            this.#state = 1;
            emit(this, "open", {});
            for (;;) {
                const data = await receive(this.#id);
                if (this.#state === 3) return;
                if (typeof data === "string") {
                    // A frame that arrives after the program began to close is dropped.
                    if (this.#state === 1) emit(this, "message", { data });
                    continue;
                }
                // Null once the socket is over. The program's own close has
                // finished, and its completion says so; or the host has
                // retired the socket with nothing to tell, and nothing is told.
                if (data === null) {
                    if (this.#state === 1) this.#state = 3;
                    return;
                }
                // The server's close is a record of code and reason.
                if (typeof data.code === "number") {
                    this.#state = 3;
                    return emit(this, "close", { code: data.code, reason: data.reason, wasClean: true });
                }
                // A binary frame is refused by name, and the socket goes
                // on listening. Anything else is a connection lost.
                if (data.byteLength === undefined) {
                    close(this.#id, 1002, "");
                    throw new TypeError("The host sent no frame");
                }
                if (this.#state === 1) report(new TypeError('A binary frame: set binaryType = "arraybuffer" to take one'));
            }
        } catch (error) {
            if (this.#state === 3) return;
            this.#state = 3;
            fail(this, error);
        }
    }

    get readyState() { return this.#state; }

    send(message) {
        if (this.#state === 0) throw fault("InvalidStateError", "Sent before connected.");
        if (this.#state !== 1) return;
        if (typeof message === "object" && message !== null) throw new TypeError("A frame that is not text needs exact:socket-events: name binaryType or a listener to link it");
        send(this.#id, String(message));
    }

    close(code = undefined, reason = undefined) {
        if (code !== undefined) {
            code = Number(code);
            if (code !== 1000 && !(code >= 3000 && code <= 4999)) throw fault("InvalidAccessError", "invalid code");
        }
        const text = reason === undefined ? "" : String(reason);
        // The reason as UTF-8: a close frame holds at most 123 bytes of it.
        const bytes = encodeURIComponent(text).replace(/%../g, "x").length;
        if (bytes > 123) throw fault("SyntaxError", `Reason must be less than 123 bytes; received ${bytes}`);
        if (this.#state >= 2) return;
        const status = code === undefined ? 1005 : code;
        const pending = close(this.#id, status, text);
        // An attempt is abandoned: the host answers nobody for it.
        if (this.#state === 0) {
            this.#state = 3;
            return fail(this, fault("AbortError", "WebSocket was closed before the connection was established"));
        }
        this.#state = 2;
        this.#run(pending, { code: status, reason: text, wasClean: true });
    }
}

// The states by name, and each attribute as it is before a program sets it.
Object.assign(WebSocket, STATES);
Object.assign(WebSocket.prototype, {
    onopen: null, onmessage: null, onclose: null, onerror: null, bufferedAmount: 0, protocol: "", extensions: "",
});

globalThis.WebSocket = WebSocket;

export { open, send, close, receive };
