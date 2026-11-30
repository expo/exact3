#![forbid(unsafe_code)]
//! `structuredClone` over the realm's object model (LLP 1189 §6.1): HTML's
//! serialization and deserialization as one walk within one realm.
//!
//! The walk visits a value where serialization would serialize it and makes
//! its clone there, before any of its properties is read, so a getter runs
//! only once the clone of everything visited before it is charged. A source
//! and its clone are remembered together: a value reached again answers with
//! the clone it has. The transfer list's buffers get their targets before
//! the walk and their bytes after it.
use exact_js_vm::{
    BuiltinResult as Run, CloneContext, CloneKind, CloneProvider, JsValue as V, Realm,
};

pub struct StructuredClone;

/// The walk's own prices in fuel, each paid before the work it names. A
/// property read or defined, a getter and a collection insertion pay what
/// the object model charges script for them besides.
pub mod price {
    /// Each value serialization is asked for, a repeat included.
    pub const VALUE: usize = 1;
    /// Each object cloned.
    pub const RECORD: usize = 8;
    /// Each key listed, read or not.
    pub const PROPERTY: usize = 2;
    /// Each key or value of a map, and each value of a set.
    pub const ENTRY: usize = 2;
    /// Each entry of the transfer list.
    pub const TRANSFER: usize = 8;
    /// Each byte of an array buffer or a matcher program copied. A
    /// transferred buffer's bytes move and pay nothing.
    pub const BYTE: usize = 1;
}

/// Native bytes charged for a frame of the walk while it is open.
const FRAME: usize = 96;

enum Frame {
    /// A clone made and remembered whose contents are not yet listed.
    Pending {
        source: V,
        clone: V,
        kind: CloneKind,
    },
    Properties {
        source: V,
        clone: V,
        keys: Vec<V>,
        next: usize,
        /// The length an array had when it was visited.
        length: Option<usize>,
        roots: usize,
    },
    Entries {
        clone: V,
        entries: Vec<V>,
        next: usize,
        /// The clone of a map entry's key, until its value is cloned.
        key: Option<V>,
        map: bool,
        roots: usize,
    },
}

impl CloneProvider for StructuredClone {
    fn install(&self, realm: &mut Realm, global: V) -> Run<()> {
        realm.define_structured_clone(global)
    }

    fn call(&self, cx: &mut CloneContext<'_>, args: &[V]) -> Run<V> {
        cx.call(args, clone_value)
    }
}

/// The clone of `value` under `options`, whose transfer list it moves.
fn clone_value(cx: &mut CloneContext<'_>, value: V, options: V) -> Run<V> {
    let sources = cx.transfers(options)?;
    let memory = cx.memory()?;
    let mut targets = Vec::with_capacity(sources.len());
    for &source in &sources {
        cx.pay(price::TRANSFER)?;
        if !cx.is_buffer(source) {
            return Err(cx.refuse("a transfer list entry that is not an array buffer"));
        }
        if cx.buffer_state(source)?.shared {
            return Err(cx.refuse("a shared array buffer in the transfer list"));
        }
        if cx.recall(memory, source)?.is_some() {
            return Err(cx.refuse("an array buffer listed twice for transfer"));
        }
        let target = cx.transfer_target(source)?;
        cx.root(target)?;
        cx.remember(memory, source, target)?;
        targets.push(target);
    }
    let clone = walk(cx, memory, value)?;
    for (&source, &target) in sources.iter().zip(&targets) {
        if cx.buffer_state(source)?.detached {
            return Err(cx.refuse("a detached array buffer in the transfer list"));
        }
        cx.transfer(source, target)?;
    }
    Ok(clone)
}

