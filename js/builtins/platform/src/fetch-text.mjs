import { URL, URLSearchParams } from "exact:url";
import { Headers, byteString, request, read, cancel } from "exact:fetch";

const STANDARD = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
// Request options whose effect this host cannot honour: any other value is
// refused by name before a request is posted (LLP 1189 E9).
const OPTIONS = [
    ["redirect", "follow"], ["credentials", "same-origin"], ["mode", "cors"], ["cache", "default"],
    ["keepalive", false], ["integrity", ""], ["referrer", "about:client"], ["referrerPolicy", ""],
    ["priority", "auto"], ["window", null], ["duplex", "half"],
];
// This module is the text path: a fetch that sends text, and a response
// read whole as text. A signal, a body that is bytes or a stream, a clone
// and a body read as bytes or as a stream are exact:bodies, whose fetch
// and Response stand in this module's place where a program links it.
const MORE = " needs exact:bodies, which the build links for a member named body, bytes, arrayBuffer or clone";

// The one body this module holds or sends is text.
function text(body, what) {
    if (typeof body === "object" && !(body instanceof URLSearchParams)) throw new TypeError(what + " body that is not text" + MORE);
    return String(body);
}

let fetched;

class Response {
    #body;
    // The identity of the transfer whose body the host still holds.
    #transfer = 0;
    #used = false;
    #type = "default";
    #url = "";
    static { fetched = (response, url, id) => { response.#type = "basic"; response.#url = url; response.#transfer = id; }; }
    constructor(body = null, init = {}) {
        this.#body = body === null ? "" : text(body, "A Response");
        this.status = init.status === undefined ? 200 : Number(init.status);
        this.statusText = init.statusText === undefined ? "" : String(init.statusText);
        this.headers = new Headers(init.headers);
        if (!Number.isInteger(this.status) || this.status < 200 || this.status > 599) {
            throw new RangeError("response status " + this.status + " is outside 200 to 599");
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
    get body() { throw new TypeError("Response.body" + MORE); }
    // The host decodes the body of a fetched response, when it is read.
    async text() {
        if (this.#used) throw new TypeError("Body is unusable: Body has already been read");
        this.#used = true;
        const id = this.#transfer;
        if (id === 0) return this.#body;
        let value;
        try {
            value = await read(id, 1);
        } catch (error) {
            throw new TypeError("terminated", { cause: error });
        }
        if (typeof value === "string") return value;
        // No text: the host drops the transfer.
        cancel(id);
        throw new TypeError("terminated: the host answered a read with no text");
    }
    async json() { return JSON.parse(await this.text()); }
}

// The readers this module does not hold, each refused by name: reached
// only by a name the build could not read.
for (const [name, fix] of [
    ["arrayBuffer", MORE], ["bytes", MORE], ["clone", MORE],
    ["blob", " is not offered: read arrayBuffer() or bytes()"],
    ["formData", " is not offered: read text() and parse it"],
]) {
    Response.prototype[name] = function () { throw new TypeError("Response." + name + fix); };
}

// An option read by a name the build does not see as a member: a member
// named for a body links the unit that reads one in every form.
function option(init, name) {
    return init[name];
}

let next = 0;

async function fetch(input, init = undefined) {
    const url = new URL(String(input)).href;
    init = init ?? {};
    let method = init.method === undefined ? "GET" : byteString(String(init.method), "A method");
    if (!/^[!#$%&'*+\-.^_`|~0-9a-z]+$/i.test(method)) throw new TypeError(`'${method}' is not a valid HTTP method.`);
    if (STANDARD.includes(method.toUpperCase())) method = method.toUpperCase();
    if (/^(connect|trace|track)$/i.test(method)) throw new TypeError(`'${method}' HTTP method is unsupported.`);
    if (init.signal !== undefined && init.signal !== null) throw new TypeError("fetch with a signal" + MORE);
    for (const [name, fallback] of OPTIONS) {
        const value = init[name];
        if (value !== undefined && value !== fallback) {
            throw new TypeError(`fetch does not offer ${name}: ${String(value)}`);
        }
    }
    const headers = new Headers(init.headers);
    let body = option(init, "body") ?? null;
    if (body !== null) {
        const form = body instanceof URLSearchParams;
        body = text(body, "A fetch");
        if (!headers.has("content-type")) {
            headers.set("content-type", form ? "application/x-www-form-urlencoded;charset=UTF-8" : "text/plain;charset=UTF-8");
        }
        if (method === "GET" || method === "HEAD") throw new TypeError("Request with GET/HEAD method cannot have body.");
    }
    if (next === Number.MAX_SAFE_INTEGER) throw new RangeError("Fetch identities exhausted");
    const id = next + 1;
    const pending = request(id, method, url, [...headers], body);
    next = id;
    let head;
    try {
        head = await pending;
    } catch (error) {
        throw new TypeError("fetch failed", { cause: error });
    }
    try {
        if (typeof head.status !== "number") throw new TypeError("the response head has no status");
        const response = new Response(null, head);
        fetched(response, url, id);
        return response;
    } catch (error) {
        // A head no host may send: the host drops the transfer, and the
        // fetch is rejected with the fault's name.
        cancel(id);
        throw new TypeError("fetch failed: " + error.message, { cause: error });
    }
}

globalThis.Response = Response;
globalThis.fetch = fetch;
