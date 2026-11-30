//! The graphs of an image that restore holds acyclic before a realm is
//! opened on it: a walk the VM makes along one must end.
use super::*;
use std::collections::BTreeMap;
use wire::{invalid, require, Checked};

/// A parked generator delegates to the generator its state record names at
/// its delegation point. Restore refuses a cycle of those, which a walk to
/// the innermost generator would never leave, and a chain of more
/// generators than one walk steps through (`generators::CHAIN`); a realm
/// parks no chain that long, since each resumed generator of one takes a
/// frame's place under the frame limit.
pub(super) fn validate_delegations(s: &State) -> Checked<()> {
    let Some(program) = s.program.as_ref() else {
        return Ok(());
    };
    let delegate = |id: u32| -> Option<u32> {
        let mut generator = s.heap.words(V::handle(K::Generator, id)).ok()?;
        let record = generator.nth(1)?;
        record.handle_id(K::Suspended)?;
        let mut words = s.heap.words(record).ok()?;
        let function = Realm::index(s.heap.words(words.next()?).ok()?.next()?)?;
        let point = Realm::index(words.next()?)?;
        let slot = program
            .0
            .functions
            .get(function)?
            .resume
            .get(point)?
            .delegate?;
        // Two words are read; the delegate is word `4 + slot`.
        words.nth(2 + slot as usize)?.handle_id(K::Generator)
    };
    // The generators each generator delegates through, once its chain has
    // been followed to its end; `FOLLOWING` while it is being followed.
    const FOLLOWING: usize = usize::MAX;
    let mut below: BTreeMap<u32, usize> = BTreeMap::new();
    for (id, entry) in s.heap.entries.iter().enumerate() {
        if entry
            .as_ref()
            .is_none_or(|entry| entry.kind != K::Generator)
        {
            continue;
        }
        let mut path = Vec::new();
        let mut at = id as u32;
        let mut depth = loop {
            if let Some(&known) = below.get(&at) {
                break known;
            }
            let Some(next) = delegate(at) else {
                below.insert(at, 0);
                break 0;
            };
            below.insert(at, FOLLOWING);
            path.push(at);
            at = next;
        };
        require(depth != FOLLOWING, "delegation cycle")?;
        for generator in path.into_iter().rev() {
            depth += 1;
            below.insert(generator, depth);
        }
        require(depth < generators::CHAIN, "delegation depth")?;
    }
    Ok(())
}

