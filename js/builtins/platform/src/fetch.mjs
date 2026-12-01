import { URL, URLSearchParams } from "exact:url";

function request(id, method, url, headers, body) {}
function read(id, mode) {}
function write(id, chunk) {}
function cancel(id) {}

// apply(f, receiver, list) as Reflect.apply, bound before application code runs.
const apply = Function.prototype.call.bind(Function.prototype.apply);
const then = Promise.prototype.then;
const chain = (promise, done, failed) => apply(then, promise, [done, failed]);
const tag = Function.prototype.call.bind(Object.prototype.toString);
// Streams and byte views, and abort signals, are their own units: a
// program that uses neither links neither, and this module reaches each
// through the record its module leaves under a registered symbol.
const STREAMS = Symbol.for("exact:streams");
const ABORT = Symbol.for("exact:abort");
const STANDARD = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
// Request options whose effect this host cannot honour: any other value is
// refused by name before a request is posted (LLP 1189 E9).
const OPTIONS = [
    ["redirect", "follow"], ["credentials", "same-origin"], ["mode", "cors"], ["cache", "default"],
    ["keepalive", false], ["integrity", ""], ["referrer", "about:client"], ["referrerPolicy", ""],
    ["priority", "auto"], ["window", null], ["duplex", "half"],
];
const NULL_BODY = [101, 103, 204, 205, 304];
const BYTES = /^\[object (ArrayBuffer|DataView|\w+Array)\]$/;

function byteString(text, what) {
    if (/[^\x00-\xff]/.test(text)) throw new TypeError(what + " must be a byte string");
    return text;
}

