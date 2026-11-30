//! The describer the `structuredClone` checks render values with, and the
//! generated family of clone programs the determinism checks run.

/// `describe(value)` renders a graph with what a clone must keep: each
/// object's kind, prototype, own keys and attributes, holes, identity among
/// the objects of the graph, and the bytes and bounds of buffers.
pub const DESCRIBE: &str = r#"
function describe(root) {
    const ids = new Map();
    const errors = [Error, EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError, AggregateError];
    const views = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array, DataView];
    const tag = (v) => Object.prototype.toString.call(v).slice(8, -1);
    const props = (v, skip) => Reflect.ownKeys(v).filter((k) => !skip(k)).map((k) => {
        const d = Object.getOwnPropertyDescriptor(v, k);
        const flags = (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-') + ('value' in d ? (d.writable ? 'w' : '-') : 'A');
        return String(k) + '<' + flags + '>=' + ('value' in d ? go(d.value) : 'accessor');
    }).join(',');
    function go(v) {
        if (v === null) return 'null';
        if (typeof v === 'number') return Object.is(v, -0) ? 'n:-0' : 'n:' + v;
        if (typeof v === 'bigint') return 'i:' + v;
        if (typeof v === 'string') return 's:' + JSON.stringify(v);
        if (typeof v !== 'object') return typeof v + ':' + String(v);
        if (ids.has(v)) return '@' + ids.get(v);
        const id = ids.size; ids.set(v, id);
        const proto = Object.getPrototypeOf(v);
        const kind = tag(v);
        let body;
        if (Array.isArray(v)) {
            const parts = [];
            for (let i = 0; i < Math.min(v.length, 64); i++) parts.push(i in v ? '' : '_');
            body = 'len=' + v.length + ' holes=' + parts.join('') + ' ' + props(v, (k) => k === 'length') + (proto === Array.prototype ? '' : ' !proto');
        } else if (kind === 'Date') {
            body = v.getTime() + ' ' + props(v, () => false) + (proto === Date.prototype ? '' : ' !proto');
        } else if (kind === 'RegExp') {
            body = v.source + '/' + v.flags + ' last=' + v.lastIndex + ' test=' + new RegExp(v).test('xabb') + ' ' + props(v, (k) => k === 'lastIndex');
        } else if (kind === 'Map') {
            body = [...v].map(([k, x]) => go(k) + '=>' + go(x)).join(',') + ' ' + props(v, () => false);
        } else if (kind === 'Set') {
            body = [...v].map(go).join(',') + ' ' + props(v, () => false);
        } else if (kind === 'ArrayBuffer') {
            body = v.byteLength + ' max=' + (v.resizable ? v.maxByteLength : 'fixed') + ' detached=' + v.detached + ' bytes=' + (v.detached ? '' : [...new Uint8Array(v)].join('.'));
        } else if (ArrayBuffer.isView(v)) {
            const ctor = views.find((c) => proto === c.prototype);
            body = v.buffer.detached ? (ctor ? ctor.name : '!proto') + ' detached buffer=' + go(v.buffer) : (ctor ? ctor.name : '!proto') + ' buffer=' + go(v.buffer) + ' offset=' + v.byteOffset + ' bytes=' + v.byteLength + (kind === 'DataView' ? '' : ' length=' + v.length + ' values=' + [...v].join('.'));
        } else if (kind === 'Error') {
            const ctor = errors.find((c) => proto === c.prototype);
            body = (ctor ? ctor.name : '!proto') + ' name=' + v.name + ' message=' + go(v.message) + ' stack=' + go(v.stack) + ' ' + props(v, (k) => k === 'stack');
        } else if (kind === 'Number' || kind === 'String' || kind === 'Boolean' || kind === 'BigInt') {
            body = go(v.valueOf()) + ' ' + props(v, (k) => kind === 'String' && (k === 'length' || String(k >>> 0) === k));
        } else {
            body = props(v, () => false) + (proto === Object.prototype ? '' : ' !proto');
        }
        return '#' + id + kind + '(' + body + ')';
    }
    return go(root);
}
"#;

/// A deterministic stream for the generated family.
pub struct Stream(u64);

impl Stream {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % bound
    }
}

