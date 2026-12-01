import { URL, URLSearchParams } from "exact:url";

function request(method, url, headers, body) {}

// apply(f, receiver, list) as Reflect.apply, bound before application code runs.
const apply = Function.prototype.call.bind(Function.prototype.apply);
const then = Promise.prototype.then;
const STANDARD = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
// Request options whose effect this host cannot honour: any other value is
// refused by name before a request is posted (LLP 1189 E9).
const OPTIONS = [
    ["redirect", "follow"], ["credentials", "same-origin"], ["mode", "cors"], ["cache", "default"],
    ["keepalive", false], ["integrity", ""], ["referrer", "about:client"], ["referrerPolicy", ""],
    ["priority", "auto"], ["window", null],
];

// A rejected fetch, as a declared source's road throws one: the failure's
// kind (`Network`, `Timeout`, `Refused`, `Aborted`) beside its words. The
// host rejects with "Kind: words".
class FetchError extends Error {
    constructor(kind, message) {
        super(message);
        this.name = "FetchError";
        this.kind = kind;
    }
    toString() { return this.name + ": " + this.message; }
}

function fetchError(error) {
    const text = String(error);
    const at = text.indexOf(": ");
    return at < 0 ? new FetchError("Error", text) : new FetchError(text.slice(0, at), text.slice(at + 2));
}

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
        this.#values.set(key, old === undefined ? [text] : [...old, text]);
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

let fetched;

class Response {
    #body;
    #used = false;
    #type = "default";
    #url = "";
    static { fetched = (response, url) => { response.#type = "basic"; response.#url = url; }; }
    constructor(body = null, init = {}) {
        this.#body = body === null ? "" : String(body);
        this.status = init.status === undefined ? 200 : Number(init.status);
        this.statusText = init.statusText === undefined ? "" : String(init.statusText);
        this.headers = new Headers(init.headers);
        if (!Number.isInteger(this.status) || this.status < 200 || this.status > 599) {
            throw new RangeError("Invalid response status");
        }
        if (body !== null && !this.headers.has("content-type")) {
            this.headers.set("content-type", "text/plain;charset=UTF-8");
        }
    }
    get ok() { return this.status >= 200 && this.status < 300; }
    get type() { return this.#type; }
    get url() { return this.#url; }
    get redirected() { return false; }
    get bodyUsed() { return this.#used; }
    get body() { throw new TypeError("Response.body streams are not offered; read text() or json()"); }
    async text() {
        if (this.#used) throw new TypeError("Response body already read");
        this.#used = true;
        return this.#body;
    }
    async json() { return JSON.parse(await this.text()); }
}

function fetch(input, init = {}) {
    return new Promise((resolve, reject) => {
        const url = new URL(String(input)).href;
        init = init ?? {};
        let method = init.method === undefined ? "GET" : byteString(String(init.method), "A method");
        if (!/^[!#$%&'*+\-.^_`|~0-9a-z]+$/i.test(method)) throw new TypeError("Invalid method");
        if (STANDARD.includes(method.toUpperCase())) method = method.toUpperCase();
        if (/^(connect|trace|track)$/i.test(method)) throw new TypeError("Forbidden method " + method);
        if (init.signal !== undefined && init.signal !== null) {
            throw new TypeError("fetch takes no signal: this platform offers no AbortSignal");
        }
        for (const [name, fallback] of OPTIONS) {
            const value = init[name];
            if (value !== undefined && value !== fallback) {
                throw new TypeError(`fetch does not offer ${name}: ${String(value)}`);
            }
        }
        const headers = new Headers(init.headers);
        let body = init.body ?? null;
        if (body instanceof URLSearchParams) {
            body = String(body);
            if (!headers.has("content-type")) headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8");
        } else if (/^\[object (ArrayBuffer|SharedArrayBuffer|DataView|\w+Array)\]$/.test(Object.prototype.toString.call(body))) {
            throw new TypeError("fetch takes text bodies; a byte body is not offered");
        } else if (body !== null) {
            body = String(body);
            if (!headers.has("content-type")) headers.set("content-type", "text/plain;charset=UTF-8");
        }
        if ((method === "GET" || method === "HEAD") && body !== null) {
            throw new TypeError("fetch GET and HEAD accept no body");
        }
        apply(then, request(method, url, [...headers], body), [reply => {
            const response = new Response(reply.body, reply);
            fetched(response, url);
            resolve(response);
        }, error => reject(fetchError(error))]);
    });
}

globalThis.Headers = Headers;
globalThis.Response = Response;
globalThis.fetch = fetch;
