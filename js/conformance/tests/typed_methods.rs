use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape, Value};

#[test]
fn seeded_typed_methods_preserve_bigint_elements_and_the_receiver() {
    let source = r#"
        export function check(signed) {
            const C = signed ? BigInt64Array : BigUint64Array;
            const a = new C([10n, 2n, 6n, 8n]);
            Object.defineProperty(a, 'length', {get() { throw Error('own length'); }});
            const checks = [];
            checks.push(a.at(-2) === 6n && a.at(-9) === undefined);
            checks.push(a.includes(6n) && !a.includes(6));
            checks.push(a.indexOf(8n, -2) === 3 && a.lastIndexOf(10n, -3) === 0);
            const context = {};
            const args = [];
            a.forEach(function (v, i, t) { args.push(this === context && typeof v === 'bigint' && t === a && i === args.length); }, context);
            checks.push(args.length === 4 && args.every(Boolean));
            checks.push(a.every(v => v > 0n) && a.some(v => v === 8n));
            checks.push(a.find(v => v < 7n) === 2n && a.findIndex(v => v === 6n) === 2);
            checks.push(a.findLast(v => v < 7n) === 6n && a.findLastIndex(v => v < 7n) === 2);
            checks.push(a.reduce((result, v) => result + v, 0n) === 26n);
            checks.push(a.reduceRight((result, v) => result * 10n + v, 0n) === 8630n);
            const mapped = a.map(v => v + 1n);
            const filtered = a.filter(v => v < 7n);
            checks.push(mapped instanceof C && mapped.join('-') === '11-3-7-9');
            checks.push(filtered instanceof C && filtered.join() === '2,6');
            checks.push(a.toReversed().join() === '8,6,2,10');
            checks.push(a.toSorted().join() === '2,6,8,10');
            checks.push(a.with(-1, 3n).join() === '10,2,6,3');
            checks.push(a.copyWithin(0, 1, -1) === a && a.join() === '2,6,6,8');
            checks.push(a.reverse() === a && a.join() === '8,6,6,2');
            checks.push(a.sort((v, w) => Number(v - w)) === a && a.join() === '2,6,6,8');
            return checks.every(Boolean);
        }
    "#;
    let mut realm = load(source);
    for signed in [true, false] {
        assert_eq!(
            realm.start_call(
                "check",
                &[Value::Bool(signed)],
                &[Shape::Bool],
                &Shape::Bool,
                &mut LocalHost
            ),
            CallOutcome::Settled(Ok(Value::Bool(true))),
            "signed = {signed}"
        );
    }
}

fn load(source: &str) -> Realm {
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let mut realm = Realm::with_builtins(Limits::default(), Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts)
        .with_regexp(&exact_js_regexp::RegExp);
    realm.load(code).unwrap();
    realm
}

#[test]
fn seeded_typed_array_static_methods_follow_the_iterator_and_reread_the_target() {
    let source = r#"
        export function check(size, seed) {
            const base = Object.getPrototypeOf(Uint8Array);
            const species = Object.getOwnPropertyDescriptor(base, Symbol.species).get;
            const name = Object.getOwnPropertyDescriptor(base.prototype, Symbol.toStringTag).get;
            const target = new Int16Array(size);
            let next = 0, maps = 0, constructed = 0;
            const input = {
                [Symbol.iterator]() { return this; },
                next() { next++; return {done: next > size, value: next}; }
            };
            function make(n) {
                constructed++;
                if (next !== size + 1 || maps !== 0 || n !== size) throw Error('order');
                return target;
            }
            const check = Uint8Array.from.call(make, input, function (x, i) {
                if (x !== i + 1 || this !== target) throw Error('mapper');
                if (i === 1 && !seed) target.buffer.transfer();
                maps++;
                return x * 2;
            }, target);
            const a = Float16Array.of(1.5, 3.5);
            const b = BigInt64Array.of(4n, 8n);
            return check === target && target.length === 0 && next === size + 1 && maps === size &&
                constructed === 1 && a[1] === 3.5 && b[1] === 8n &&
                Uint8Array[Symbol.species] === Uint8Array && species.call(null) === null &&
                name.call(target) === 'Int16Array' && name.call({}) === undefined &&
                new DataView(new ArrayBuffer(0))[Symbol.toStringTag] === 'DataView';
        }
    "#;
    let mut realm = load(source);
    for size in [8., 64.] {
        for seed in [false, true] {
            let before = realm.fuel_spent();
            let time = std::time::Instant::now();
            assert_eq!(
                realm.start_call(
                    "check",
                    &[Value::Number(size), Value::Bool(seed)],
                    &[Shape::Number, Shape::Bool],
                    &Shape::Bool,
                    &mut LocalHost
                ),
                CallOutcome::Settled(Ok(Value::Bool(!seed)))
            );
            println!(
                "typed elements {size}, seed {seed}: {} fuel in {:?}",
                realm.fuel_spent() - before,
                time.elapsed()
            );
        }
    }
}