/// An expression for a source value. `shared` names values declared before
/// it, which an expression may reach again; a getter's body builds its value
/// when it is read. At most one value in a program is one serialization
/// refuses.
fn value(stream: &mut Stream, depth: u32, refusal: &mut bool, shared: usize) -> String {
    let leaf = depth == 0;
    match stream.below(if leaf { 12 } else { 24 }) {
        0 => stream.below(1000).to_string(),
        1 => format!("'s{}'", stream.below(50)),
        2 => ["true", "null", "undefined", "-0", "NaN"][stream.below(5) as usize].into(),
        3 => format!("{}n", stream.below(1 << 40)),
        4 => format!("new Date({})", stream.below(1 << 40)),
        5 => format!(
            "/a{}+/{}",
            stream.below(9),
            ["", "g", "iu"][stream.below(3) as usize]
        ),
        6 => format!("new Uint8Array([{}, 2, 3]).subarray(1)", stream.below(200)),
        7 => format!("new ArrayBuffer({})", stream.below(40)),
        8 => format!("new RangeError('m{}')", stream.below(9)),
        9 => format!("shared[{}]", stream.below(shared as u64)),
        10 => ["new Number(4)", "new String('boxed')", "new Boolean(true)"]
            [stream.below(3) as usize]
            .into(),
        11 if !*refusal && stream.below(2) == 0 => {
            *refusal = true;
            ["() => 1", "Symbol('s')", "new WeakMap()"][stream.below(3) as usize].into()
        }
        11 => format!("new Float64Array({})", stream.below(5)),
        12..=15 => {
            let mut fields = Vec::new();
            for i in 0..stream.below(5) {
                let inner = value(stream, depth - 1, refusal, shared);
                fields.push(if stream.below(4) == 0 {
                    format!("get g{i}() {{ reads++; return {inner}; }}")
                } else {
                    format!("k{i}: {inner}")
                });
            }
            format!("{{ {} }}", fields.join(", "))
        }
        16..=18 => {
            let mut items = Vec::new();
            for _ in 0..stream.below(6) {
                items.push(if stream.below(5) == 0 {
                    String::new()
                } else {
                    value(stream, depth - 1, refusal, shared)
                });
            }
            format!("[{}]", items.join(", "))
        }
        19 | 20 => {
            let mut entries = Vec::new();
            for _ in 0..stream.below(4) {
                let key = value(stream, depth - 1, refusal, shared);
                let item = value(stream, depth - 1, refusal, shared);
                entries.push(format!("[{key}, {item}]"));
            }
            format!("new Map([{}])", entries.join(", "))
        }
        21 | 22 => {
            let mut items = Vec::new();
            for _ in 0..stream.below(4) {
                items.push(value(stream, depth - 1, refusal, shared));
            }
            format!("new Set([{}])", items.join(", "))
        }
        _ => format!("new DataView(shared[2], {}, 2)", stream.below(4)),
    }
}

/// A module that builds a source in `setup`, clones it in `main` and
/// describes the clone and the source in `check`. Programs differ in what
/// they hold, whether the source reaches itself, whether a buffer is
/// transferred and whether serialization refuses a value.
pub fn program(seed: u64) -> String {
    let mut stream = Stream::new(seed);
    let mut refusal = false;
    let shared = 4;
    let mut body = value(&mut stream, 3, &mut refusal, shared);
    if seed % 6 == 5 && !refusal {
        body = format!("[{body}, {{ deep: [new Set([() => 1])] }}]");
    }
    let cycle = stream.below(3) == 0;
    let transfer = stream.below(3) == 0;
    format!(
        "{DESCRIBE}
let source, kept, options, reads = 0;
export function setup() {{
    const shared = [{{ tag: 0 }}, [1, , 'two'], new ArrayBuffer(8), new Uint16Array(3)];
    new Uint8Array(shared[2]).set([1, 2, 3, 4, 5, 6, 7, 8]);
    source = {{ body: {body}, shared }};
    {}
    options = {};
}}
export function main() {{
    try {{ kept = structuredClone(source, options); return 'cloned'; }}
    catch (e) {{ kept = undefined; return 'threw ' + e.name; }}
}}
export function check() {{ return reads + ' ' + describe(kept) + ' | ' + describe(source); }}
export function build() {{ setup(); return 'built'; }}
export function both() {{ setup(); return main(); }}",
        if cycle { "source.self = source;" } else { "" },
        if transfer {
            "{ transfer: [shared[2]] }"
        } else {
            "undefined"
        },
    )
}
