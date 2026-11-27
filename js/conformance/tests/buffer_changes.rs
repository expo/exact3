#![forbid(unsafe_code)]
//! A buffer that changes under a method. For every typed-array, `DataView` and
//! buffer member, and every point at which it can run script (an argument's
//! conversion, a callback, a callback result's conversion, a species
//! constructor, an array-like source's getters), a generated program whose
//! script at that point shrinks the buffer, grows it or detaches it, over
//! fixed and length-tracking views of numeric, 64-bit float and 64-bit integer
//! elements. The properties need no reference answer:
//! - nothing panics, and nothing reads or writes outside the current buffer
//!   (the development build checks every slice bound);
//! - the method returns or throws an error its clause names;
//! - where the clause revalidates the receiver after the point, an invalid
//!   receiver (detached, or a fixed view the shrink left out of bounds) throws;
//! - a method that throws has written nothing its clause's order would not
//!   already have written: the buffer equals its state just after the action.
use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{verify_with_units, Realm, TypedArrayMethod, TypedArrayProvider};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// What receives the call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Recv {
    /// A typed array over the buffer.
    Typed,
    /// A `DataView` over the buffer.
    Data,
    /// The resizable `ArrayBuffer` itself.
    Buffer,
    /// A growable `SharedArrayBuffer` itself.
    Shared,
    /// A constructor taking the buffer.
    Construct,
}

/// A point at which the method runs script.
#[derive(Clone, Copy, Debug)]
enum Point {
    /// Argument `i` is an object whose `valueOf` and `toString` act.
    Convert(usize),
    /// Argument `i` is a function that acts on its first call.
    Invoke(usize),
    /// Argument `i` is a function whose result's conversion acts.
    Outcome(usize),
    /// The receiver's `constructor[Symbol.species]` acts when constructed.
    Species,
    /// The receiver's `constructor` getter acts.
    SpeciesGet,
    /// Argument `i` is an array-like whose element 0 getter acts.
    ElementGet(usize),
    /// Argument `i` is an array-like whose `length` getter acts.
    LengthGet(usize),
    /// Argument `i` is an array whose element 0 converts with an action.
    ElementConvert(usize),
}

struct Row {
    member: Member,
    recv: Recv,
    /// The call over `x`, with `@0`, `@1`, `@2` for the arguments.
    call: &'static str,
    /// Each argument's plain value: `@v` is the element value, `@C` the constructor.
    args: &'static [&'static str],
    points: &'static [Point],
    /// The errors the clause can throw after the point.
    errors: &'static [&'static str],
    /// The error the clause throws when the receiver is invalid after the point.
    invalid: Option<&'static str>,
    /// The clause writes element by element after the point, so a throw may
    /// follow writes.
    prefix: bool,
    /// The clause whose order is checked.
    clause: &'static str,
}

