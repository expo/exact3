import "exact:timers";

// Events, their targets and abort signals are ordinary realm objects; only
// AbortSignal.timeout reaches the host, through the session's timers.
// apply(f, receiver, list) as Reflect.apply, bound before application code runs.
const apply = Function.prototype.call.bind(Function.prototype.apply);
const arm = globalThis.setTimeout;
const CODES = {
    IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4, InvalidCharacterError: 5,
    NoModificationAllowedError: 7, NotFoundError: 8, NotSupportedError: 9, InUseAttributeError: 10,
    InvalidStateError: 11, SyntaxError: 12, InvalidModificationError: 13, NamespaceError: 14,
    InvalidAccessError: 15, TypeMismatchError: 17, SecurityError: 18, NetworkError: 19, AbortError: 20,
    URLMismatchError: 21, QuotaExceededError: 22, TimeoutError: 23, InvalidNodeTypeError: 24, DataCloneError: 25,
};

class DOMException extends Error {
    #name;
    constructor(message = "", name = "Error") {
        super(String(message));
        this.#name = String(name);
    }
    get name() { return this.#name; }
    get code() { return CODES[this.#name] ?? 0; }
}

let begin, finish, stopped, isEvent;

class Event {
    static NONE = 0;
    static CAPTURING_PHASE = 1;
    static AT_TARGET = 2;
    static BUBBLING_PHASE = 3;
    #type;
    #bubbles;
    #cancelable;
    #composed;
    #canceled = false;
    #stop = false;
    #target = null;
    #current = null;
    #dispatching = false;
    static {
        begin = (event, target) => {
            if (event.#dispatching) throw new DOMException("The event is already being dispatched", "InvalidStateError");
            event.#dispatching = true;
            event.#target = target;
            event.#current = target;
            event.#stop = false;
        };
        finish = event => {
            event.#dispatching = false;
            event.#current = null;
        };
        stopped = event => event.#stop;
        isEvent = value => typeof value === "object" && value !== null && #type in value;
    }
    constructor(type, init = undefined) {
        if (arguments.length === 0) throw new TypeError("An event needs a type");
        this.#type = String(type);
        this.#bubbles = Boolean(init?.bubbles);
        this.#cancelable = Boolean(init?.cancelable);
        this.#composed = Boolean(init?.composed);
    }
    get type() { return this.#type; }
    get target() { return this.#target; }
    get srcElement() { return this.#target; }
    get currentTarget() { return this.#current; }
    get eventPhase() { return this.#dispatching ? 2 : 0; }
    get bubbles() { return this.#bubbles; }
    get cancelable() { return this.#cancelable; }
    get composed() { return this.#composed; }
    get defaultPrevented() { return this.#canceled; }
    get returnValue() { return !this.#canceled; }
    get isTrusted() { return false; }
    get timeStamp() { return 0; }
    composedPath() { return this.#current === null ? [] : [this.#current]; }
    preventDefault() { if (this.#cancelable) this.#canceled = true; }
    stopPropagation() {}
    stopImmediatePropagation() { this.#stop = true; }
}

// A listener's exception does not stop the dispatch: it surfaces from a
// later job of the same turn, as the turn's own failure.
function report(error) {
    queueMicrotask(() => { throw error; });
}

let follow, attribute;

class EventTarget {
    // Made when the first listener is added: most targets have none.
    #listeners = null;
    #handlers = null;
    static {
        // An event handler attribute: one listener in the list, at the place
        // of the first assignment, that calls whatever is assigned now.
        attribute = (target, type, value) => {
            const handlers = target.#handlers ??= new Map();
            if (value === undefined) return handlers.get(type)?.value ?? null;
            const callable = typeof value === "function" || (typeof value === "object" && value !== null);
            let slot = handlers.get(type);
            if (slot === undefined) {
                if (!callable) return;
                slot = { value: null };
                handlers.set(type, slot);
                target.addEventListener(type, event => {
                    if (typeof slot.value === "function") return apply(slot.value, target, [event]);
                });
            }
            slot.value = callable ? value : null;
        };
    }
    addEventListener(type, callback, options = undefined) {
        if (callback === null || callback === undefined) return;
        const capture = typeof options === "boolean" ? options : Boolean(options?.capture);
        const once = typeof options === "object" && options !== null && Boolean(options.once);
        const signal = typeof options === "object" && options !== null ? options.signal : undefined;
        if (signal !== undefined) {
            if (!isSignal(signal)) throw new TypeError("addEventListener: signal is not an AbortSignal");
            if (signal.aborted) return;
        }
        const key = String(type);
        const listeners = this.#listeners ??= new Map();
        let list = listeners.get(key);
        if (list === undefined) listeners.set(key, list = []);
        for (const entry of list) if (entry.callback === callback && entry.capture === capture) return;
        const entry = { callback, capture, once, removed: false };
        list.push(entry);
        if (signal !== undefined) follow(signal, () => this.#remove(key, entry));
    }
    removeEventListener(type, callback, options = undefined) {
        const capture = typeof options === "boolean" ? options : Boolean(options?.capture);
        const key = String(type);
        const list = this.#listeners?.get(key);
        if (list === undefined) return;
        for (const entry of list) {
            if (entry.callback === callback && entry.capture === capture) return this.#remove(key, entry);
        }
    }
    #remove(key, entry) {
        if (entry.removed) return;
        entry.removed = true;
        const list = this.#listeners.get(key);
        const at = list.indexOf(entry);
        if (at >= 0) list.splice(at, 1);
    }
    dispatchEvent(event) {
        if (!isEvent(event)) throw new TypeError("dispatchEvent takes an Event");
        begin(event, this);
        const key = event.type;
        const list = this.#listeners?.get(key);
        // The listeners there when the dispatch began, in the order added.
        for (const entry of list === undefined ? [] : [...list]) {
            if (entry.removed) continue;
            if (entry.once) this.#remove(key, entry);
            const callback = entry.callback;
            try {
                if (typeof callback === "function") apply(callback, this, [event]);
                else callback.handleEvent(event);
            } catch (error) {
                report(error);
            }
            if (stopped(event)) break;
        }
        finish(event);
        return !event.defaultPrevented;
    }
}

const MADE = {};
let abort, isSignal;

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

globalThis.DOMException = DOMException;
globalThis.Event = Event;
globalThis.EventTarget = EventTarget;
globalThis.AbortSignal = AbortSignal;
globalThis.AbortController = AbortController;

export { DOMException, Event, EventTarget, AbortSignal, AbortController, attribute };