#[test]
fn seeded_is_view_checks_the_internal_view_instead_of_prototype_or_backing() {
    let source = r#"
        export function check(seed) {
            const buffer = new ArrayBuffer(16, {maxByteLength: 32});
            const numeric = new Float64Array(buffer, 0, 1);
            const integer = new BigUint64Array(buffer);
            const data = new DataView(buffer);
            const disguised = seed ? numeric : Object.create(Float64Array.prototype);
            const proxy = new Proxy(numeric, {});
            if (ArrayBuffer.isView(disguised) || ArrayBuffer.isView(proxy) ||
                ArrayBuffer.isView(buffer) || ArrayBuffer.isView()) return false;
            buffer.resize(0);
            if (!ArrayBuffer.isView(numeric) || !ArrayBuffer.isView(integer)) return false;
            buffer.transfer();
            return ArrayBuffer.isView(data) && ArrayBuffer.isView(numeric);
        }
    "#;
    let mut realm = load(source);
    for seed in [false, true] {
        assert_eq!(
            realm.start_call(
                "check",
                &[Value::Bool(seed)],
                &[Shape::Bool],
                &Shape::Bool,
                &mut LocalHost,
            ),
            CallOutcome::Settled(Ok(Value::Bool(!seed)))
        );
    }
}

#[test]
fn seeded_resizing_retains_view_extent_and_zeroes_discarded_bytes() {
    let source = r#"
        export function check() {
            const buffer = new ArrayBuffer(8, {maxByteLength: 24});
            const fixed = new Uint8Array(buffer, 2, 5);
            const tracking = new Uint8Array(buffer, 2);
            const view = new DataView(buffer, 2);
            const integers = new BigInt64Array(buffer);
            if (integers[0] !== 0n) return false;
            fixed[0] = 17; fixed[4] = 28;
            const alias = tracking.subarray(2);
            buffer.resize(4);
            if (fixed.length !== 0 || fixed.byteOffset !== 0 || fixed[0] !== undefined) return false;
            if (tracking.length !== 2 || tracking[0] !== 17 || view.byteLength !== 2 || integers.length !== 0) return false;
            if (alias.length !== 0 || buffer.maxByteLength !== 24 || !buffer.resizable) return false;
            buffer.resize(16);
            if (tracking.length !== 14 || alias.length !== 12 || integers.length !== 2) return false;
            if (fixed.length !== 5 || fixed[4] !== 0 || fixed[0] !== 17) return false;
            let refused = false;
            try { buffer.resize(25); } catch (e) { refused = e instanceof RangeError; }
            const copy = buffer.transferToFixedLength();
            return refused && buffer.detached && fixed.length === 0 && copy.byteLength === 16 && !copy.resizable;
        }
    "#;
    let mut realm = load(source);
    assert_eq!(
        realm.start_call("check", &[], &[], &Shape::Bool, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
}

#[test]
fn seeded_growable_buffer_restores_fixed_and_tracking_views() {
    let source = r#"
        const buffer = new SharedArrayBuffer(4, {maxByteLength: 20});
        const fixed = new Uint8Array(buffer, 0, 4);
        const tracking = new Uint8Array(buffer);
        export function prime() { fixed[1] = 7; return tracking.length; }
        export function grow() {
            let refused = false;
            try { buffer.grow(3); } catch (e) { refused = e instanceof RangeError; }
            if (tracking.length !== 4 || fixed[1] !== 7) return false;
            buffer.grow(9);
            return refused && buffer.growable && buffer.maxByteLength === 20 &&
                buffer.byteLength === 9 && tracking.length === 9 && fixed.length === 4 &&
                tracking[1] === 7 && tracking[8] === 0;
        }
        export function read() { return tracking.length; }
    "#;
    let mut live = load(source);
    let check = |realm: &mut Realm, export, shape| {
        realm.start_call(export, &[], &[], shape, &mut LocalHost)
    };
    assert_eq!(
        check(&mut live, "prime", &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(4.)))
    );
    let snapshot = live.snapshot().unwrap();
    let image = Realm::encode_snapshot(&snapshot);
    assert_eq!(&image.bytes[4..8], &17u32.to_le_bytes());
    let mut decoded = live
        .restore_in_session(&image, Limits::default(), None)
        .unwrap();
    let mut fork = Realm::fork(&snapshot).unwrap();
    for realm in [&mut decoded, &mut fork] {
        assert_eq!(
            check(realm, "grow", &Shape::Bool),
            CallOutcome::Settled(Ok(Value::Bool(true)))
        );
    }
    assert_eq!(
        check(&mut live, "read", &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(4.)))
    );
    assert_eq!(
        check(&mut live, "grow", &Shape::Bool),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
}

/// Each check names its finding; the export answers the names that failed.
fn failing_checks(source: &str) -> String {
    let mut realm = load(source);
    match realm.start_call("check", &[], &[], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        other => format!("{other:?}"),
    }
}

#[test]
fn seeded_view_methods_follow_their_clauses_after_script_changes_the_buffer() {
    let source = r#"
        export function check() {
            const failed = [];
            const expect = (name, f) => { try { if (!f()) failed.push(name) } catch (e) { failed.push(name + ' threw ' + e.name) } };
            for (const [C, v] of [[Uint8Array, (n) => n], [BigInt64Array, (n) => BigInt(n)]]) {
                const tag = C.name + ' ';
                // §23.2.3.6: a shrink that leaves the source and target in bounds copies them.
                expect(tag + 'copyWithin after a shrink', () => {
                    const w = C.BYTES_PER_ELEMENT;
                    const b = new ArrayBuffer(8 * w, {maxByteLength: 16 * w});
                    const t = new C(b);
                    for (let i = 0; i < 8; i++) t[i] = v(i + 1);
                    t.copyWithin(0, {valueOf() { b.resize(6 * w); return 4 }}, 6);
                    return t.length === 6 && t.join() === '5,6,3,4,5,6';
                });
                // A zero count returns before the witness.
                expect(tag + 'copyWithin of nothing after detachment', () => {
                    const b = new ArrayBuffer(8 * C.BYTES_PER_ELEMENT);
                    const t = new C(b);
                    return t.copyWithin(0, {valueOf() { b.transfer(); return 0 }}, 0) === t;
                });
                // §23.2.3.26.2: each element is read, converted and stored in turn.
                expect(tag + 'set interleaves reads and stores', () => {
                    const t = new C(2);
                    let seen;
                    t.set({length: 2, 0: v(7), get 1() { seen = t[0]; return v(8) }});
                    return seen === v(7) && t[1] === v(8);
                });
                expect(tag + 'set keeps the stores before a throwing read', () => {
                    const t = new C(2);
                    try { t.set({length: 2, 0: v(7), get 1() { throw 0 }}) } catch (e) {}
                    return t[0] === v(7);
                });
                // §23.2.3.36: the replacement converts before the index is checked.
                expect(tag + 'with converts its value first', () => {
                    const t = new C(2);
                    let converted = false;
                    try { t.with(9, {valueOf() { converted = true; return v(1) }}) } catch (e) { return converted && e instanceof RangeError }
                    return false;
                });
                expect(tag + 'with checks the index against the current view', () => {
                    const w = C.BYTES_PER_ELEMENT;
                    const b = new ArrayBuffer(4 * w, {maxByteLength: 8 * w});
                    const t = new C(b);
                    try { t.with(3, {valueOf() { b.resize(2 * w); return v(9) }}) } catch (e) { return e instanceof RangeError }
                    return false;
                });
                // §23.2.3.27 and §23.2.3.31: species construction.
                expect(tag + 'slice constructs through the species', () => {
                    const t = new C([v(1), v(2), v(3), v(4)]);
                    let calls = 0;
                    t.constructor = {[Symbol.species]: function (n) { calls++; return new C(n) }};
                    const s = t.slice(1);
                    return calls === 1 && s.join() === '2,3,4';
                });
                expect(tag + 'subarray constructs through the species', () => {
                    const t = new C([v(1), v(2), v(3), v(4)]);
                    let args;
                    t.constructor = {[Symbol.species]: function (...a) { args = a; return new C(...a) }};
                    const s = t.subarray(1, 3);
                    return args.length === 3 && args[0] === t.buffer && args[1] === C.BYTES_PER_ELEMENT &&
                        args[2] === 2 && s.join() === '2,3';
                });
                expect(tag + 'slice sizes its copy by the source after the species ran', () => {
                    const w = C.BYTES_PER_ELEMENT;
                    const b = new ArrayBuffer(4 * w, {maxByteLength: 8 * w});
                    const t = new C(b);
                    for (let i = 0; i < 4; i++) t[i] = v(i + 1);
                    t.constructor = {[Symbol.species]: function (n) { b.resize(2 * w); return new C(n) }};
                    const s = t.slice(0);
                    return s.length === 4 && s.join() === (C === Uint8Array ? '1,2,0,0' : '1,2,0,0');
                });
            }
            return failed.join('; ');
        }
    "#;
    assert_eq!(failing_checks(source), "");
}

#[test]
fn seeded_an_array_like_length_converts_by_to_length() {
    let source = r#"
        export function check() {
            const failed = [];
            for (const C of [Uint8Array, BigInt64Array]) {
                let refused = false;
                try { new C({length: Symbol('1')}) } catch (e) { refused = e instanceof TypeError }
                if (!refused) failed.push(C.name + ' symbol length');
                let reads = 0;
                const t = new C({get length() { reads++; return {valueOf() { return 2 }} }, 0: C === Uint8Array ? 1 : 1n, 1: C === Uint8Array ? 2 : 2n});
                if (t.length !== 2 || reads !== 1) failed.push(C.name + ' length read ' + reads + ' times');
            }
            return failed.join('; ');
        }
    "#;
    assert_eq!(failing_checks(source), "");
}