/// Every member the providers install, and the indexed write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Member {
    Extended(TypedArrayMethod),
    TypedSlice,
    TypedSubarray,
    TypedFill,
    TypedSet,
    TypedSetTyped,
    TypedGetter(&'static str),
    IndexedSet,
    DataGet(&'static str),
    DataSet(&'static str),
    DataGetter(&'static str),
    BufferSlice,
    BufferResize,
    BufferTransfer,
    BufferTransferFixed,
    BufferGetter(&'static str),
    BufferIsView,
    SharedGrow,
    SharedGetter(&'static str),
    TypedConstructor,
    DataConstructor,
}

use Point::*;
const NONE: &[Point] = &[];
const ANY_OK: &[&str] = &[];

const fn plain(member: Member, recv: Recv, call: &'static str) -> Row {
    Row {
        member,
        recv,
        call,
        args: &[],
        points: NONE,
        errors: ANY_OK,
        invalid: None,
        prefix: false,
        clause: "no script runs",
    }
}

/// The row of an extended method; the match is exhaustive, so a method the VM
/// adds without a row does not compile.
fn extended(method: TypedArrayMethod) -> Row {
    use TypedArrayMethod as M;
    let callback = |call, arg, errors, clause| Row {
        member: Member::Extended(method),
        recv: Recv::Typed,
        call,
        args: arg,
        points: &[Invoke(0)],
        errors,
        invalid: None,
        prefix: false,
        clause,
    };
    match method {
        M::At => Row {
            member: Member::Extended(method),
            recv: Recv::Typed,
            call: "x.at(@0)",
            args: &["0"],
            points: &[Convert(0)],
            errors: ANY_OK,
            invalid: None,
            prefix: false,
            clause: "§23.2.3.1: Get after ToIntegerOrInfinity answers undefined out of bounds",
        },
        M::CopyWithin => Row {
            member: Member::Extended(method),
            recv: Recv::Typed,
            call: "x.copyWithin(@0, @1, @2)",
            args: &["0", "1", "2"],
            points: &[Convert(0), Convert(1), Convert(2)],
            errors: &["TypeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§23.2.3.6: after the three conversions, a nonzero count revalidates and clamps before copying",
        },
        M::Every => callback("x.every(@0)", &["() => true"], ANY_OK, "§23.2.3.7"),
        M::Some => callback("x.some(@0)", &["() => false"], ANY_OK, "§23.2.3.29"),
        M::Find => callback("x.find(@0)", &["() => false"], ANY_OK, "§23.2.3.11"),
        M::FindIndex => callback("x.findIndex(@0)", &["() => false"], ANY_OK, "§23.2.3.12"),
        M::FindLast => callback("x.findLast(@0)", &["() => false"], ANY_OK, "§23.2.3.13"),
        M::FindLastIndex => {
            callback("x.findLastIndex(@0)", &["() => false"], ANY_OK, "§23.2.3.14")
        }
        M::ForEach => callback("x.forEach(@0)", &["() => {}"], ANY_OK, "§23.2.3.15"),
        M::Reduce => callback("x.reduce(@0, 0)", &["(a) => a"], ANY_OK, "§23.2.3.23"),
        M::ReduceRight => callback("x.reduceRight(@0, 0)", &["(a) => a"], ANY_OK, "§23.2.3.24"),
        M::Filter => Row {
            points: &[Invoke(0), Species, SpeciesGet],
            ..callback(
                "x.filter(@0)",
                &["() => true"],
                &["TypeError"],
                "§23.2.3.10: the result is written after species creation; a BigInt hole converts with TypeError",
            )
        },
        M::Map => Row {
            points: &[Invoke(0), Species, SpeciesGet],
            ..callback(
                "x.map(@0)",
                &["(v) => v"],
                &["TypeError"],
                "§23.2.3.22: writes go to the species result; a BigInt hole converts with TypeError",
            )
        },
        M::Includes | M::IndexOf | M::LastIndexOf => Row {
            member: Member::Extended(method),
            recv: Recv::Typed,
            call: match method {
                M::Includes => "x.includes(@0, @1)",
                M::IndexOf => "x.indexOf(@0, @1)",
                _ => "x.lastIndexOf(@0, @1)",
            },
            args: &["@v", "1"],
            points: &[Convert(1)],
            errors: ANY_OK,
            invalid: None,
            prefix: false,
            clause: "§23.2.3.16, 17, 20: the search after fromIndex reads through Get or HasProperty",
        },
        M::Join => Row {
            member: Member::Extended(method),
            recv: Recv::Typed,
            call: "x.join(@0)",
            args: &["'-'"],
            points: &[Convert(0)],
            errors: ANY_OK,
            invalid: None,
            prefix: false,
            clause: "§23.2.3.18: elements past the current length join as empty",
        },
        M::Reverse => plain(Member::Extended(method), Recv::Typed, "x.reverse()"),
        M::ToReversed => plain(Member::Extended(method), Recv::Typed, "x.toReversed()"),
        M::ToString => plain(Member::Extended(method), Recv::Typed, "x.toString()"),
        M::Sort | M::ToSorted => Row {
            member: Member::Extended(method),
            recv: Recv::Typed,
            call: if method == M::Sort {
                "x.sort(@0)"
            } else {
                "x.toSorted(@0)"
            },
            args: &["(a, b) => (a < b ? -1 : a > b ? 1 : 0)"],
            points: &[Invoke(0), Outcome(0)],
            errors: ANY_OK,
            invalid: None,
            prefix: false,
            clause: "§23.2.3.30, 34: values are read first; writes past the current length are ignored",
        },
        M::With => Row {
            member: Member::Extended(method),
            recv: Recv::Typed,
            call: "x.with(@0, @1)",
            args: &["0", "@v"],
            points: &[Convert(0), Convert(1)],
            errors: &["RangeError", "TypeError"],
            invalid: Some("RangeError"),
            prefix: false,
            clause: "§23.2.3.36: the value converts before IsValidIntegerIndex, which throws RangeError",
        },
    }
}

fn rows() -> Vec<Row> {
    use Member::*;
    let methods = [
        TypedArrayMethod::At,
        TypedArrayMethod::CopyWithin,
        TypedArrayMethod::Every,
        TypedArrayMethod::Filter,
        TypedArrayMethod::Find,
        TypedArrayMethod::FindIndex,
        TypedArrayMethod::FindLast,
        TypedArrayMethod::FindLastIndex,
        TypedArrayMethod::ForEach,
        TypedArrayMethod::Includes,
        TypedArrayMethod::IndexOf,
        TypedArrayMethod::Join,
        TypedArrayMethod::LastIndexOf,
        TypedArrayMethod::Map,
        TypedArrayMethod::Reduce,
        TypedArrayMethod::ReduceRight,
        TypedArrayMethod::Reverse,
        TypedArrayMethod::Some,
        TypedArrayMethod::Sort,
        TypedArrayMethod::ToReversed,
        TypedArrayMethod::ToSorted,
        TypedArrayMethod::ToString,
        TypedArrayMethod::With,
    ];
    let mut rows: Vec<Row> = methods.into_iter().map(extended).collect();
    let data = |member, call, args, clause| Row {
        member,
        recv: Recv::Data,
        call,
        args,
        points: if matches!(member, DataSet(_)) {
            &[Convert(0), Convert(1)]
        } else {
            &[Convert(0)]
        },
        errors: &["TypeError", "RangeError"],
        invalid: Some("TypeError"),
        prefix: false,
        clause,
    };
    const GET: &str = "§25.3.1.5 GetViewValue: ToIndex, then the view witness: out of bounds is TypeError, past the view RangeError";
    const SET: &str =
        "§25.3.1.6 SetViewValue: ToIndex and the value's conversion, then the view witness";
    for (get, set, argument) in [
        ("getInt8", "setInt8", "7"),
        ("getUint8", "setUint8", "7"),
        ("getInt16", "setInt16", "7"),
        ("getUint16", "setUint16", "7"),
        ("getInt32", "setInt32", "7"),
        ("getUint32", "setUint32", "7"),
        ("getFloat16", "setFloat16", "7"),
        ("getFloat32", "setFloat32", "7"),
        ("getFloat64", "setFloat64", "7"),
        ("getBigInt64", "setBigInt64", "7n"),
        ("getBigUint64", "setBigUint64", "7n"),
    ] {
        let get_call: &'static str = Box::leak(format!("x.{get}(@0)").into_boxed_str());
        let set_call: &'static str = Box::leak(format!("x.{set}(@0, @1)").into_boxed_str());
        rows.push(data(DataGet(get), get_call, &["0"], GET));
        let args: &'static [&'static str] = Box::leak(vec!["0", argument].into_boxed_slice());
        rows.push(data(DataSet(set), set_call, args, SET));
    }
    rows.extend([
        Row {
            member: TypedSlice,
            recv: Recv::Typed,
            call: "x.slice(@0, @1)",
            args: &["0", "2"],
            points: &[Convert(0), Convert(1), Species, SpeciesGet],
            errors: &["TypeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§23.2.3.27: after species creation a nonzero count revalidates the source and clamps its end",
        },
        Row {
            member: TypedSubarray,
            recv: Recv::Typed,
            call: "x.subarray(@0, @1)",
            args: &["0", "2"],
            points: &[Convert(0), Convert(1), Species, SpeciesGet],
            errors: &["TypeError", "RangeError"],
            invalid: None,
            prefix: false,
            clause: "§23.2.3.31: the species constructor validates the buffer, offset and length",
        },
        Row {
            member: TypedFill,
            recv: Recv::Typed,
            call: "x.fill(@0, @1, @2)",
            args: &["@v", "0", "2"],
            points: &[Convert(0), Convert(1), Convert(2)],
            errors: &["TypeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§23.2.3.9: value, start and end convert, then the witness revalidates and clamps the end before any store",
        },
        Row {
            member: TypedSet,
            recv: Recv::Typed,
            call: "x.set(@0, @1)",
            args: &["[@v, @v]", "0"],
            points: &[Convert(1), LengthGet(0), ElementGet(0), ElementConvert(0)],
            errors: &["TypeError", "RangeError"],
            invalid: None,
            prefix: true,
            clause: "§23.2.3.26.2 SetTypedArrayFromArrayLike: the target witness after the offset, then get, convert and store per element",
        },
        Row {
            member: TypedSetTyped,
            recv: Recv::Typed,
            call: "x.set(@0, @1)",
            args: &["new @C(2)", "0"],
            points: &[Convert(1)],
            errors: &["TypeError", "RangeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§23.2.3.26.1 SetTypedArrayFromTypedArray: both witnesses after the offset",
        },
        Row {
            member: IndexedSet,
            recv: Recv::Typed,
            call: "(x[0] = @0)",
            args: &["@v"],
            points: &[Convert(0)],
            errors: ANY_OK,
            invalid: None,
            prefix: false,
            clause: "TypedArraySetElement (§10.4.5): convert, then store only at a valid index",
        },
        Row {
            member: BufferSlice,
            recv: Recv::Buffer,
            call: "x.slice(@0, @1)",
            args: &["0", "16"],
            points: &[Convert(0), Convert(1), Species, SpeciesGet],
            errors: &["TypeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§25.1.6.7: after the species result, a detached source throws and the copy clamps to the current length",
        },
        Row {
            member: BufferResize,
            recv: Recv::Buffer,
            call: "x.resize(@0)",
            args: &["24"],
            points: &[Convert(0)],
            errors: &["TypeError", "RangeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§25.1.6.6: ToIndex, then the detached check",
        },
        Row {
            member: BufferTransfer,
            recv: Recv::Buffer,
            call: "x.transfer(@0)",
            args: &["16"],
            points: &[Convert(0)],
            errors: &["TypeError", "RangeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§25.1.3.3 ArrayBufferCopyAndDetach: ToIndex, then the detached check",
        },
        Row {
            member: BufferTransferFixed,
            recv: Recv::Buffer,
            call: "x.transferToFixedLength(@0)",
            args: &["16"],
            points: &[Convert(0)],
            errors: &["TypeError", "RangeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§25.1.3.3 ArrayBufferCopyAndDetach: ToIndex, then the detached check",
        },
        Row {
            member: SharedGrow,
            recv: Recv::Shared,
            call: "x.grow(@0)",
            args: &["40"],
            points: &[Convert(0)],
            errors: &["RangeError"],
            invalid: None,
            prefix: false,
            clause: "§25.2.5.3: ToIndex, then a length below the current one throws RangeError",
        },
        Row {
            member: TypedConstructor,
            recv: Recv::Construct,
            call: "new @C(x, @0, @1)",
            args: &["0", "2"],
            points: &[Convert(0), Convert(1)],
            errors: &["TypeError", "RangeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§23.2.5.1.3 InitializeTypedArrayFromArrayBuffer: ToIndex twice, then the detached check and the current length",
        },
        Row {
            member: DataConstructor,
            recv: Recv::Construct,
            call: "new DataView(x, @0, @1)",
            args: &["0", "8"],
            points: &[Convert(0), Convert(1)],
            errors: &["TypeError", "RangeError"],
            invalid: Some("TypeError"),
            prefix: false,
            clause: "§25.3.2.1: ToIndex twice, then the detached check and the current length",
        },
        plain(BufferIsView, Recv::Buffer, "ArrayBuffer.isView(x)"),
    ]);
    for name in ["length", "byteLength", "byteOffset", "buffer"] {
        rows.push(plain(TypedGetter(name), Recv::Typed, ""));
    }
    for name in ["byteLength", "byteOffset", "buffer"] {
        rows.push(plain(DataGetter(name), Recv::Data, ""));
    }
    for name in ["byteLength", "maxByteLength", "resizable", "detached"] {
        rows.push(plain(BufferGetter(name), Recv::Buffer, ""));
    }
    for name in ["growable", "maxByteLength", "byteLength"] {
        rows.push(plain(SharedGetter(name), Recv::Shared, ""));
    }
    rows
}

impl Member {
    /// The installed name and the prototype that holds it.
    fn installed(self) -> Option<(&'static str, Recv)> {
        use Member::*;
        Some(match self {
            Extended(_) => return None,
            TypedSlice => ("slice", Recv::Typed),
            TypedSubarray => ("subarray", Recv::Typed),
            TypedFill => ("fill", Recv::Typed),
            TypedSet => ("set", Recv::Typed),
            TypedGetter(name) => (name, Recv::Typed),
            DataGet(name) | DataSet(name) | DataGetter(name) => (name, Recv::Data),
            BufferSlice => ("slice", Recv::Buffer),
            BufferResize => ("resize", Recv::Buffer),
            BufferTransfer => ("transfer", Recv::Buffer),
            BufferTransferFixed => ("transferToFixedLength", Recv::Buffer),
            BufferGetter(name) => (name, Recv::Buffer),
            BufferIsView => ("isView", Recv::Construct),
            SharedGrow => ("grow", Recv::Shared),
            SharedGetter(name) => (name, Recv::Shared),
            TypedSetTyped | IndexedSet | TypedConstructor | DataConstructor => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    /// To 12 bytes: a fixed 16-byte view goes out of bounds; a tracking view shortens.
    Shrink,
    /// To 4 bytes: shorter than one 64-bit element.
    Empty,
    Grow,
    Detach,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Fixed,
    Tracking,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Element {
    Uint8,
    Float64,
    BigInt64,
}

impl Element {
    fn constructor(self) -> &'static str {
        match self {
            Element::Uint8 => "Uint8Array",
            Element::Float64 => "Float64Array",
            Element::BigInt64 => "BigInt64Array",
        }
    }
    fn width(self) -> usize {
        match self {
            Element::Uint8 => 1,
            _ => 8,
        }
    }
    fn value(self) -> &'static str {
        if self == Element::BigInt64 {
            "7n"
        } else {
            "7"
        }
    }
}

struct Program {
    label: String,
    source: String,
    invalid_after: bool,
}

fn hook(point: Point, plain: &str, element: Element) -> (usize, String) {
    let act = "act()";
    match point {
        Convert(i) => (
            i,
            format!("{{valueOf() {{ {act}; return {plain} }}, toString() {{ {act}; return {plain} }}}}"),
        ),
        Invoke(i) => (
            i,
            format!("function (...a) {{ {act}; return ({plain}).apply(this, a) }}"),
        ),
        Outcome(i) => (
            i,
            format!(
                "function (...a) {{ const r = ({plain}).apply(this, a); return {{valueOf() {{ {act}; return r }}}} }}"
            ),
        ),
        ElementGet(i) => (
            i,
            format!(
                "{{length: 2, get 0() {{ {act}; return {v} }}, 1: {v}}}",
                v = element.value()
            ),
        ),
        LengthGet(i) => (
            i,
            format!(
                "{{get length() {{ {act}; return 2 }}, 0: {v}, 1: {v}}}",
                v = element.value()
            ),
        ),
        ElementConvert(i) => (
            i,
            format!(
                "[{{valueOf() {{ {act}; return {v} }}}}, {v}]",
                v = element.value()
            ),
        ),
        Species | SpeciesGet => unreachable!("species points install a constructor"),
    }
}

fn programs() -> Vec<(usize, Program)> {
    let mut out = Vec::new();
    let rows = rows();
    for (row_index, row) in rows.iter().enumerate() {
        let elements: &[Element] = match row.recv {
            Recv::Typed => &[Element::Uint8, Element::Float64, Element::BigInt64],
            Recv::Construct if row.call.contains("@C") => {
                &[Element::Uint8, Element::Float64, Element::BigInt64]
            }
            _ => &[Element::Uint8],
        };
        let views: &[View] = match row.recv {
            Recv::Typed | Recv::Data => &[View::Fixed, View::Tracking],
            _ => &[View::Fixed],
        };
        let actions: &[Action] = if row.recv == Recv::Shared {
            &[Action::Grow]
        } else {
            &[Action::Shrink, Action::Empty, Action::Grow, Action::Detach]
        };
        for &point in row.points {
            for &element in elements {
                for &view in views {
                    for &action in actions {
                        out.push((row_index, program(row, point, element, view, action)));
                    }
                }
            }
        }
    }
    out
}

fn program(row: &Row, point: Point, element: Element, view: View, action: Action) -> Program {
    let ctor = element.constructor();
    let fill = |s: &str| s.replace("@v", element.value()).replace("@C", ctor);
    let mut args: Vec<String> = row.args.iter().map(|a| fill(a)).collect();
    let species_base = if row.recv == Recv::Buffer {
        "ArrayBuffer"
    } else {
        ctor
    };
    let mut prelude = String::new();
    match point {
        Species => prelude = format!(
            "x.constructor = {{[Symbol.species]: function (...a) {{ act(); return new {species_base}(...a) }}}};"
        ),
        SpeciesGet => prelude = format!(
            "Object.defineProperty(x, 'constructor', {{get() {{ act(); return {species_base} }}}});"
        ),
        _ => {
            let (i, text) = hook(point, &args[point_arg(point)], element);
            args[i] = text;
        }
    }
    let mut call = fill(row.call);
    for (i, a) in args.iter().enumerate() {
        call = call.replace(&format!("@{i}"), a);
    }
    let shared = row.recv == Recv::Shared;
    let buffer = if shared {
        "new SharedArrayBuffer(32, {maxByteLength: 64})"
    } else {
        "new ArrayBuffer(32, {maxByteLength: 64})"
    };
    let receiver = match (row.recv, view) {
        (Recv::Typed, View::Tracking) => format!("new {ctor}(buf)"),
        (Recv::Typed, View::Fixed) => format!("new {ctor}(buf, 0, {})", 16 / element.width()),
        (Recv::Data, View::Tracking) => "new DataView(buf)".into(),
        (Recv::Data, View::Fixed) => "new DataView(buf, 0, 16)".into(),
        _ => "buf".into(),
    };
    let action_text = match (action, shared) {
        (Action::Shrink, _) => "buf.resize(12)",
        (Action::Empty, _) => "buf.resize(4)",
        (Action::Grow, false) => "buf.resize(48)",
        (Action::Grow, true) => "buf.grow(48)",
        (Action::Detach, _) => "buf.transfer()",
    };
    let source = format!(
        "export function main() {{
            const buf = {buffer};
            const bytes = new Uint8Array(buf);
            for (let i = 0; i < 32; i++) bytes[i] = i + 1;
            const x = {receiver};
            let fired = 0, snap = 'none';
            function act() {{
                if (fired++) return;
                {action_text};
                try {{ snap = Array.from(new Uint8Array(buf)).join(); }} catch (e) {{ snap = 'detached'; }}
            }}
            {prelude}
            let outcome;
            try {{ {call}; outcome = 'ok'; }} catch (e) {{ outcome = 'throw:' + (e && e.name); }}
            let after;
            try {{ after = Array.from(new Uint8Array(buf)).join(); }} catch (e) {{ after = 'detached'; }}
            return outcome + '|' + fired + '|' + snap + '|' + after;
        }}"
    );
    let invalid_after = match row.recv {
        Recv::Typed | Recv::Data => {
            action == Action::Detach
                || view == View::Fixed && matches!(action, Action::Shrink | Action::Empty)
        }
        Recv::Buffer | Recv::Construct => action == Action::Detach,
        Recv::Shared => false,
    };
    Program {
        label: format!("{:?} {point:?} {element:?} {view:?} {action:?}", row.member),
        source,
        invalid_after,
    }
}

fn point_arg(point: Point) -> usize {
    match point {
        Convert(i) | Invoke(i) | Outcome(i) | ElementGet(i) | LengthGet(i) | ElementConvert(i) => i,
        Species | SpeciesGet => usize::MAX,
    }
}

fn run(source: &str) -> Result<String, String> {
    let module = parse(source, Mode::Module, &Default::default()).map_err(|e| format!("{e:?}"))?;
    let artifact = compile_artifact(&module).map_err(|e| format!("{e:?}"))?;
    let code = verify_with_units(&artifact.encode(), artifact.required_units)
        .map_err(|e| format!("{e:?}"))?;
    let mut realm = Realm::with_builtins(Limits::default(), Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts)
        .with_regexp(&exact_js_regexp::RegExp);
    realm.load(code).map_err(|e| format!("{e:?}"))?;
    match realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(v)) => v
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("answered {v:?}")),
        other => Err(format!("{other:?}")),
    }
}

/// Runs one program and returns its finding, if any.
fn judge(row: &Row, program: &Program) -> Option<String> {
    let answer = catch_unwind(AssertUnwindSafe(|| run(&program.source)));
    let answer = match answer {
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            return Some(format!("panic: {message}"));
        }
        Ok(Err(failure)) => return Some(format!("failure: {failure}")),
        Ok(Ok(answer)) => answer,
    };
    let parts: Vec<&str> = answer.split('|').collect();
    let [outcome, fired, snap, after] = parts[..] else {
        return Some(format!("unreadable answer {answer}"));
    };
    if fired == "0" {
        return Some("not reached: the point ran no script".into());
    }
    if let Some(name) = outcome.strip_prefix("throw:") {
        if !row.errors.contains(&name) {
            return Some(format!(
                "threw {name}; {} names {:?}",
                row.clause, row.errors
            ));
        }
        if !row.prefix && snap != "detached" && snap != after {
            return Some(format!(
                "threw {name} after writing: [{snap}] became [{after}]"
            ));
        }
    } else if program.invalid_after {
        if let Some(name) = row.invalid {
            return Some(format!(
                "returned over an invalid receiver; {} throws {name}",
                row.clause
            ));
        }
    }
    None
}

/// The installed members without a row, and the rows that name fewer
/// arguments than their member declares.
fn uncovered(rows: &[Row]) -> Vec<String> {
    let mut missing = Vec::new();
    for (id, recv) in [
        (0u16, Recv::Buffer),
        (1, Recv::Data),
        (2, Recv::Typed),
        (13, Recv::Shared),
    ] {
        for member in BigIntTypedArrays.prototype_members(id) {
            let name = std::str::from_utf8(member.name).unwrap();
            let matching: Vec<&Row> = rows
                .iter()
                .filter(|row| match row.member {
                    Member::Extended(m) => {
                        recv == Recv::Typed
                            && exact_js_typed_arrays::TypedArrays.extended_method(member.id)
                                == Some(m)
                    }
                    m => m.installed() == Some((name, recv)),
                })
                .collect();
            if matching.is_empty() {
                missing.push(format!("{recv:?}.{name}"));
            }
            // A member whose arguments can run script names each of them.
            for row in matching.iter().filter(|row| !row.points.is_empty()) {
                if row.args.len() < member.length as usize {
                    missing.push(format!("{recv:?}.{name} argument {}", row.args.len()));
                }
            }
        }
    }
    for member in BigIntTypedArrays.constructor_members(0) {
        let name = std::str::from_utf8(member.name).unwrap();
        if !rows
            .iter()
            .any(|row| row.member.installed() == Some((name, Recv::Construct)))
        {
            missing.push(format!("ArrayBuffer.{name}"));
        }
    }
    missing
}

#[test]
fn every_provider_member_has_a_row() {
    let missing = uncovered(&rows());
    assert!(missing.is_empty(), "members without a row: {missing:?}");
}

#[test]
fn seeded_a_member_without_a_row_or_an_argument_is_listed() {
    let mut rows = rows();
    rows.retain(|row| row.member != Member::TypedFill);
    let slice = rows
        .iter_mut()
        .find(|row| row.member == Member::TypedSlice)
        .unwrap();
    slice.args = &["0"];
    let missing = uncovered(&rows);
    assert_eq!(missing, ["Typed.slice argument 1", "Typed.fill"]);
}

#[test]
fn a_buffer_that_changes_under_a_method() {
    std::panic::set_hook(Box::new(|_| {}));
    let rows = rows();
    let programs = programs();
    let mut findings = Vec::new();
    for (row, program) in &programs {
        if let Some(finding) = judge(&rows[*row], program) {
            findings.push(format!("{}: {finding}", program.label));
        }
    }
    let _ = std::panic::take_hook();
    println!("ran {} programs", programs.len());
    assert!(
        programs.len() > 900,
        "the table generated {}",
        programs.len()
    );
    assert!(
        findings.is_empty(),
        "{} of {} programs:\n{}",
        findings.len(),
        programs.len(),
        findings.join("\n")
    );
}

#[test]
fn seeded_each_property_refuses_its_failure() {
    let rows = rows();
    let fill = rows
        .iter()
        .find(|row| row.member == Member::TypedFill)
        .unwrap();
    let base = program(
        fill,
        Convert(0),
        Element::Uint8,
        View::Fixed,
        Action::Shrink,
    );
    for anchor in ["x.fill(", "act();"] {
        assert!(
            base.source.contains(anchor),
            "seed anchor {anchor} is absent"
        );
    }
    assert_eq!(base.source.matches("x.fill(").count(), 1);
    // A method that writes and then throws is refused.
    let wrote = Program {
        source: base.source.replace(
            "x.fill(",
            "((v) => { +v; bytes[0] = 99; throw new TypeError() })(",
        ),
        ..program(
            fill,
            Convert(0),
            Element::Uint8,
            View::Fixed,
            Action::Shrink,
        )
    };
    assert!(judge(fill, &wrote).is_some_and(|finding| finding.contains("after writing")));
    // An error the clause does not name is refused.
    let wrong = Program {
        source: base
            .source
            .replace("x.fill(", "((v) => { +v; throw new RangeError() })("),
        ..program(
            fill,
            Convert(0),
            Element::Uint8,
            View::Fixed,
            Action::Shrink,
        )
    };
    assert!(judge(fill, &wrong).is_some_and(|finding| finding.starts_with("threw RangeError")));
    // A method that returns over an invalid receiver is refused.
    let returned = Program {
        source: base.source.replace("x.fill(", "Number("),
        ..program(
            fill,
            Convert(0),
            Element::Uint8,
            View::Fixed,
            Action::Shrink,
        )
    };
    assert!(judge(fill, &returned)
        .is_some_and(|finding| finding.starts_with("returned over an invalid receiver")));
    // A point that runs no script is refused.
    let silent = Program {
        source: base.source.replace("act();", ""),
        ..program(
            fill,
            Convert(0),
            Element::Uint8,
            View::Fixed,
            Action::Shrink,
        )
    };
    assert!(judge(fill, &silent).is_some_and(|finding| finding.starts_with("not reached")));
}