fn walk(cx: &mut CloneContext<'_>, memory: V, value: V) -> Run<V> {
    let mut stack = Vec::new();
    let answer = visit(cx, memory, &mut stack, value)?;
    while let Some(top) = stack.len().checked_sub(1) {
        match &mut stack[top] {
            Frame::Pending {
                source,
                clone,
                kind,
            } => {
                let (source, clone, kind) = (*source, *clone, *kind);
                let roots = cx.roots();
                stack[top] = if matches!(kind, CloneKind::Map | CloneKind::Set) {
                    Frame::Entries {
                        clone,
                        entries: cx.entries(source)?,
                        next: 0,
                        key: None,
                        map: kind == CloneKind::Map,
                        roots,
                    }
                } else {
                    let length = match kind {
                        CloneKind::Array => Some(cx.array_length(source)?),
                        _ => None,
                    };
                    Frame::Properties {
                        source,
                        clone,
                        keys: cx.keys(source)?,
                        next: 0,
                        length,
                        roots,
                    }
                };
            }
            Frame::Properties {
                source,
                clone,
                keys,
                next,
                length,
                roots,
            } => {
                let (source, clone) = (*source, *clone);
                let Some(&key) = keys.get(*next) else {
                    if let Some(length) = *length {
                        cx.set_array_length(clone, length)?;
                    }
                    cx.release(*roots, keys.len() * 8 + FRAME);
                    stack.pop();
                    continue;
                };
                *next += 1;
                cx.pay(price::PROPERTY)?;
                if !cx.has_own(source, key)? {
                    continue;
                }
                let value = cx.get(source, key)?;
                let mark = cx.roots();
                cx.root(value)?;
                let copy = visit(cx, memory, &mut stack, value)?;
                cx.define(clone, key, copy)?;
                cx.release(mark, 0);
            }
            Frame::Entries {
                clone,
                entries,
                next,
                key,
                map,
                roots,
            } => {
                let (clone, map, held) = (*clone, *map, *key);
                let Some(&value) = entries.get(*next) else {
                    cx.release(*roots, entries.len() * 8 + FRAME);
                    stack.pop();
                    continue;
                };
                *next += 1;
                cx.pay(price::ENTRY)?;
                let mark = cx.roots();
                let copy = visit(cx, memory, &mut stack, value)?;
                match (map, held) {
                    (true, None) => {
                        if let Frame::Entries { key, .. } = &mut stack[top] {
                            *key = Some(copy);
                        }
                    }
                    (true, Some(first)) => {
                        cx.insert(clone, first, copy)?;
                        if let Frame::Entries { key, .. } = &mut stack[top] {
                            *key = None;
                        }
                    }
                    (false, _) => cx.insert(clone, copy, copy)?,
                }
                cx.release(mark, 0);
            }
        }
    }
    Ok(answer)
}

/// The clone of `value`: itself for a primitive, the remembered clone for a
/// source met before, and otherwise a new record, whose contents the walk
/// fills once the caller has placed it.
fn visit(cx: &mut CloneContext<'_>, memory: V, stack: &mut Vec<Frame>, value: V) -> Run<V> {
    cx.pay(price::VALUE)?;
    let kind = cx.kind(value)?;
    match kind {
        CloneKind::Primitive => return Ok(value),
        CloneKind::Refused(what) => return Err(cx.refuse(what)),
        _ => {}
    }
    if let Some(known) = cx.recall(memory, value)? {
        return Ok(known);
    }
    cx.pay(price::RECORD)?;
    let clone = match kind {
        CloneKind::Boxed => cx.boxed(value)?,
        CloneKind::Date => cx.date(value)?,
        CloneKind::RegExp => {
            let bytes = cx.regexp_bytes(value)?;
            cx.pay(bytes * price::BYTE)?;
            cx.regexp(value)?
        }
        CloneKind::Buffer => {
            let state = cx.buffer_state(value)?;
            if state.shared {
                return Err(cx.refuse("a shared array buffer"));
            }
            if state.detached {
                return Err(cx.refuse("a detached array buffer"));
            }
            cx.pay(state.bytes * price::BYTE)?;
            cx.buffer(value)?
        }
        CloneKind::View => {
            let Some(buffer) = cx.view_buffer(value)? else {
                return Err(cx.refuse("a view that is detached or out of bounds"));
            };
            let buffer = visit(cx, memory, stack, buffer)?;
            cx.view(value, buffer)?
        }
        CloneKind::Map => cx.map()?,
        CloneKind::Set => cx.set()?,
        CloneKind::Error => cx.error(value)?,
        CloneKind::Array => cx.array()?,
        CloneKind::Plain => cx.object()?,
        CloneKind::Primitive | CloneKind::Refused(_) => unreachable!(),
    };
    cx.root(clone)?;
    cx.remember(memory, value, clone)?;
    if matches!(
        kind,
        CloneKind::Map | CloneKind::Set | CloneKind::Array | CloneKind::Plain
    ) {
        cx.hold(FRAME)?;
        stack.push(Frame::Pending {
            source: value,
            clone,
            kind,
        });
    }
    Ok(clone)
}
