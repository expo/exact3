use std::{collections::BTreeMap, ffi::c_void, ptr};

#[derive(Default)]
pub struct Cursor {
    incarnation: u64,
    epoch: u64,
    names: BTreeMap<u32, (u32, Box<str>)>,
}

pub type Receive = extern "C" fn(*mut c_void, u32, u32, *const u8, usize);

/// # Safety
/// The cursor is null or belongs to this exclusive UIKit session turn.
#[inline]
pub unsafe fn read_test_identifiers(
    mut query: impl FnMut(Option<(u64, u64)>, &mut dyn FnMut(u32, u32, &str)) -> Option<(u64, u64)>,
    mut cursor: *mut Cursor,
    context: *mut c_void,
    receive: Receive,
) -> *mut Cursor {
    if cursor.is_null() {
        cursor = Box::into_raw(Box::default());
    }
    let state = &mut *cursor;
    let since = (state.incarnation != 0).then_some((state.incarnation, state.epoch));
    let mut seen = std::collections::BTreeSet::new();
    let mut emit = |slot, id, value: Option<&str>| {
        let (bytes, count) = value.map_or((ptr::null(), 0), |s| (s.as_ptr(), s.len()));
        receive(context, slot, id, bytes, count);
    };
    if let Some((incarnation, epoch)) = query(since, &mut |slot, id, name| {
        seen.insert(slot);
        publish::<false>(&mut state.names, slot, id, Some(name), &mut emit);
    }) {
        state.names.retain(|&slot, _| {
            if seen.contains(&slot) {
                return true;
            }
            emit(slot, 0, None);
            false
        });
        state.incarnation = incarnation;
        state.epoch = epoch;
    }
    cursor
}

/// # Safety
/// The cursor is null or belongs to this exclusive UIKit session turn.
pub unsafe fn read(
    engine: &crate::CoreEngine,
    cursor: *mut Cursor,
    context: *mut c_void,
    receive: Receive,
) -> *mut Cursor {
    read_test_identifiers(
        |since, f| engine.test_identifiers(since, |slot, id, name| f(slot, id, name)),
        cursor,
        context,
        receive,
    )
}

/// # Safety
/// The cursor is null or was returned by the identifier reader and has not been freed.
#[no_mangle]
pub unsafe extern "C" fn exact_identifier_cursor_free(cursor: *mut Cursor) {
    if !cursor.is_null() {
        drop(Box::from_raw(cursor));
    }
}

fn publish<const EXCESS: bool>(
    names: &mut BTreeMap<u32, (u32, Box<str>)>,
    slot: u32,
    id: u32,
    value: Option<&str>,
    update: &mut impl FnMut(u32, u32, Option<&str>),
) {
    let value = value.filter(|value| !value.is_empty());
    let previous = names.get(&slot).map(|(id, value)| (*id, value.as_ref()));
    if previous == value.map(|value| (id, value)) && !EXCESS {
        return;
    }
    if let Some(value) = value {
        names.insert(slot, (id, value.into()));
    } else {
        names.remove(&slot);
    }
    update(slot, id, value);
}

/// # Safety
/// All pointers belong to the current exclusive UIKit session turn.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_identifiers(
    raw: *mut c_void,
    cursor: *mut Cursor,
    context: *mut c_void,
    receive: Receive,
) -> *mut Cursor {
    let session = &mut *raw.cast::<super::Session>();
    if let Ok(loaded) = session.engine() {
        return read(&loaded.engine, cursor, context, receive);
    }
    cursor
}

#[cfg(all(test, not(any(exact_apple_canvas, exact_core_product))))]
mod tests {
    use super::*;

    #[test]
    fn publish_emits_only_changed_identifiers_unless_seeded() {
        let mut names = BTreeMap::new();
        let mut run = |excess: bool, slot: u32, id: u32, value: Option<&str>| {
            let mut updates = Vec::new();
            let mut push = |slot: u32, id: u32, value: Option<&str>| {
                updates.push((slot, id, value.map(str::to_owned)));
            };
            if excess {
                publish::<true>(&mut names, slot, id, value, &mut push);
            } else {
                publish::<false>(&mut names, slot, id, value, &mut push);
            }
            updates
        };
        assert_eq!(
            run(false, 2, 2, Some("same")),
            vec![(2, 2, Some("same".into()))]
        );
        assert!(run(false, 2, 2, Some("same")).is_empty());
        assert_eq!(
            run(true, 2, 2, Some("same")),
            vec![(2, 2, Some("same".into()))]
        );
        assert_eq!(run(false, 2, 2, Some("")), vec![(2, 2, None)]);
        assert!(names.is_empty());
    }
}
