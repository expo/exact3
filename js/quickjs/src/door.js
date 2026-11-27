// The installer and its dispatch function stay in native handles. The module
// receives only the posted-call function and the selected realm globals.
((post, inputsText, random) => {
    "use strict";
    const parse = JSON.parse;
    const stringify = JSON.stringify;
    const inputs = parse(inputsText);
    const pending = new Map();
    const buffers = new Map();
    const apply = Reflect.apply;
    const has = Function.prototype.call.bind(Map.prototype.has);
    const get = Function.prototype.call.bind(Map.prototype.get);
    const put = Function.prototype.call.bind(Map.prototype.set);
    const remove = Function.prototype.call.bind(Map.prototype.delete);
    const then = Function.prototype.call.bind(Promise.prototype.then);
    const resolved = Promise.resolve.bind(Promise);
    const PromiseClass = Promise;
    const append = Function.prototype.call.bind(Array.prototype.push);
    let answers = [];
    let nextBuffer = 0;

    const disabled = function () { throw new EvalError("source compilation is disabled"); };
    for (const ctor of [Function, (async () => {}).constructor,
                        (function* () {}).constructor, (async function* () {}).constructor]) {
        Object.defineProperty(ctor.prototype, "constructor", {value: disabled});
    }
    globalThis.Function = globalThis.eval = disabled;
    globalThis.queueMicrotask = fn => { then(resolved(), fn); };
    Math.random = random;
    const NativeDate = Date;
    Date.now = () => inputs.clock;
    globalThis.Date = new Proxy(NativeDate, {
        apply: () => new NativeDate(inputs.clock).toString(),
        construct: (ctor, args, target) =>
            Reflect.construct(ctor, args.length ? args : [inputs.clock], target)
    });
    globalThis.hostCall = (op, ...args) => {
        if (!Number.isInteger(op) || op < 0 || op > 0xffffffff)
            throw new TypeError("expected an unsigned operation number");
        const values = args.map(v => {
            if (v === undefined) return [];
            if (v === null || typeof v === "boolean" || typeof v === "string" || Number.isFinite(v))
                return [v];
            throw new TypeError("post primitives or a declared JSON string");
        });
        return new PromiseClass((ok, err) => {
            const id = post(op, stringify(values));
            put(pending, id, [ok, err]);
        });
    };

    function answer(id, value) {
        try {
            const text = stringify(value === undefined ? null : value, (_, v) => {
                if (v === undefined || typeof v === "function" || typeof v === "symbol" ||
                    (typeof v === "number" && !Number.isFinite(v)))
                    throw new TypeError("answer is outside its declared JSON shape");
                return v;
            });
            append(answers, [id, true, text]);
        } catch (err) {
            append(answers, [id, false, String(err)]);
        }
    }
    return (exports, wire) => {
        const [cmd, id, arg, extra] = parse(wire);
        switch (cmd) {
            case "start": {
                const fn = exports[arg];
                if (typeof fn !== "function") return "Export";
                const result = apply(fn, undefined, extra);
                if (result instanceof PromiseClass)
                    then(result, v => answer(id, v), e => append(answers, [id, false, String(e)]));
                else answer(id, result);
                return "";
            }
            case "deliver": {
                if (!has(pending, id)) return "StaleCompletion";
                const [ok, err] = get(pending, id);
                const value = extra === "buffer" ? get(buffers, arg) :
                    extra === "bytes" ? new Uint8Array(arg).buffer : arg;
                if (extra === "buffer" && value === undefined) return "Buffer";
                remove(pending, id);
                if (extra === "error") err(value);
                else ok(extra === "undefined" ? undefined : value);
                return "";
            }
            case "answers": {
                const wire = stringify(answers);
                answers = [];
                return wire;
            }
            case "buffer": {
                const handle = nextBuffer;
                if (handle > 0xffffffff) throw new RangeError("buffer handles exhausted");
                put(buffers, handle, new Uint8Array(arg).buffer);
                nextBuffer++;
                return String(handle);
            }
            case "detach": {
                if (!has(buffers, id)) return "Buffer";
                get(buffers, id).transfer(0);
                remove(buffers, id);
                return "";
            }
            default: throw new Error("unknown door operation");
        }
    };
})
