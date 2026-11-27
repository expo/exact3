#![forbid(unsafe_code)]
//! Stable identities for frozen methods and namespaces in the Core unit.
mod math;
pub use exact_num::js as number_to_string;
mod number;
pub use math::{math, parse_float, parse_int, random, string_number};
pub use number::{fixed, radix_string};

const GROUPS: &[(&str, &[&str])] = &[
    (
        "global",
        &[
            "Object",
            "Array",
            "String",
            "Number",
            "Math",
            "JSON",
            "Map",
            "Set",
            "WeakMap",
            "WeakSet",
            "Promise",
            "Symbol",
            "isNaN",
            "isFinite",
            "parseInt",
            "parseFloat",
            "queueMicrotask",
            "Function",
            "\0function",
            "\0arguments",
        ],
    ),
    (
        "Object",
        &[
            "keys",
            "values",
            "entries",
            "assign",
            "create",
            "freeze",
            "isFrozen",
            "hasOwn",
            "defineProperty",
            "getPrototypeOf",
            "is",
            "setPrototypeOf",
            "preventExtensions",
            "isExtensible",
        ],
    ),
    ("object", &["hasOwnProperty"]),
    ("Array", &["isArray", "from"]),
    (
        "array",
        &[
            "push",
            "pop",
            "shift",
            "unshift",
            "slice",
            "splice",
            "concat",
            "indexOf",
            "includes",
            "join",
            "map",
            "filter",
            "reduce",
            "forEach",
            "find",
            "findIndex",
            "some",
            "every",
            "flat",
            "reverse",
            "sort",
        ],
    ),
    (
        "string",
        &[
            "charCodeAt",
            "charAt",
            "codePointAt",
            "slice",
            "substring",
            "indexOf",
            "lastIndexOf",
            "includes",
            "startsWith",
            "endsWith",
            "split",
            "trim",
            "trimStart",
            "trimEnd",
            "toLowerCase",
            "toUpperCase",
            "replace",
            "replaceAll",
            "repeat",
            "padStart",
            "padEnd",
        ],
    ),
    ("String", &["fromCharCode", "fromCodePoint"]),
    (
        "Number",
        &[
            "isNaN",
            "isFinite",
            "isInteger",
            "isSafeInteger",
            "parseInt",
            "parseFloat",
        ],
    ),
    ("number", &["toFixed", "toString"]),
    (
        "Math",
        &[
            "abs", "floor", "ceil", "round", "trunc", "sqrt", "pow", "sin", "cos", "tan", "atan2",
            "log", "log2", "log10", "exp", "min", "max", "sign", "clz32", "imul", "hypot",
            "random",
        ],
    ),
    ("JSON", &["parse", "stringify"]),
    (
        "map",
        &[
            "get", "set", "has", "delete", "clear", "keys", "values", "entries", "forEach",
        ],
    ),
    (
        "set",
        &["add", "has", "delete", "clear", "values", "forEach"],
    ),
    ("weakMap", &["get", "set", "has", "delete"]),
    ("weakSet", &["add", "has", "delete"]),
    (
        "Promise",
        &["resolve", "reject", "all", "race", "allSettled"],
    ),
    ("promise", &["then", "catch", "finally"]),
    ("Symbol", &["for", "keyFor"]),
    ("iterator", &["next"]),
    (
        "errors",
        &[
            "Error",
            "TypeError",
            "RangeError",
            "EvalError",
            "SyntaxError",
            "ReferenceError",
            "AggregateError",
        ],
    ),
    (
        "function",
        &["", "call", "apply", "bind", "toString", "throwTypeError"],
    ),
];
pub fn resolve(group: &str, name: &[u8]) -> Option<u16> {
    let (g, (_, names)) = GROUPS.iter().enumerate().find(|(_, row)| row.0 == group)?;
    Some(((g as u16) << 8) | names.iter().position(|n| n.as_bytes() == name)? as u16)
}
pub fn method(id: u16) -> Option<(&'static str, &'static str)> {
    let &(group, names) = GROUPS.get((id >> 8) as usize)?;
    Some((group, *names.get((id & 255) as usize)?))
}
pub fn constant(group: &str, name: &[u8]) -> Option<f64> {
    use std::f64::consts::*;
    Some(match (group, name) {
        ("Number", b"MAX_SAFE_INTEGER") => 9007199254740991.,
        ("Number", b"MIN_SAFE_INTEGER") => -9007199254740991.,
        ("Number", b"EPSILON") => f64::EPSILON,
        ("Number", b"NaN") => f64::NAN,
        ("Number", b"POSITIVE_INFINITY") => f64::INFINITY,
        ("Number", b"NEGATIVE_INFINITY") => f64::NEG_INFINITY,
        ("Math", b"PI") => PI,
        ("Math", b"E") => E,
        ("Math", b"LN2") => LN_2,
        ("Math", b"SQRT2") => SQRT_2,
        _ => return None,
    })
}