function headerName(name) {
    const key = byteString(String(name), "A header name").toLowerCase();
    if (!/^[!#$%&'*+\-.^_`|~0-9a-z]+$/.test(key)) throw new TypeError("Invalid header name");
    return key;
}

function headerValue(value) {
    const text = byteString(String(value), "A header value").replace(/^[ \t\r\n]+|[ \t\r\n]+$/g, "");
    if (/[\0\r\n]/.test(text)) throw new TypeError("Invalid header value");
    return text;
}

class Headers {
    #values = new Map();

    constructor(init = undefined) {
        if (init === undefined) return;
        if (init === null || (typeof init !== "object" && typeof init !== "function")) {
            throw new TypeError("Headers takes a record or a sequence of pairs");
        }
        if (typeof init[Symbol.iterator] === "function") {
            for (const pair of init) {
                const items = Array.from(pair);
                if (items.length !== 2) throw new TypeError("Expected a header pair");
                this.append(items[0], items[1]);
            }
        } else {
            for (const key of Object.keys(init)) this.append(key, init[key]);
        }
    }

    append(name, value) {
        const key = headerName(name);
        const text = headerValue(value);
        const old = this.#values.get(key);
        if (old === undefined) this.#values.set(key, [text]);
        else old.push(text);
    }
    get(name) {
        const values = this.#values.get(headerName(name));
        return values === undefined ? null : values.join(", ");
    }
    getSetCookie() { return [...(this.#values.get("set-cookie") ?? [])]; }
    set(name, value) { this.#values.set(headerName(name), [headerValue(value)]); }
    has(name) { return this.#values.has(headerName(name)); }
    delete(name) { this.#values.delete(headerName(name)); }
    *entries() {
        const keys = Array.from(this.#values.keys()).sort();
        for (const key of keys) {
            const values = this.#values.get(key);
            if (values === undefined) continue;
            if (key === "set-cookie") for (const value of values) yield [key, value];
            else yield [key, values.join(", ")];
        }
    }
    *keys() { for (const pair of this.entries()) yield pair[0]; }
    *values() { for (const pair of this.entries()) yield pair[1]; }
    forEach(callback, receiver) {
        for (const [key, value] of this.entries()) callback.call(receiver, value, key, this);
    }
    [Symbol.iterator]() { return this.entries(); }
}

function need(what) {
    const hooks = globalThis[STREAMS];
    if (hooks === undefined) {
        throw new TypeError(`${what} needs exact:streams: grant BuiltinUnit::Streams in the manifest`);
    }
    return hooks;
}

// A body is null or a record of where its bytes are: text (1) or bytes (2)
// in the heap, the host's side of a transfer (3), or a stream the program
// made or a clone's branch (4). `stream` is set once the body is read as one.
function made(kind, fields) {
    return { kind, text: "", buffer: null, transfer: null, stream: null, controller: null, used: false,
        aborted: false, failed: false, error: undefined, waiting: null, ...fields };
}

// The body a constructor's argument becomes, and the content type it implies.
function extract(value) {
    if (value === null || value === undefined) return [null, null];
    if (typeof value === "string") return [made(1, { text: value }), "text/plain;charset=UTF-8"];
    if (value instanceof URLSearchParams) {
        return [made(1, { text: String(value) }), "application/x-www-form-urlencoded;charset=UTF-8"];
    }
    const name = tag(value);
    // A copy of the bytes as they are now; the program's buffer stays its own.
    if (name === "[object ArrayBuffer]") return [made(2, { buffer: value.slice(0) }), null];
    if (BYTES.test(name)) {
        return [made(2, { buffer: value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength) }), null];
    }
    const hooks = globalThis[STREAMS];
    if (hooks !== undefined && hooks.isStream(value)) {
        if (hooks.locked(value) || hooks.disturbed(value)) {
            throw new TypeError("Response body object should not be disturbed or locked");
        }
        return [made(4, { stream: value }), null];
    }
    return [made(1, { text: String(value) }), "text/plain;charset=UTF-8"];
}

function used(body) {
    return body !== null && (body.used || (body.stream !== null && globalThis[STREAMS].disturbed(body.stream)));
}

function unusable(body) {
    return used(body) || (body !== null && body.stream !== null && globalThis[STREAMS].locked(body.stream));
}

// One read of the host's side of a body. A transfer cancelled while the
// read was out answers nobody: whoever waited was told when it was cancelled.
function pull(transfer, mode) {
    return new Promise((resolve, reject) => {
        chain(read(transfer.id, mode), value => {
            if (transfer.cancelled) return;
            // Text for a read of text; bytes otherwise, or null at the end
            // of a body read by chunks. Anything else ends the transfer.
            const fits = mode === 1 ? typeof value === "string"
                : (value === null && mode === 0) || tag(value) === "[object ArrayBuffer]";
            if (!fits) {
                stop(transfer);
                reject(new TypeError(`terminated: the host answered a read with no ${mode === 1 ? "text" : "bytes"}`));
                return;
            }
            if (value === null || mode !== 0) transfer.over = true;
            resolve(value);
        }, error => {
            if (transfer.cancelled) return;
            // A failure ends the transfer: the host holds nothing more of it.
            transfer.over = true;
            stop(transfer);
            reject(new TypeError("terminated", { cause: error }));
        });
    });
}

// The host is told once, and only while it still holds part of the
// transfer. It answers with the failure the transfer had already ended
// in, when it had and nobody had read that far.
function stop(transfer) {
    if (transfer.cancelled) return undefined;
    transfer.cancelled = true;
    const failure = transfer.over ? undefined : cancel(transfer.id);
    transfer.over = true;
    return failure;
}

// The body as a ReadableStream, made on first use and pulled by demand:
// the host is read only when a reader waits.
function stream(body) {
    if (body === null) return null;
    if (body.stream === null) {
        need("A body stream").open(body, () => pull(body.transfer, 0), () => stop(body.transfer));
    }
    return body.stream;
}

// The whole body: as text (0), an ArrayBuffer (1) or a Uint8Array (2).
function consume(body, how, what) {
    return new Promise((resolve, reject) => {
        if (body === null) {
            resolve(how === 0 ? "" : how === 1 ? need(what).join([]).buffer : need(what).join([]));
            return;
        }
        if (unusable(body)) throw new TypeError("Body is unusable: Body has already been read");
        if (body.aborted) {
            throw new (globalThis[ABORT].DOMException)("The operation was aborted.", "AbortError");
        }
        if (body.stream !== null) {
            const hooks = need(what);
            chain(hooks.drain(body.stream), bytes => {
                resolve(how === 0 ? hooks.decode(bytes) : how === 1 ? bytes.buffer : bytes);
            }, reject);
            return;
        }
        // Bytes, read or held, pass through the streams unit, which links
        // the byte views; text read as text does not.
        const hooks = how !== 0 || body.kind === 2 ? need(what) : undefined;
        body.used = true;
        if (body.failed) {
            // As a read of the failed stream would: one job later.
            chain(Promise.reject(body.error), undefined, reject);
        } else if (body.kind === 1) {
            if (how === 0) {
                const text = body.text.replace(/[\ud800-\udfff]/gu, "�");
                resolve(text.charCodeAt(0) === 0xfeff ? text.slice(1) : text);
            } else {
                const bytes = hooks.encode(body.text);
                resolve(how === 1 ? bytes.buffer : bytes);
            }
        } else if (body.kind === 2) {
            resolve(how === 0 ? hooks.decode(hooks.wrap(body.buffer)) : how === 1 ? body.buffer : hooks.wrap(body.buffer));
        } else {
            // The host decodes text; bytes arrive as the host's own buffer.
            body.waiting = reject;
            chain(pull(body.transfer, how === 0 ? 1 : 2), value => {
                body.waiting = null;
                resolve(how === 2 ? hooks.wrap(value) : value);
            }, error => {
                body.waiting = null;
                reject(error);
            });
        }
    });
}

// A second body with the same bytes. Text and bytes in the heap are shared
// or copied; anything streamed is split so both read every chunk.
function clone(body, refusal) {
    if (body === null) return null;
    if (unusable(body)) throw new TypeError(refusal);
    if (body.stream === null && body.kind === 1) return made(1, { text: body.text });
    if (body.stream === null && body.kind === 2) return made(2, { buffer: body.buffer.slice(0) });
    const [first, second] = need("clone").tee(stream(body));
    body.stream = first;
    return made(4, { stream: second, aborted: body.aborted });
}

// A fetch's signal fired: whoever reads the response body is told now. A
// transfer that had already failed keeps that failure, not the abort.
function fail(body, reason, failure) {
    if (body === null) return;
    let error;
    if (typeof failure === "string") {
        error = new TypeError("terminated", { cause: failure });
    } else {
        error = reason ? reason : new (globalThis[ABORT].DOMException)("The operation was aborted.", "AbortError");
        body.aborted = true;
    }
    body.failed = true;
    body.error = error;
    if (body.controller !== null) body.controller.error(error);
    const waiting = body.waiting;
    body.waiting = null;
    if (waiting !== null) waiting(error);
}

function status(init, what) {
    const code = init?.status === undefined ? 200 : Number(init.status);
    if (!Number.isInteger(code) || code < 200 || code > 599) {
        throw new RangeError('init["status"] must be in the range of 200 to 599, inclusive.');
    }
    return code;
}

let fetched, bodyOf;

class Response {
    #body = null;
    #type = "default";
    #url = "";
    #status = 200;
    #statusText = "";
    #headers;
    static {
        fetched = (head, url, transfer) => {
            const code = head === null || typeof head !== "object" ? undefined : head.status;
            if (typeof code !== "number" || !(code >= 200 && code <= 599)) {
                throw new TypeError(`response status ${String(code)} is outside 200 to 599`);
            }
            const response = new Response(null, head);
            response.#type = "basic";
            response.#url = url;
            response.#body = made(3, { transfer });
            return response;
        };
        bodyOf = response => response.#body;
    }
    constructor(body = null, init = undefined) {
        this.#status = status(init);
        this.#statusText = init?.statusText === undefined ? "" : String(init.statusText);
        this.#headers = new Headers(init?.headers ?? undefined);
        const [content, type] = extract(body);
        if (content !== null && NULL_BODY.includes(this.#status)) {
            throw new TypeError("Response constructor: Invalid response status code " + this.#status);
        }
        this.#body = content;
        if (type !== null && !this.#headers.has("content-type")) this.#headers.set("content-type", type);
    }
    static error() {
        const response = new Response();
        response.#type = "error";
        response.#status = 0;
        return response;
    }
    static redirect(url, code = 302) {
        const location = new URL(String(url)).href;
        if (![301, 302, 303, 307, 308].includes(Number(code))) throw new RangeError("Invalid status code " + code);
        const response = new Response(null, { headers: { location } });
        response.#status = Number(code);
        return response;
    }
    static json(data, init = undefined) {
        const text = JSON.stringify(data);
        if (text === undefined) throw new TypeError("Response.json takes a value JSON can hold");
        const response = new Response(text, init);
        if (init?.headers === undefined || !new Headers(init.headers).has("content-type")) {
            response.#headers.set("content-type", "application/json");
        }
        return response;
    }
    get ok() { return this.#status >= 200 && this.#status < 300; }
    get status() { return this.#status; }
    get statusText() { return this.#statusText; }
    get headers() { return this.#headers; }
    get type() { return this.#type; }
    get url() { return this.#url; }
    get redirected() { return false; }
    get bodyUsed() { return used(this.#body); }
    get body() { return stream(this.#body); }
    text() { return consume(this.#body, 0, "Response.text"); }
    json() { return chain(consume(this.#body, 0, "Response.json"), JSON.parse); }
    arrayBuffer() { return consume(this.#body, 1, "Response.arrayBuffer"); }
    bytes() { return consume(this.#body, 2, "Response.bytes"); }
    blob() { throw new TypeError("Response.blob is not offered: read arrayBuffer() or bytes()"); }
    formData() { throw new TypeError("Response.formData is not offered: read text() and parse it"); }
    clone() {
        const body = clone(this.#body, "Response.clone: Body has already been consumed.");
        const copy = new Response(null, { status: this.#status === 0 ? 200 : this.#status, statusText: this.#statusText, headers: this.#headers });
        copy.#status = this.#status;
        copy.#type = this.#type;
        copy.#url = this.#url;
        copy.#body = body;
        return copy;
    }
}

// What a Request module adds: how to read a Request given as an input.
const requests = { read: null };
// An option read by a name the build does not see as a member: a member
// named for a body links the streams unit, and this module reads no stream.
function option(init, name) {
    return init[name];
}

// A fetch's or a Request's arguments as one record. A Request given as
// the input lends its fields; `init` overrides them.
function describe(input, init) {
    if (init !== undefined && init !== null && typeof init !== "object") throw new TypeError("Request options are an object");
    init = init ?? {};
    const base = requests.read === null ? null : requests.read(input);
    const url = base === null ? new URL(String(input)).href : base.url;
    let method = base === null ? "GET" : base.method;
    if (init.method !== undefined) {
        method = byteString(String(init.method), "A method");
        if (!/^[!#$%&'*+\-.^_`|~0-9a-z]+$/i.test(method)) throw new TypeError(`'${method}' is not a valid HTTP method.`);
        if (STANDARD.includes(method.toUpperCase())) method = method.toUpperCase();
        if (/^(connect|trace|track)$/i.test(method)) throw new TypeError(`'${method}' HTTP method is unsupported.`);
    }
    for (const [name, fallback] of OPTIONS) {
        const value = init[name];
        if (value !== undefined && value !== fallback) {
            throw new TypeError(`fetch does not offer ${name}: ${String(value)}`);
        }
    }
    const headers = new Headers(init.headers ?? (base === null ? undefined : base.headers));
    let signal = base === null ? null : base.signal;
    if (init.signal !== undefined) {
        signal = init.signal;
        if (signal !== null && !(globalThis[ABORT] !== undefined && globalThis[ABORT].isSignal(signal))) {
            throw new TypeError("RequestInit: Expected signal to be an instance of AbortSignal.");
        }
    }
    let content = null;
    const given = option(init, "body");
    if (given !== undefined && given !== null) {
        const [made, type] = extract(given);
        content = made;
        if (type !== null && !headers.has("content-type")) headers.set("content-type", type);
        if (content.kind === 4 && init.duplex !== "half") {
            throw new TypeError("RequestInit: duplex option is required when sending a body.");
        }
    } else if (base !== null && base.content !== null) {
        if (unusable(base.content)) {
            throw new TypeError("Cannot construct a Request with a Request object that has already been used.");
        }
        content = base.content;
    }
    if ((method === "GET" || method === "HEAD") && content !== null) {
        throw new TypeError("Request with GET/HEAD method cannot have body.");
    }
    // The input's body moves to this request, once nothing can refuse
    // the request, and the input is spent.
    if (content !== null && base !== null && content === base.content) base.take();
    return { method, url, headers, content, signal };
}

let next = 0;

function begin(input, init) {
    return new Promise((resolve, reject) => {
        const { method, url, headers, content: body, signal } = describe(input, init);
        const signals = globalThis[ABORT];
        if (signal !== null && signals.aborted(signal)) {
            // Aborted before the call: nothing is sent.
            if (body !== null && body.stream !== null) chain(body.stream.cancel(signals.reason(signal)), undefined, () => {});
            reject(signals.reason(signal));
            return;
        }
        if (next === Number.MAX_SAFE_INTEGER) throw new RangeError("Fetch identities exhausted");
        const transfer = { id: next + 1, over: false, cancelled: false };
        const hooks = body !== null && body.stream !== null ? need("A streamed request body") : undefined;
        if (body !== null) body.used = true;
        const pending = request(transfer.id, method, url, [...headers],
            body === null ? null : hooks !== undefined ? true : body.kind === 1 ? body.text : body.buffer);
        next = transfer.id;
        let response = null, open = true, reader = null;
        const refuse = error => {
            if (!open) return;
            open = false;
            reject(error);
        };
        if (signal !== null) {
            signals.listen(signal, () => {
                const reason = signals.reason(signal);
                const failure = stop(transfer);
                refuse(reason);
                if (reader !== null) chain(reader.cancel(reason), undefined, () => {});
                if (response !== null) fail(bodyOf(response), reason, failure);
            });
        }
        chain(pending, head => {
            if (transfer.cancelled) return;
            try {
                response = fetched(head, url, transfer);
            } catch (error) {
                // A head no host may send: the host drops the transfer and
                // the fetch is rejected with the fault's name.
                stop(transfer);
                refuse(new TypeError("fetch failed: " + error.message, { cause: error }));
                return;
            }
            open = false;
            resolve(response);
        }, error => {
            if (transfer.cancelled) return;
            transfer.over = true;
            stop(transfer);
            refuse(new TypeError("fetch failed", { cause: error }));
        });
        if (hooks === undefined) return;
        // A streamed request body: the streams unit reads it and hands
        // each chunk here to write.
        // The source failed, or the host could not send a chunk: the
        // second is a transfer already over, with nothing to cancel.
        // Either rejects the fetch, or fails the body of its response.
        reader = hooks.upload(body.stream, chunk => write(transfer.id, chunk), () => transfer.cancelled, (error, over) => {
            if (over) transfer.over = true;
            stop(transfer);
            refuse(new TypeError("fetch failed", { cause: error }));
            if (response !== null) fail(bodyOf(response), undefined, String(error));
        });
    });
}

// The result passes through one await, as an async function's does.
async function fetch(input, init = undefined) {
    return await begin(input, init);
}

globalThis.Headers = Headers;
globalThis.Response = Response;
globalThis.fetch = fetch;

export { Headers, requests, describe, extract, used, stream, consume, clone };
