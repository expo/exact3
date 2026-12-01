import { DOMException, Event, EventTarget, attribute, signals } from "exact:events";

// Abort signals are ordinary realm objects; only AbortSignal.timeout
// reaches the host, through the session's timers, which are a unit of
// their own: a program that names `timeout` links it.
// apply(f, receiver, list) as Reflect.apply, bound before application code runs.
const apply = Function.prototype.call.bind(Function.prototype.apply);
// Read by a name the build does not see as a use of the timers' global.
const reach = (object, name) => object[name];
const arm = reach(globalThis, "setTimeout");

const MADE = {};
let abort, follow, isSignal;

class AbortSignal extends EventTarget {
    #aborted = false;
    #reason = undefined;
    // What follows this signal, a dependent signal's sources, and the
    // dependents of a source: each made when first needed.
    #algorithms = null;
    #sources = null;
    #dependents = null;
    static {
        abort = (signal, reason) => {
            if (signal.#aborted) return;
            signal.#aborted = true;
            signal.#reason = reason;
            const dependents = [];
            for (const dependent of signal.#dependents ?? []) {
                if (dependent.#aborted) continue;
                dependent.#aborted = true;
                dependent.#reason = reason;
                dependents.push(dependent);
            }
            signal.#dependents = null;
            signal.#run();
            for (const dependent of dependents) dependent.#run();
        };
        follow = (signal, algorithm) => {
            if (!(#aborted in signal)) throw new TypeError("Expected an AbortSignal");
            if (!signal.#aborted) (signal.#algorithms ??= []).push(algorithm);
        };
        isSignal = value => typeof value === "object" && value !== null && #aborted in value;
    }
    constructor(made = undefined) {
        if (made !== MADE) throw new TypeError("Illegal constructor");
        super();
    }
    #run() {
        const algorithms = this.#algorithms ?? [];
        this.#algorithms = null;
        for (const algorithm of algorithms) algorithm();
        this.dispatchEvent(new Event("abort"));
    }
    static abort(reason = undefined) {
        const signal = new AbortSignal(MADE);
        signal.#aborted = true;
        signal.#reason = reason === undefined ? new DOMException("This operation was aborted", "AbortError") : reason;
        return signal;
    }
    static timeout(milliseconds) {
        const delay = Number(milliseconds);
        if (!Number.isFinite(delay) || delay < 0 || delay > Number.MAX_SAFE_INTEGER) {
            throw new TypeError("AbortSignal.timeout takes a whole number of milliseconds");
        }
        if (arm === undefined) throw new TypeError("AbortSignal.timeout needs exact:timers: grant BuiltinUnit::Timers in the manifest");
        const signal = new AbortSignal(MADE);
        // A timer holds at most 2^31 - 1 milliseconds: a longer wait is several.
        const wait = left => left > 0x7fffffff ? arm(() => wait(left - 0x7fffffff), 0x7fffffff)
            : arm(() => abort(signal, new DOMException("The operation was aborted due to timeout", "TimeoutError")), left);
        wait(Math.trunc(delay));
        return signal;
    }
    static any(signals) {
        const list = Array.from(signals);
        const result = new AbortSignal(MADE);
        for (const signal of list) {
            if (typeof signal !== "object" || signal === null || !(#aborted in signal)) {
                throw new TypeError("AbortSignal.any takes AbortSignals");
            }
        }
        for (const signal of list) {
            if (signal.#aborted) {
                result.#aborted = true;
                result.#reason = signal.#reason;
                return result;
            }
        }
        const sources = result.#sources = new Set();
        for (const signal of list) {
            for (const source of signal.#sources ?? [signal]) {
                if (sources.has(source)) continue;
                sources.add(source);
                (source.#dependents ??= []).push(result);
            }
        }
        return result;
    }
    get aborted() { return this.#aborted; }
    get reason() { return this.#reason; }
    throwIfAborted() { if (this.#aborted) throw this.#reason; }
    get onabort() { return attribute(this, "abort"); }
    set onabort(value) { attribute(this, "abort", value ?? null); }
    get [Symbol.toStringTag]() { return "AbortSignal"; }
}

class AbortController {
    #signal = new AbortSignal(MADE);
    get signal() { return this.#signal; }
    abort(reason = undefined) {
        abort(this.#signal, reason === undefined ? new DOMException("This operation was aborted", "AbortError") : reason);
    }
    get [Symbol.toStringTag]() { return "AbortController"; }
}

// What a fetch needs of signals, for the fetch module, which links this
// one only in a program that names a signal. It follows a signal by the
// signal's own steps, which run before the abort event is dispatched: a
// listener that stops the event does not stop a fetch being cancelled.
const aborted = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "aborted").get;
const reason = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "reason").get;
Object.defineProperty(globalThis, Symbol.for("exact:abort"), {
    value: Object.freeze({
        DOMException,
        isSignal,
        aborted: signal => apply(aborted, signal, []),
        reason: signal => apply(reason, signal, []),
        listen: follow,
        // A signal of its own that fires when `source` does, after the
        // source's own listeners have heard.
        following: source => source === null ? new AbortSignal(MADE) : AbortSignal.any([source]),
    }),
});

signals.isSignal = isSignal;
signals.follow = follow;

globalThis.AbortSignal = AbortSignal;
globalThis.AbortController = AbortController;
