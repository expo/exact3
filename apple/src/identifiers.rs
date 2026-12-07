#[cfg(not(exact_core_product))]
use exact_engine_interim::{Answering, Interim};
#[cfg(not(exact_core_product))]
use exact_kernel::{Kernel, PropId};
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
#[cfg(not(exact_core_product))]
pub unsafe fn read<S: Answering>(
    engine: &Interim<S>,
    mut cursor: *mut Cursor,
    context: *mut c_void,
    receive: Receive,
) -> *mut Cursor {
    engine.image_read(|kernel, _, _| {
        if cursor.is_null() {
            cursor = Box::into_raw(Box::default());
        }
        sample::<false>(
            kernel,
            &mut *cursor,
            || {},
            |slot, id, value| {
                let (bytes, count) = value.map_or((ptr::null(), 0), |s| (s.as_ptr(), s.len()));
                receive(context, slot, id, bytes, count);
            },
        );
    });
    cursor
}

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
#[cfg(exact_core_product)]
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

#[cfg(not(exact_core_product))]
fn sample<const EXCESS: bool>(
    kernel: &Kernel,
    cursor: &mut Cursor,
    mut count_read: impl FnMut(),
    mut update: impl FnMut(u32, u32, Option<&str>),
) {
    let incarnation = kernel.incarnation();
    let epoch = kernel.epoch();
    let same = cursor.incarnation == incarnation;
    if same && cursor.epoch == epoch {
        return;
    }
    let arena = kernel.arena();
    let mut sample = |names: &mut _, slot, id, update: &mut _| {
        count_read();
        publish::<EXCESS>(
            names,
            slot,
            id,
            arena.props(slot).str(PropId::TestId),
            update,
        );
    };
    if let Some(receipts) = same.then(|| kernel.receipts_since(cursor.epoch)).flatten() {
        for receipt in receipts {
            for key in receipt.destroyed {
                if !arena.is_live(key.index) {
                    publish::<false>(&mut cursor.names, key.index, 0, None, &mut update);
                }
            }
            for key in receipt.created.into_iter().chain(receipt.touched) {
                if let Some(id) = kernel.node_by_key(key).map(|node| node.id) {
                    sample(&mut cursor.names, key.index, id, &mut update);
                }
            }
        }
    } else {
        for slot in arena.iter_live() {
            sample(&mut cursor.names, slot, arena.local_id(slot), &mut update);
        }
        cursor.names.retain(|&slot, _| {
            if arena.is_live(slot) {
                return true;
            }
            update(slot, 0, None);
            false
        });
    }
    cursor.incarnation = incarnation;
    cursor.epoch = epoch;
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

/// Reads from a kernel whose session is not an interim engine. Inline, so a product
/// that never calls it holds no code for it.
///
/// # Safety
/// The cursor is null or belongs to this exclusive UIKit session turn.
#[cfg(not(exact_core_product))]
#[inline]
pub unsafe fn read_kernel(
    kernel: &Kernel,
    mut cursor: *mut Cursor,
    context: *mut c_void,
    receive: Receive,
) -> *mut Cursor {
    if cursor.is_null() {
        cursor = Box::into_raw(Box::default());
    }
    sample::<false>(
        kernel,
        &mut *cursor,
        || {},
        |slot, id, value| {
            let (bytes, count) = value.map_or((ptr::null(), 0), |s| (s.as_ptr(), s.len()));
            receive(context, slot, id, bytes, count);
        },
    );
    cursor
}

#[cfg(all(test, not(exact_core_product)))]
mod tests {
    use super::*;
    use exact_kernel::{NodeType, Op};

    fn set(id: u32, prop: PropId, value: &str) -> Op {
        Op::SetProp {
            id,
            prop,
            value: value.into(),
        }
    }

    fn counted<const EXCESS: bool>(
        kernel: &Kernel,
        cursor: &mut Cursor,
    ) -> (usize, Vec<(u32, Option<String>)>) {
        let mut reads = 0;
        let mut updates = Vec::new();
        sample::<EXCESS>(
            kernel,
            cursor,
            || reads += 1,
            |_, id, text| {
                updates.push((id, text.map(str::to_owned)));
            },
        );
        (reads, updates)
    }

    #[test]
    fn the_identifier_cursor_reads_only_new_commit_candidates() {
        for size in [8, 64] {
            let mut kernel = Kernel::with_monospace();
            let mut ops: Vec<_> = (1..=size)
                .map(|id| Op::CreateView {
                    id,
                    node_type: NodeType::View,
                })
                .collect();
            ops.push(set(2, PropId::TestId, "same"));
            kernel.apply(0, 1, &ops).unwrap();
            let mut cursor = Cursor::default();
            let mut seeded = Cursor::default();
            for cursor in [&mut cursor, &mut seeded] {
                assert_eq!(
                    counted::<false>(&kernel, cursor),
                    (size as usize, vec![(2, Some("same".into()))])
                );
                assert_eq!(cursor.names.len(), 1);
            }
            assert_eq!(counted::<false>(&kernel, &mut cursor), (0, vec![]));

            let started = std::time::Instant::now();
            kernel
                .apply(
                    0,
                    2,
                    &[
                        set(2, PropId::Text, "Tagged content only"),
                        set(3, PropId::Text, "Untagged content only"),
                    ],
                )
                .unwrap();
            let within_budget = |reads, callbacks| reads <= 2 && callbacks == 0;
            let (reads, callbacks) = counted::<false>(&kernel, &mut cursor);
            assert_eq!(reads, 2);
            assert!(
                within_budget(reads, callbacks.len()),
                "{size} nodes: content-only commit called Swift"
            );
            let (seed_reads, seed_callbacks) = counted::<true>(&kernel, &mut seeded);
            assert_eq!((seed_reads, seed_callbacks.len()), (2, 2));
            assert!(
                !within_budget(seed_reads, seed_callbacks.len()),
                "the always-callback seed must exceed the bound"
            );
            eprintln!("{size} nodes: {reads} reads, {} callbacks in {:?}; seed refused at {seed_reads} reads and {} callbacks", callbacks.len(), started.elapsed(), seed_callbacks.len());

            kernel
                .apply(0, 3, &[set(2, PropId::TestId, "renamed-λ")])
                .unwrap();
            assert_eq!(
                counted::<false>(&kernel, &mut cursor),
                (1, vec![(2, Some("renamed-λ".into()))])
            );

            let before_abort = cursor.epoch;
            assert!(kernel
                .apply(
                    0,
                    4,
                    &[
                        set(2, PropId::TestId, "aborted"),
                        Op::SetChildren {
                            id: size + 1,
                            children: vec![2]
                        },
                    ]
                )
                .is_err());
            assert_eq!(counted::<false>(&kernel, &mut cursor), (0, vec![]));
            assert_eq!(cursor.epoch, before_abort);

            kernel.apply(0, 5, &[set(2, PropId::TestId, "")]).unwrap();
            assert_eq!(
                counted::<false>(&kernel, &mut cursor),
                (1, vec![(2, None)]),
                "an empty authored identifier clears the same node"
            );
            assert!(cursor.names.is_empty());
            kernel
                .apply(0, 6, &[set(2, PropId::TestId, "restored")])
                .unwrap();
            assert_eq!(
                counted::<false>(&kernel, &mut cursor),
                (1, vec![(2, Some("restored".into()))])
            );
            kernel
                .apply(
                    0,
                    7,
                    &[Op::ClearProp {
                        id: 2,
                        prop: PropId::TestId,
                    }],
                )
                .unwrap();
            assert_eq!(counted::<false>(&kernel, &mut cursor), (1, vec![(2, None)]));
            assert!(cursor.names.is_empty());
        }
    }
}
