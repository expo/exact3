//! Incremental test-identifier cursor over [`exact_core_engine::CoreEngine`].
use exact_core_engine::{CoreEngine, DataPath};
use std::{collections::BTreeMap, ffi::c_void, ptr};

#[derive(Default)]
pub struct Cursor {
    epoch: u64,
    names: BTreeMap<u32, (u32, Box<str>)>,
}

pub type Receive = extern "C" fn(*mut c_void, u32, u32, *const u8, usize);

/// # Safety
/// The cursor is null or belongs to this exclusive UIKit session turn.
pub unsafe fn read<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>(
    engine: &CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    mut cursor: *mut Cursor,
    context: *mut c_void,
    receive: Receive,
) -> *mut Cursor
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    if cursor.is_null() {
        cursor = Box::into_raw(Box::default());
    }
    let (epoch, live) = engine.live_test_ids();
    sample::<false>(epoch, &live, &mut *cursor, |slot, id, value| {
        let (bytes, count) = value.map_or((ptr::null(), 0), |s| (s.as_ptr(), s.len()));
        receive(context, slot, id, bytes, count);
    });
    cursor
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

fn sample<const EXCESS: bool>(
    epoch: u64,
    live: &[(u32, u32, String)],
    cursor: &mut Cursor,
    mut update: impl FnMut(u32, u32, Option<&str>),
) {
    if cursor.epoch == epoch && !cursor.names.is_empty() && !EXCESS {
        return;
    }
    let mut seen = BTreeMap::new();
    for (slot, id, value) in live {
        seen.insert(*slot, (*id, value.as_str()));
        publish::<EXCESS>(
            &mut cursor.names,
            *slot,
            *id,
            Some(value.as_str()),
            &mut update,
        );
    }
    let removed: Vec<u32> = cursor
        .names
        .keys()
        .copied()
        .filter(|slot| !seen.contains_key(slot))
        .collect();
    for slot in removed {
        publish::<false>(&mut cursor.names, slot, 0, None, &mut update);
    }
    cursor.epoch = epoch;
}

/// # Safety
/// All pointers belong to the current exclusive UIKit session turn.
#[cfg(not(exact_core_product))]
#[no_mangle]
pub unsafe extern "C" fn exact_session_identifiers(
    raw: *mut c_void,
    cursor: *mut Cursor,
    context: *mut c_void,
    receive: Receive,
) -> *mut Cursor {
    let session = &mut *raw.cast::<super::Session>();
    if let Ok(loaded) = session.engine() {
        #[cfg(not(exact_apple_canvas))]
        return read(&loaded.engine, cursor, context, receive);
        #[cfg(exact_apple_canvas)]
        return read(loaded.engine.core(), cursor, context, receive);
    }
    cursor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identifier_cursor_publishes_only_changes() {
        let mut cursor = Cursor::default();
        let mut seeded = Cursor::default();
        let initial = vec![(2, 2, "same".to_string())];
        let run = |epoch: u64, live: &[(u32, u32, String)], c: &mut Cursor, excess: bool| {
            let mut updates = Vec::new();
            if excess {
                sample::<true>(epoch, live, c, |_, id, text| {
                    updates.push((id, text.map(str::to_owned)));
                });
            } else {
                sample::<false>(epoch, live, c, |_, id, text| {
                    updates.push((id, text.map(str::to_owned)));
                });
            }
            updates
        };
        assert_eq!(
            run(1, &initial, &mut cursor, false),
            vec![(2, Some("same".into()))]
        );
        assert_eq!(
            run(1, &initial, &mut seeded, false),
            vec![(2, Some("same".into()))]
        );
        // Unchanged revision emits zero callbacks; excess seed emits a redundant callback.
        assert_eq!(run(2, &initial, &mut cursor, false), vec![]);
        assert_eq!(
            run(2, &initial, &mut seeded, true),
            vec![(2, Some("same".into()))]
        );
        // Rename emits one callback.
        let renamed = vec![(2, 2, "renamed-λ".to_string())];
        assert_eq!(
            run(3, &renamed, &mut cursor, false),
            vec![(2, Some("renamed-λ".into()))]
        );
        // Removal clears the identifier.
        assert_eq!(run(4, &[], &mut cursor, false), vec![(0, None)]);
        assert!(cursor.names.is_empty());
    }
}
