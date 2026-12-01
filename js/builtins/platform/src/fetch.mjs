function request(id, method, url, headers, body) {}
function read(id, mode) {}
function write(id, chunk) {}
function cancel(id) {}

// The operations of a fetch and its headers. What fetches is one of two
// modules over these: exact:fetch-text, the text path alone, or
// exact:bodies, which reads and sends a body in every form.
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

globalThis.Headers = Headers;

export { Headers, byteString, request, read, write, cancel };
