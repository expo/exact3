use exact_sync_api::{Poll, Write};

use super::support::{LIMITS, Response, Store, add_with_key, handle, operation, view};

#[test]
fn duplicate_add_is_saved_and_kept_as_exists() {
    let key = b"a1";
    let first = operation(0, key, Some(b"first"));
    let second = operation(0, key, Some(b"second"));
    let images = [(key.as_slice(), Some((b"first".as_slice(), b"".as_slice())))];
    for confirm_first in [false, true] {
        let mut store = Store::new(LIMITS);
        assert_eq!(store.save(add_with_key(key, b"first")), handle(1));
        if confirm_first {
            store.install(
                &Response {
                    images: &[(key, Some((b"first", b"")))],
                    outcomes: &[(1, None)],
                    ..Response::at(1, &[&first])
                }
                .packet(),
                false,
            );
        }

        assert_eq!(store.save(add_with_key(key, b"second")), handle(2));
        assert_eq!(store.owner.poll(handle(2)), Ok(Poll::Pending));
        assert_eq!(
            store.owner.window().unwrap(),
            [view(key, b"first", b"", !confirm_first)]
        );
        assert_eq!(
            store.writes().last().unwrap(),
            &Write {
                handle: handle(2),
                refused: None,
                operation: second.clone(),
            }
        );

        let mut reply = Response::at(2, &[&first, &second]);
        if confirm_first {
            reply.base = 1;
            reply.outcomes = &[(2, Some(3))];
        } else {
            reply.images = &images;
            reply.outcomes = &[(1, None), (2, Some(3))];
        }
        store.install(&reply.packet(), true);
        assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Settled));
        assert_eq!(store.owner.poll(handle(2)), Ok(Poll::Refused(3)));
        assert_eq!(
            store.owner.window().unwrap(),
            [view(key, b"first", b"", false)]
        );
        assert_eq!(
            store.writes(),
            [Write {
                handle: handle(2),
                refused: Some(3),
                operation: second.clone(),
            }]
        );
    }
}
