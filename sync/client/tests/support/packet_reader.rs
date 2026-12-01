use exact_sync_api::{CallError, NotInstalled, Poll};

use super::support::{LIMITS, Response, Store, handle, operation, remove, view};

#[test]
fn packet_reader_requires_complete_bounded_ordered_fields() {
    let mut store = Store::new(LIMITS);
    let op = operation(2, b"a", None);
    store.save(remove(b"a"));
    let response = Response {
        images: &[(b"b", Some((b"title", b"body")))],
        outcomes: &[(1, Some(2))],
        ..Response::at(2, &[&op])
    };
    let good = response.packet();
    let mut rejects = |bytes: &[u8]| {
        assert_eq!(
            store.owner.install(bytes),
            Err(CallError::Refused(NotInstalled::NotAReply))
        );
    };

    for end in 0..good.len() {
        rejects(&good[..end]);
    }
    for malformed in [&[1][..], &[3][..], &[3, 0], &[3, 6], &[3, 1, 0], &[4]] {
        rejects(malformed);
    }
    let mut extra = good.clone();
    extra.push(17);
    rejects(&extra);
    for (index, value) in [
        (90, 255),  // image count
        (92, 255),  // key length
        (94, 255),  // key UTF-8
        (95, 2),    // image presence
        (97, 65),   // title length
        (98, 255),  // title UTF-8
        (103, 2),   // body length high byte
        (105, 255), // body UTF-8
        (109, 255), // outcome count
    ] {
        let mut malformed = good.clone();
        malformed[index] = value;
        rejects(&malformed);
    }
    for verdict in [0, 3] {
        let mut malformed = Response {
            outcomes: &[(1, None)],
            ..response
        }
        .packet();
        *malformed.last_mut().unwrap() = verdict;
        rejects(&malformed);
    }
    let oversized_key = [b'k'; 129];
    let oversized_title = [b't'; 65];
    let oversized_body = [b'b'; 257];
    for images in [
        &[(b"".as_slice(), None)][..],
        &[(oversized_key.as_slice(), None)],
        &[(b"z".as_slice(), None), (b"a".as_slice(), None)],
        &[(b"a".as_slice(), None), (b"a".as_slice(), None)],
        &[
            (b"a".as_slice(), None),
            (b"b".as_slice(), None),
            (b"c".as_slice(), None),
        ],
        &[(
            b"a".as_slice(),
            Some((oversized_title.as_slice(), b"".as_slice())),
        )],
        &[(
            b"a".as_slice(),
            Some((b"".as_slice(), oversized_body.as_slice())),
        )],
    ] {
        rejects(&Response { images, ..response }.packet());
    }
    let too_many: Vec<_> = (0..=u64::from(LIMITS.kept))
        .map(|number| (number, None))
        .collect();
    for outcomes in [
        &[(1, None), (0, None)][..],
        &[(1, None), (1, None)],
        &too_many,
    ] {
        rejects(
            &Response {
                outcomes,
                ..response
            }
            .packet(),
        );
    }
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Pending));
    store.install(&good, true);
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Refused(2)));
    assert_eq!(
        store.owner.window().unwrap(),
        [view(b"b", b"title", b"body", false)]
    );
}