/// The prototype a property read of `obj` goes to next, as
/// `Realm::resolved_proto` answers it, without making any: an instance's
/// word, an attribute row's override, a class's parent, a generator's
/// word, and otherwise the prototype of the value's own kind (an array's,
/// a map's, a boxed number's, a typed array's by its element kind). A
/// kind's prototype the realm has not yet made is made at its first read,
/// inheriting from `Object.prototype`, an iterator's from the iterator
/// prototype, so the chain goes on from there.
fn parent(s: &State, obj: V) -> Checked<V> {
    let Some((kind, id)) = obj.reference() else {
        return Ok(V::NULL);
    };
    if obj == s.object_proto || kind == K::ModuleNamespace {
        return Ok(V::NULL);
    }
    let word = |of: V, at: usize| {
        let mut words = s.heap.words(of).map_err(|_| invalid("prototype owner"))?;
        words.nth(at).ok_or_else(|| invalid("prototype word"))
    };
    if kind == K::Instance {
        return word(obj, 1);
    }
    if let Some(prototype) = s.attributes.get(&id).and_then(|row| row.prototype) {
        return Ok(prototype);
    }
    if kind == K::Class {
        return Ok(match word(obj, 1)? {
            parent if parent.reference().is_some() => parent,
            _ => s.function_proto,
        });
    }
    if snapshot::snapshot_callable(obj) {
        return Ok(s.function_proto);
    }
    let made = |key: u32| s.intrinsics.get(&key).copied();
    let base = if kind == K::PrimitiveBox {
        word(obj, 0)?
    } else {
        obj
    };
    let family = if base.as_number().is_some() {
        "Number"
    } else if base.as_bool().is_some() {
        "Boolean"
    } else {
        match base.reference().map(|(kind, _)| kind) {
            Some(K::String) => "String",
            Some(K::Symbol) => "Symbol",
            Some(K::BigInt) => "BigInt",
            Some(K::Date) => "Date",
            Some(K::Array) => "Array",
            Some(K::Map) => "Map",
            Some(K::Set) => "Set",
            Some(K::Promise) => "Promise",
            Some(K::WeakMap) => "WeakMap",
            Some(K::WeakSet) => "WeakSet",
            Some(K::TypedArray | K::ArrayBuffer) => {
                let element = if kind == K::ArrayBuffer {
                    let shared = s.heap.bounds.get(&id).is_some_and(|bounds| bounds.shared);
                    u32::from(if shared { typed::SHARED_BUFFER_ID } else { 0 })
                } else {
                    Realm::index(word(obj, 1)?).ok_or_else(|| invalid("view kind"))? as u32
                };
                let prototype = made(intrinsics::PROTOTYPE | intrinsics::TYPED | element);
                return Ok(prototype.unwrap_or(s.object_proto));
            }
            Some(K::Generator | K::AsyncGenerator) => return word(obj, 2),
            Some(K::Iterator) => {
                let prototype =
                    made(intrinsics::ITERATOR).or_else(|| made(generators::ITERATOR_PROTOTYPE));
                return Ok(prototype.unwrap_or(s.object_proto));
            }
            _ => return Ok(s.object_proto),
        }
    };
    let key = V::builtin("global", family.as_bytes())
        .and_then(V::core_id)
        .map(|key| intrinsics::PROTOTYPE | u32::from(key));
    Ok(key.and_then(made).unwrap_or(s.object_proto))
}

/// Refuses a cycle of prototypes. A chain that does not go by its kinds'
/// own prototypes to `Object.prototype` starts at an object with an
/// attribute row naming its prototype, at a class, whose word 1 is its
/// parent, at a generator, whose word 2 is its prototype, at an instance,
/// whose word 1 is, or at a prototype the realm made for a kind; a cycle
/// holds one of those, so following each to its end finds every cycle.
pub(super) fn validate_prototypes(s: &State) -> Checked<()> {
    const FOLLOWING: u8 = 1;
    const ENDS: u8 = 2;
    let mut marks = vec![0u8; s.heap.entries.len()];
    let overridden = s
        .attributes
        .iter()
        .filter(|(_, row)| row.prototype.is_some())
        .map(|(&owner, _)| owner);
    let worded = s.heap.entries.iter().enumerate().filter_map(|(id, entry)| {
        let kind = entry.as_ref()?.kind;
        matches!(
            kind,
            K::Class | K::Generator | K::AsyncGenerator | K::Instance
        )
        .then_some(id as u32)
    });
    let kinds = s
        .intrinsics
        .values()
        .filter_map(|made| made.reference().map(|(_, id)| id));
    let owners: Vec<u32> = overridden.chain(worded).chain(kinds).collect();
    for owner in owners {
        let entry = s
            .heap
            .entries
            .get(owner as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| invalid("prototype owner"))?;
        let mut obj = V::handle(entry.kind, owner);
        let mut path = Vec::new();
        while let Some((_, id)) = obj.reference() {
            let mark = marks
                .get_mut(id as usize)
                .ok_or_else(|| invalid("prototype"))?;
            if *mark == ENDS {
                break;
            }
            require(*mark != FOLLOWING, "prototype cycle")?;
            *mark = FOLLOWING;
            path.push(id);
            obj = parent(s, obj)?;
        }
        for id in path {
            marks[id as usize] = ENDS;
        }
    }
    Ok(())
}
