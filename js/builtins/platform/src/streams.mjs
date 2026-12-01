import "exact:text-encoding";

// A ReadableStream with a default controller: a queue, a high-water mark,
// and a pull that runs only when a read is waiting or the queue is below
// the mark. Byte streams, BYOB readers and piping are refused by name.
// apply(f, receiver, list) as Reflect.apply, bound before application code runs.
const apply = Function.prototype.call.bind(Function.prototype.apply);
const then = Promise.prototype.then;
const Bytes = Uint8Array;
const encoder = new TextEncoder();
const decoder = new TextDecoder();
const chain = (promise, done, failed) => apply(then, promise, [done, failed]);
const settled = value => new Promise(resolve => resolve(value));
const quiet = promise => { chain(promise, undefined, () => {}); };

function deferred() {
    let resolve, reject;
    const promise = new Promise((done, failed) => { resolve = done; reject = failed; });
    return { promise, resolve, reject };
}

// The underlying source's method, called with the source as receiver, as a promise.
function call(source, method, args) {
    try {
        return settled(apply(method, source, args));
    } catch (error) {
        return Promise.reject(error);
    }
}

let state, cancel, isStream, isDisturbed, acquire, readInto, end;

class ReadableStreamDefaultController {
    #stream;
    #queue = [];
    #size = 0;
    #started = false;
    #closing = false;
    #pulling = false;
    #again = false;
    #mark;
    #measure;
    #pull;
    #cancel;
    static #made = false;
    static make(stream, source, start, pull, cancelSource, mark, measure) {
        ReadableStreamDefaultController.#made = true;
        const controller = new ReadableStreamDefaultController();
        controller.#stream = stream;
        controller.#mark = mark;
        controller.#measure = measure;
        controller.#pull = pull;
        controller.#cancel = cancelSource;
        const begun = start(controller);
        chain(settled(begun), () => {
            controller.#started = true;
            controller.#fill();
        }, error => controller.error(error));
        return controller;
    }
    constructor() {
        if (!ReadableStreamDefaultController.#made) throw new TypeError("Illegal constructor");
        ReadableStreamDefaultController.#made = false;
    }
    #open() { return !this.#closing && state(this.#stream).state === 0; }
    #wanted() {
        if (!this.#open() || !this.#started) return false;
        const held = state(this.#stream);
        if (held.reader !== null && held.requests.length > 0) return true;
        return this.#mark - this.#size > 0;
    }
    #fill() {
        if (!this.#wanted()) return;
        if (this.#pulling) {
            this.#again = true;
            return;
        }
        this.#pulling = true;
        chain(this.#pull(this), () => {
            this.#pulling = false;
            if (this.#again) {
                this.#again = false;
                this.#fill();
            }
        }, error => this.error(error));
    }
    #release() {
        this.#pull = undefined;
        this.#cancel = undefined;
        this.#measure = undefined;
    }
    get desiredSize() {
        const held = state(this.#stream).state;
        return held === 2 ? null : held === 1 ? 0 : this.#mark - this.#size;
    }
    close() {
        if (!this.#open()) throw new TypeError("Invalid state: Controller is already closed");
        this.#closing = true;
        if (this.#queue.length === 0) {
            this.#release();
            state(this.#stream).close();
        }
    }
    enqueue(chunk = undefined) {
        if (!this.#open()) throw new TypeError("Invalid state: Controller is already closed");
        const held = state(this.#stream);
        if (held.reader !== null && held.requests.length > 0) {
            held.requests.shift().chunk(chunk);
        } else {
            let size = 1;
            if (this.#measure !== undefined) {
                try {
                    size = Number(this.#measure(chunk));
                    if (!(size >= 0) || size === Infinity) throw new RangeError("Invalid chunk size");
                } catch (error) {
                    this.error(error);
                    throw error;
                }
            }
            this.#queue.push([chunk, size]);
            this.#size += size;
        }
        this.#fill();
    }
    error(error = undefined) {
        if (state(this.#stream).state !== 0) return;
        this.#queue = [];
        this.#size = 0;
        this.#release();
        state(this.#stream).fail(error);
    }
    static {
        // The stream's two doors into its controller.
        readInto = (controller, request) => {
            if (controller.#queue.length > 0) {
                const [chunk, size] = controller.#queue.shift();
                controller.#size = Math.max(0, controller.#size - size);
                if (controller.#closing && controller.#queue.length === 0) {
                    controller.#release();
                    state(controller.#stream).close();
                } else {
                    controller.#fill();
                }
                request.chunk(chunk);
            } else {
                state(controller.#stream).requests.push(request);
                controller.#fill();
            }
        };
        // Closes a stream that is still open; one already closed, cancelled
        // or failed stays as it is.
        end = controller => { if (controller.#open()) controller.close(); };
        cancel = (controller, reason) => {
            controller.#queue = [];
            controller.#size = 0;
            const result = controller.#cancel(reason);
            controller.#release();
            return result;
        };
    }
}

class ReadableStreamDefaultReader {
    #stream = null;
    #closed;
    constructor(stream) {
        if (!isStream(stream)) throw new TypeError("A reader takes a ReadableStream");
        const held = state(stream);
        if (held.reader !== null) throw new TypeError("Invalid state: ReadableStream is locked");
        this.#stream = stream;
        this.#closed = deferred();
        quiet(this.#closed.promise);
        held.reader = this;
        held.closed = this.#closed;
        if (held.state === 1) this.#closed.resolve(undefined);
        else if (held.state === 2) this.#closed.reject(held.error);
    }
    get closed() { return this.#closed.promise; }
    read() {
        if (this.#stream === null) return Promise.reject(new TypeError("Invalid state: The reader is not attached to a stream"));
        const answer = deferred();
        take(this.#stream, {
            chunk: value => answer.resolve({ value, done: false }),
            close: () => answer.resolve({ value: undefined, done: true }),
            error: error => answer.reject(error),
        });
        return answer.promise;
    }
    releaseLock() {
        if (this.#stream === null) return;
        const held = state(this.#stream);
        const released = new TypeError("Invalid state: Releasing reader");
        if (held.state === 0) this.#closed.reject(released);
        else {
            this.#closed = deferred();
            quiet(this.#closed.promise);
            this.#closed.reject(released);
        }
        held.reader = null;
        held.closed = null;
        this.#stream = null;
        const requests = held.requests;
        held.requests = [];
        for (const request of requests) request.error(released);
    }
    cancel(reason = undefined) {
        if (this.#stream === null) return Promise.reject(new TypeError("Invalid state: The reader is not attached to a stream"));
        return abandon(this.#stream, reason);
    }
}

// One read through the stream's reader: from the queue, or waiting.
function take(stream, request) {
    const held = state(stream);
    held.disturbed = true;
    if (held.state === 1) request.close();
    else if (held.state === 2) request.error(held.error);
    else readInto(held.controller, request);
}

function abandon(stream, reason) {
    const held = state(stream);
    held.disturbed = true;
    if (held.state === 1) return settled(undefined);
    if (held.state === 2) return Promise.reject(held.error);
    held.close();
    return chain(cancel(held.controller, reason), () => undefined);
}

// A stream over algorithms of this module, not an underlying source object.
const OWN = {};
function made(start, pull, stop, mark = 1) {
    return new ReadableStream(OWN, { start, pull, stop, mark });
}

// Both branches see every chunk; the source is cancelled when both are.
function tee(stream) {
    const reader = new ReadableStreamDefaultReader(stream);
    let reading = false, again = false, left = false, right = false, leftReason, rightReason;
    let first, second;
    const both = deferred();
    const pull = () => {
        if (reading) {
            again = true;
            return settled(undefined);
        }
        reading = true;
        take(stream, {
            chunk: value => queueMicrotask(() => {
                again = false;
                if (!left) state(first).controller.enqueue(value);
                if (!right) state(second).controller.enqueue(value);
                reading = false;
                if (again) pull();
            }),
            close: () => {
                reading = false;
                if (!left) state(first).controller.close();
                if (!right) state(second).controller.close();
                if (!left || !right) both.resolve(undefined);
            },
            error: () => { reading = false; },
        });
        return settled(undefined);
    };
    const stop = () => {
        if (left && right) both.resolve(abandon(stream, [leftReason, rightReason]));
        return both.promise;
    };
    first = made(() => {}, pull, reason => { left = true; leftReason = reason; return stop(); });
    second = made(() => {}, pull, reason => { right = true; rightReason = reason; return stop(); });
    chain(reader.closed, undefined, error => {
        state(first).controller.error(error);
        state(second).controller.error(error);
        if (!left || !right) both.resolve(undefined);
    });
    return [first, second];
}

const AsyncIteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf(async function* () {}).prototype);

// An async iterator over a stream. Its first read waits one job, so a
// stream made in the same job has started and pulled before it is read.
function iterate(stream, preventCancel) {
    const reader = new ReadableStreamDefaultReader(stream);
    let finished = false, started = false, ongoing;
    const next = () => {
        if (finished) return settled({ value: undefined, done: true });
        const answer = deferred();
        take(stream, {
            chunk: value => { ongoing = undefined; answer.resolve({ value, done: false }); },
            close: () => {
                ongoing = undefined;
                finished = true;
                reader.releaseLock();
                answer.resolve({ value: undefined, done: true });
            },
            error: error => {
                ongoing = undefined;
                finished = true;
                reader.releaseLock();
                answer.reject(error);
            },
        });
        return answer.promise;
    };
    async function leave(value) {
        if (finished) return { value, done: true };
        finished = true;
        if (!preventCancel) {
            const result = reader.cancel(value);
            reader.releaseLock();
            await result;
            return { value, done: true };
        }
        reader.releaseLock();
        return { value, done: true };
    }
    const iterator = Object.create(AsyncIteratorPrototype);
    iterator.next = () => {
        if (!started) {
            started = true;
            ongoing = settled(undefined);
        }
        return ongoing = ongoing === undefined ? next() : chain(ongoing, next, next);
    };
    iterator.return = value => {
        started = true;
        return ongoing = ongoing === undefined ? leave(value) : chain(ongoing, () => leave(value), () => leave(value));
    };
    return iterator;
}

class ReadableStream {
    #held = { state: 0, error: undefined, reader: null, closed: null, requests: [], disturbed: false, controller: null, close: null, fail: null };
    static {
        state = stream => stream.#held;
        isStream = value => typeof value === "object" && value !== null && #held in value;
        isDisturbed = stream => stream.#held.disturbed;
        acquire = stream => new ReadableStreamDefaultReader(stream);
    }
    constructor(source = undefined, strategy = undefined) {
        if (source === OWN) return this.#adopt(undefined, strategy.start, strategy.pull, strategy.stop, strategy.mark, undefined);
        if (source === null) throw new TypeError("A ReadableStream takes an underlying source object");
        if (source !== undefined && source.type !== undefined) {
            throw new TypeError(`ReadableStream type ${String(source.type)} is not offered: enqueue Uint8Array chunks on a default stream`);
        }
        const mark = strategy?.highWaterMark === undefined ? 1 : Number(strategy.highWaterMark);
        if (!(mark >= 0)) throw new RangeError("Invalid highWaterMark");
        const measure = strategy?.size;
        if (measure !== undefined && typeof measure !== "function") throw new TypeError("A strategy's size is a function");
        const { start, pull, cancel: stop } = source ?? {};
        for (const method of [start, pull, stop]) {
            if (method !== undefined && typeof method !== "function") throw new TypeError("An underlying source's methods are functions");
        }
        this.#adopt(
            source,
            start === undefined ? () => {} : controller => apply(start, source, [controller]),
            pull === undefined ? () => settled(undefined) : controller => call(source, pull, [controller]),
            stop === undefined ? () => settled(undefined) : reason => call(source, stop, [reason]),
            mark, measure,
        );
    }
    #adopt(source, start, pull, stop, mark, measure) {
        const held = this.#held;
        held.close = () => {
            held.state = 1;
            if (held.reader === null) return;
            held.closed.resolve(undefined);
            const requests = held.requests;
            held.requests = [];
            for (const request of requests) request.close();
        };
        held.fail = error => {
            held.state = 2;
            held.error = error;
            if (held.reader === null) return;
            held.closed.reject(error);
            const requests = held.requests;
            held.requests = [];
            for (const request of requests) request.error(error);
        };
        held.controller = ReadableStreamDefaultController.make(this, source, start, pull, stop, mark, measure);
    }
    get locked() { return this.#held.reader !== null; }
    cancel(reason = undefined) {
        if (this.#held.reader !== null) return Promise.reject(new TypeError("Invalid state: ReadableStream is locked"));
        return abandon(this, reason);
    }
    getReader(options = undefined) {
        if (options !== undefined && options !== null && options.mode !== undefined) {
            throw new TypeError(`ReadableStream reader mode ${String(options.mode)} is not offered: read whole chunks with the default reader`);
        }
        return new ReadableStreamDefaultReader(this);
    }
    tee() { return tee(this); }
    values(options = undefined) { return iterate(this, Boolean(options?.preventCancel)); }
    [Symbol.asyncIterator](options = undefined) { return iterate(this, Boolean(options?.preventCancel)); }
    pipeTo() { throw new TypeError("ReadableStream.pipeTo is not offered: read with getReader() or for await"); }
    pipeThrough() { throw new TypeError("ReadableStream.pipeThrough is not offered: read with getReader() or for await"); }
    get [Symbol.toStringTag]() { return "ReadableStream"; }
}
// A stream over algorithms a module supplies, with its controller.
function make(pull, stop, mark) {
    const stream = made(() => {}, controller => {
        try {
            return settled(pull(controller));
        } catch (error) {
            return Promise.reject(error);
        }
    }, reason => settled(stop(reason)), mark);
    return [stream, state(stream).controller];
}

// A stream whose bytes were already read another way: closed and disturbed.
function spent() {
    const stream = made(() => {}, () => settled(undefined), () => settled(undefined));
    state(stream).controller.close();
    state(stream).disturbed = true;
    return stream;
}

// The stream of a body record of the fetch module. The host's side of a
// transfer is read by `more` when a reader waits; text or bytes held in
// the heap are one chunk, and the end follows in a later job unless the
// reader cancelled before it.
function open(body, more, stop) {
    if (body.used) {
        body.stream = spent();
    } else if (body.kind === 3) {
        const [flow, controller] = make(sink => chain(more(), chunk => {
            if (chunk === null) sink.close();
            else sink.enqueue(new Bytes(chunk));
        }, error => sink.error(error)), stop, 0);
        body.stream = flow;
        body.controller = controller;
        if (body.failed) controller.error(body.error);
    } else {
        const bytes = body.kind === 1 ? encoder.encode(body.text) : new Bytes(body.buffer);
        body.stream = make(sink => {
            if (bytes.byteLength > 0) sink.enqueue(bytes);
            queueMicrotask(() => end(sink));
        }, () => {}, 0)[0];
    }
}

function join(chunks) {
    let length = 0;
    for (const chunk of chunks) length += chunk.byteLength;
    const whole = new Bytes(length);
    let at = 0;
    for (const chunk of chunks) {
        whole.set(chunk, at);
        at += chunk.byteLength;
    }
    return whole;
}

// Every chunk of a stream, as one Uint8Array.
function drain(flow) {
    const reader = new ReadableStreamDefaultReader(flow);
    const chunks = [];
    const step = () => chain(reader.read(), item => {
        if (item.done) return join(chunks);
        if (!(item.value instanceof Bytes)) throw new TypeError("Received non-Uint8Array chunk");
        chunks.push(item.value);
        return step();
    });
    return step();
}

// A stream sent as a request body. The first chunk is written at once
// and each later one when the host has taken the one before, whatever
// value its completion carries; one chunk is read ahead of that demand,
// and a source that fails drops it. A chunk's buffer is lent when the
// chunk is all of it, and its part copied otherwise.
function upload(flow, write, stopped, broken) {
    const reader = new ReadableStreamDefaultReader(flow);
    let ahead, wanted = true, failed = false, failure;
    const send = () => {
        if (stopped() || !wanted) return;
        if (failed) return broken(failure);
        if (ahead === undefined) return;
        const item = ahead;
        ahead = undefined;
        wanted = false;
        if (item.done) {
            chain(write(null), undefined, unsent);
        } else if (!(item.value instanceof Bytes)) {
            failed = wanted = true;
            failure = new TypeError("Received non-Uint8Array chunk");
            send();
        } else {
            const view = item.value;
            const whole = view.byteOffset === 0 && view.byteLength === view.buffer.byteLength;
            chain(write(whole ? view.buffer : view.buffer.slice(view.byteOffset, view.byteOffset + view.byteLength)), () => {
                wanted = true;
                send();
            }, unsent);
            advance();
        }
    };
    // A write the host completes with a failure: the transfer is over,
    // the source is told and nothing more is sent.
    const unsent = error => {
        if (stopped()) return;
        broken(error, true);
        quiet(reader.cancel(error));
    };
    const lost = error => {
        failed = true;
        failure = error;
        ahead = undefined;
        send();
    };
    const advance = () => chain(reader.read(), item => { ahead = item; send(); }, lost);
    chain(reader.closed, undefined, lost);
    advance();
    return reader;
}

// What a body needs of streams and bytes, for the fetch module, which links
// neither unless a program reads a body as a stream or as bytes.
const hooks = Object.freeze({
    isStream,
    locked: stream => state(stream).reader !== null,
    disturbed: isDisturbed,
    open,
    drain,
    upload,
    tee,
    wrap: buffer => new Bytes(buffer),
    encode: text => encoder.encode(text),
    decode: bytes => decoder.decode(bytes),
    join,
});
Object.defineProperty(globalThis, Symbol.for("exact:streams"), { value: hooks });

globalThis.ReadableStream = ReadableStream;
