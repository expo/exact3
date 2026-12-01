import { requests, describe, used, stream, consume, clone } from "exact:bodies";
import "exact:abort";

const signals = globalThis[Symbol.for("exact:abort")];
const then = Function.prototype.call.bind(Promise.prototype.then);
const SPENT = { kind: 1, text: "", buffer: null, transfer: null, stream: null, controller: null, used: true,
    aborted: false, failed: false, error: undefined, waiting: null };

// A request a program holds before it is fetched: its method, URL, headers
// and body, and a signal of its own that follows the one it was given.
class Request {
    #method;
    #url;
    #headers;
    #body;
    #signal;
    static {
        // A Request given to fetch or to another Request lends its fields.
        // Its body moves to whoever takes it, and it is spent from then on.
        requests.read = input => typeof input === "object" && input !== null && #method in input ? {
            method: input.#method,
            url: input.#url,
            headers: input.#headers,
            content: input.#body,
            signal: input.#signal,
            take: () => {
                const content = input.#body;
                input.#body = { ...SPENT };
                return content;
            },
        } : null;
    }
    constructor(input, init = undefined) {
        if (arguments.length === 0) throw new TypeError("A Request takes a URL or a Request");
        const made = describe(input, init);
        this.#method = made.method;
        this.#url = made.url;
        this.#headers = made.headers;
        this.#body = made.content;
        this.#signal = signals.following(made.signal);
    }
    get method() { return this.#method; }
    get url() { return this.#url; }
    get headers() { return this.#headers; }
    get signal() { return this.#signal; }
    get destination() { return ""; }
    get referrer() { return "about:client"; }
    get referrerPolicy() { return ""; }
    get mode() { return "cors"; }
    get credentials() { return "same-origin"; }
    get cache() { return "default"; }
    get redirect() { return "follow"; }
    get integrity() { return ""; }
    get keepalive() { return false; }
    get duplex() { return "half"; }
    get bodyUsed() { return used(this.#body); }
    get body() { return stream(this.#body); }
    text() { return consume(this.#body, 0, "Request.text"); }
    json() { return then(consume(this.#body, 0, "Request.json"), JSON.parse); }
    arrayBuffer() { return consume(this.#body, 1, "Request.arrayBuffer"); }
    bytes() { return consume(this.#body, 2, "Request.bytes"); }
    blob() { throw new TypeError("Request.blob is not offered: read arrayBuffer() or bytes()"); }
    formData() { throw new TypeError("Request.formData is not offered: read text() and parse it"); }
    clone() {
        const content = clone(this.#body, "unusable");
        const copy = new Request(this.#url, { method: this.#method, headers: this.#headers, signal: this.#signal });
        copy.#body = content;
        return copy;
    }
    get [Symbol.toStringTag]() { return "Request"; }
}

globalThis.Request = Request;
