// Events and their targets are ordinary realm objects: nothing here
// reaches the host.
// apply(f, receiver, list) as Reflect.apply, bound before application code runs.
const apply = Function.prototype.call.bind(Function.prototype.apply);
// What exact:abort adds when a program links it: how to tell a signal, and
// how to follow one. Without it nothing is a signal.
const signals = { isSignal: () => false, follow: null };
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

let attribute;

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
            if (!signals.isSignal(signal)) throw new TypeError("addEventListener: signal is not an AbortSignal");
            if (signal.aborted) return;
        }
        const key = String(type);
        const listeners = this.#listeners ??= new Map();
        let list = listeners.get(key);
        if (list === undefined) listeners.set(key, list = []);
        for (const entry of list) if (entry.callback === callback && entry.capture === capture) return;
        const entry = { callback, capture, once, removed: false };
        list.push(entry);
        if (signal !== undefined) signals.follow(signal, () => this.#remove(key, entry));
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

// What a socket needs of events, for the socket module, which links this
// one only in a program that names an event, a target or a listener.
const run = EventTarget.prototype.dispatchEvent;
Object.defineProperty(globalThis, Symbol.for("exact:events"), {
    value: Object.freeze({
        DOMException,
        Event,
        EventTarget,
        // An event of the type, its fields read-only, to a target's listeners.
        dispatch: (target, type, fields) => {
            const event = new Event(type);
            for (const name in fields) Object.defineProperty(event, name, { value: fields[name], enumerable: true });
            apply(run, target, [event]);
        },
        // The handler attributes of a class of targets, one a type.
        handlers: (prototype, types) => {
            for (const type of types) {
                Object.defineProperty(prototype, "on" + type, {
                    get() { return attribute(this, type); },
                    set(value) { attribute(this, type, value ?? null); },
                    enumerable: true,
                    configurable: true,
                });
            }
        },
    }),
});

globalThis.DOMException = DOMException;
globalThis.Event = Event;
globalThis.EventTarget = EventTarget;

export { DOMException, Event, EventTarget, attribute, signals };
