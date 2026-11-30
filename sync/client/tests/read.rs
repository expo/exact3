use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::convert::Infallible;

use exact_sync_api::{Core, Limits, Rows, Start, Stored, ViewRow};
use exact_sync_client::{Confirmed, ConfirmedRow, ReferenceClient, notes, read};

const LIMITS: Limits = Limits {
    run: 8,
    kept: 64,
    rows: 3,
    gone: 8,
    pending: 64,
};
const MAX_ROWS_LIMITS: Limits = Limits {
    rows: 256,
    ..LIMITS
};
const KEYS: &[&[u8]] = &[b"A", b"a", b"a\0", b"aa", b"z", b"\xc3\xa9", b"\xc3\xaa"];

fn op(tag: u8, key: &[u8], content: Option<&[u8]>) -> Vec<u8> {
    notes::operation(tag, key, content).unwrap()
}

fn stored(confirmed: &[&[u8]], pending: Vec<Vec<u8>>) -> Stored {
    Stored {
        confirmed: confirmed
            .iter()
            .map(|&key| (key.to_vec(), notes::row(key, b"")))
            .collect(),
        pending: pending
            .into_iter()
            .enumerate()
            .map(|(n, operation)| (n as u64 + 1, operation))
            .collect(),
        ..Stored::default()
    }
}

fn shown(key: &[u8], title: &[u8], pending: bool) -> ViewRow {
    ViewRow {
        key: key.to_vec(),
        row: notes::row(title, b""),
        pending,
    }
}

fn slice(stored: &Stored, start: Start<'_>, limit: usize) -> Vec<ViewRow> {
    read(&stored.confirmed, &stored.pending, start, limit, LIMITS).unwrap()
}

#[test]
fn removal_inside_the_slice_leaves_room_for_a_following_row() {
    let stored = stored(&[b"a", b"b", b"c"], vec![op(2, b"b", None)]);
    assert_eq!(
        slice(&stored, Start::Low, 2),
        [shown(b"a", b"a", false), shown(b"c", b"c", false)]
    );
}

#[test]
fn several_removals_leave_room_for_the_rows_that_follow() {
    let two_removed = stored(
        &[b"a", b"b", b"c"],
        vec![op(2, b"a", None), op(2, b"b", None)],
    );
    assert_eq!(
        slice(&two_removed, Start::Low, 1),
        [shown(b"c", b"c", false)]
    );

    let three_removed = stored(
        &[b"a", b"b", b"c", b"d", b"e"],
        vec![op(2, b"a", None), op(2, b"b", None), op(2, b"c", None)],
    );
    assert_eq!(
        read(
            &three_removed.confirmed,
            &three_removed.pending,
            Start::Low,
            2,
            MAX_ROWS_LIMITS
        )
        .unwrap(),
        [shown(b"d", b"d", false), shown(b"e", b"e", false)]
    );
}

#[test]
fn a_full_page_includes_the_256th_row() {
    let stored = Stored {
        confirmed: confirmed(256),
        ..Stored::default()
    };
    for limit in [256, usize::MAX] {
        let rows = read(
            &stored.confirmed,
            &stored.pending,
            Start::Low,
            limit,
            MAX_ROWS_LIMITS,
        )
        .unwrap();
        assert_eq!(rows.len(), 256, "limit {limit}");
        assert_eq!(
            rows.last(),
            Some(&shown(b"255", b"t", false)),
            "limit {limit}"
        );
    }
}

#[test]
fn add_inside_the_slice_displaces_a_confirmed_row() {
    let stored = stored(&[b"a", b"c"], vec![op(0, b"b", Some(b"new"))]);
    assert_eq!(
        slice(&stored, Start::Low, 2),
        [shown(b"a", b"a", false), shown(b"b", b"new", true)]
    );
}

#[test]
fn an_add_before_the_start_leaves_the_slice_alone() {
    let stored = stored(&[b"b"], vec![op(0, b"a", Some(b"early"))]);
    assert_eq!(
        slice(&stored, Start::At(b"b"), 1),
        [shown(b"b", b"b", false)]
    );
}

#[test]
fn an_add_after_the_last_returned_row_leaves_the_slice_alone() {
    let stored = stored(&[b"b"], vec![op(0, b"c", Some(b"late"))]);
    assert_eq!(
        slice(&stored, Start::At(b"b"), 1),
        [shown(b"b", b"b", false)]
    );
}

#[test]
fn removing_and_adding_a_key_marks_only_a_different_image() {
    let stored = stored(
        &[b"a", b"b"],
        vec![
            op(2, b"a", None),
            op(0, b"a", Some(b"a")),
            op(2, b"b", None),
            op(0, b"b", Some(b"new")),
        ],
    );
    assert_eq!(
        slice(&stored, Start::Low, 3),
        [shown(b"a", b"a", false), shown(b"b", b"new", true)]
    );
}

struct Owning<'a>(&'a Rows);

impl Confirmed for Owning<'_> {
    type Error = Infallible;

    fn get(&self, key: &[u8]) -> Result<Option<Cow<'_, [u8]>>, Self::Error> {
        Ok(self.0.get(key).cloned().map(Cow::Owned))
    }

    fn rows(&self, start: Start<'_>, limit: usize) -> Result<Vec<ConfirmedRow<'_>>, Self::Error> {
        Ok(self
            .0
            .rows(start, limit)?
            .into_iter()
            .map(|(key, row)| (Cow::Owned(key.into_owned()), Cow::Owned(row.into_owned())))
            .collect())
    }

    fn count(&self) -> Result<usize, Self::Error> {
        Ok(self.0.len())
    }
}

#[test]
fn readding_against_owned_bytes_marks_only_a_different_image() {
    for (title, marked) in [(b"a".as_slice(), false), (b"new".as_slice(), true)] {
        let stored = stored(&[b"a"], vec![op(2, b"a", None), op(0, b"a", Some(title))]);
        assert_eq!(
            read(
                &Owning(&stored.confirmed),
                &stored.pending,
                Start::Low,
                1,
                LIMITS
            )
            .unwrap(),
            [shown(b"a", title, marked)],
            "title {title:?}"
        );
    }
}

#[test]
fn add_at_capacity_needs_an_earlier_remove() {
    let add = op(0, b"b", Some(b"new"));
    let full = stored(&[b"a", b"c", b"d"], vec![add.clone()]);
    let with_room = stored(&[b"a", b"c", b"d"], vec![op(2, b"a", None), add]);
    assert_eq!(slice(&full, Start::At(b"b"), 1), [shown(b"c", b"c", false)]);
    assert_eq!(
        slice(&with_room, Start::At(b"b"), 1),
        [shown(b"b", b"new", true)]
    );
}

#[test]
fn replacing_a_title_with_itself_does_not_mark_it_pending() {
    let stored = stored(&[b"a"], vec![op(1, b"a", Some(b"a"))]);
    assert_eq!(slice(&stored, Start::Low, 1), [shown(b"a", b"a", false)]);
}

#[test]
fn after_a_removed_key_keeps_the_following_prefix_extension() {
    let stored = stored(&[b"A", b"a", b"aa"], vec![op(2, b"a", None)]);
    assert_eq!(
        slice(&stored, Start::After(b"a"), 1),
        [shown(b"aa", b"aa", false)]
    );
}

#[test]
fn a_cut_uses_the_whole_key_including_its_zero_byte() {
    let stored = stored(&[b"a\0"], vec![]);
    assert!(slice(&stored, Start::After(b"a\0"), 1).is_empty());
    assert_eq!(
        slice(&stored, Start::At(b"a\0"), 1),
        [shown(b"a\0", b"a\0", false)]
    );
}

#[test]
fn a_malformed_pending_entry_leaves_the_following_add_visible() {
    let stored = stored(&[], vec![vec![0xff], op(0, b"a", Some(b"new"))]);
    let expected = [shown(b"a", b"new", true)];
    assert_eq!(ReferenceClient::window(&stored, LIMITS), expected);
    assert_eq!(slice(&stored, Start::Low, 1), expected);
}

#[test]
fn an_empty_key_reads_from_the_beginning() {
    let stored = stored(&[b"b"], vec![op(0, b"a", Some(b"new"))]);
    let expected = [shown(b"a", b"new", true), shown(b"b", b"b", false)];
    assert_eq!(slice(&stored, Start::At(b""), 2), expected);
    assert_eq!(slice(&stored, Start::After(b""), 2), expected);
}

#[test]
fn at_a_key_held_only_by_a_pending_add_includes_it() {
    let stored = stored(&[b"aa"], vec![op(0, b"a", Some(b"new"))]);
    assert_eq!(
        slice(&stored, Start::At(b"a"), 1),
        [shown(b"a", b"new", true)]
    );
}

#[test]
fn zero_limit_returns_no_rows() {
    let stored = stored(&[b"a"], vec![op(0, b"b", Some(b"new"))]);
    assert!(slice(&stored, Start::Low, 0).is_empty());
}

struct Generator(u64);

impl Generator {
    fn pick(&mut self, count: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % count as u64) as usize
    }

    fn state(&mut self, trial: usize) -> Stored {
        let long_title = [b't'; 65];
        let full_body = [b'b'; 256];
        let (mut stored, count) = if trial == 0 {
            let mut stored = stored(
                &[b"A", b"a", b"z"],
                vec![
                    op(0, b"a", Some(b"held")),
                    op(0, b"aa", Some(b"full")),
                    op(1, b"a", Some(&long_title)),
                    op(1, b"a", Some(b"a")),
                    op(3, b"A", Some(b"excess")),
                    op(3, b"A", Some(b"")),
                    op(1, b"aa", Some(b"absent")),
                    op(2, b"aa", None),
                    op(3, b"aa", Some(b"absent")),
                    op(2, b"z", None),
                    op(0, b"aa", Some(b"room")),
                ],
            );
            stored
                .confirmed
                .insert(b"A".to_vec(), notes::row(b"A", &full_body));
            (stored, 64)
        } else {
            let mut stored = Stored::default();
            let count = self.pick(usize::from(LIMITS.rows) + 1);
            for _ in 0..count {
                let key = KEYS[self.pick(KEYS.len())];
                let body: &[u8] = if self.pick(2) == 0 { b"" } else { &full_body };
                stored.confirmed.insert(key.to_vec(), notes::row(key, body));
            }
            (stored, self.pick(65))
        };
        for index in stored.pending.len()..count {
            let key = KEYS[self.pick(KEYS.len())];
            let tag = self.pick(4) as u8;
            let content: &[u8] = match self.pick(5) {
                0 => b"",
                1 => key,
                2 => &long_title,
                3 => &full_body,
                _ => b"new",
            };
            let operation = match self.pick(8) {
                0 => op(0xff, key, None),
                1 => {
                    let mut operation = op(tag, key, (tag != 2).then_some(content));
                    operation.push(0);
                    operation
                }
                2 => {
                    let mut operation = op(0, key, Some(b"x"));
                    *operation.last_mut().unwrap() = 0xff;
                    operation
                }
                _ => op(tag, key, (tag != 2).then_some(content)),
            };
            stored.pending.insert(index as u64 + 1, operation);
        }
        stored
    }
}

fn generated(trials: usize) {
    let mut generator = Generator(0x789a_bcd1_2345_6789);
    let starts = [Start::Low, Start::At(b""), Start::After(b"")]
        .into_iter()
        .chain(
            KEYS.iter()
                .flat_map(|&key| [Start::At(key), Start::After(key)]),
        );
    for trial in 0..trials {
        let stored = generator.state(trial);
        let window = ReferenceClient::window(&stored, LIMITS);
        for start in starts.clone() {
            for limit in [0, 1, 2, window.len(), window.len() + 1, usize::MAX] {
                let expected: Vec<_> = window
                    .iter()
                    .filter(|row| match start {
                        Start::Low => true,
                        Start::At(key) => row.key.as_slice() >= key,
                        Start::After(key) => row.key.as_slice() > key,
                    })
                    .take(limit)
                    .cloned()
                    .collect();
                assert_eq!(
                    slice(&stored, start, limit),
                    expected,
                    "trial {trial}, {start:?}, limit {limit}"
                );
                assert_eq!(
                    read(
                        &Owning(&stored.confirmed),
                        &stored.pending,
                        start,
                        limit,
                        LIMITS
                    )
                    .unwrap(),
                    expected,
                    "owned bytes in trial {trial}, {start:?}, limit {limit}"
                );
            }
        }
    }
}

#[test]
fn generated_reads_equal_the_whole_fold() {
    generated(32);
}

#[test]
#[ignore = "wider generated view coverage"]
fn hourly_generated_reads_equal_the_whole_fold() {
    generated(1024);
}

#[derive(Debug, Eq, PartialEq)]
enum Call {
    Get(Vec<u8>),
    Count,
    Rows(usize),
}

struct Counted<'a> {
    confirmed: &'a Rows,
    calls: RefCell<Vec<Call>>,
    fail_at: Option<usize>,
}

impl<'a> Counted<'a> {
    fn new(confirmed: &'a Rows, fail_at: Option<usize>) -> Self {
        Self {
            confirmed,
            calls: RefCell::default(),
            fail_at,
        }
    }

    fn call(&self, call: Call) -> Result<(), usize> {
        let mut calls = self.calls.borrow_mut();
        calls.push(call);
        let number = calls.len();
        if self.fail_at == Some(number) {
            return Err(number);
        }
        Ok(())
    }
}

impl Confirmed for Counted<'_> {
    type Error = usize;

    fn get(&self, key: &[u8]) -> Result<Option<Cow<'_, [u8]>>, Self::Error> {
        self.call(Call::Get(key.to_vec()))?;
        Ok(Confirmed::get(self.confirmed, key).unwrap())
    }

    fn rows(&self, start: Start<'_>, limit: usize) -> Result<Vec<ConfirmedRow<'_>>, Self::Error> {
        self.call(Call::Rows(limit))?;
        Ok(self.confirmed.rows(start, limit).unwrap())
    }

    fn count(&self) -> Result<usize, Self::Error> {
        self.call(Call::Count)?;
        Ok(self.confirmed.len())
    }
}

fn confirmed(count: usize) -> Rows {
    (0..count)
        .map(|n| (format!("{n:03}").into_bytes(), notes::row(b"t", b"")))
        .collect()
}

fn actions(add: bool) -> BTreeMap<u64, Vec<u8>> {
    let mut pending = BTreeMap::from([
        (1, op(2, b"000", None)),
        (2, op(1, b"003", Some(b"new"))),
        (3, op(3, b"003", Some(b"more"))),
        (6, op(2, b"000", None)),
    ]);
    if add {
        pending.insert(4, op(0, b"000", Some(b"again")));
        pending.insert(5, op(0, b"100", Some(b"late")));
    }
    pending
}

#[test]
fn confirmed_demands_are_bounded_independently_of_size() {
    for add in [false, true] {
        let pending = actions(add);
        for limit in [0, 1, 8, usize::MAX] {
            let demands = [8, 256].map(|size| {
                let confirmed = confirmed(size);
                let counted = Counted::new(&confirmed, None);
                read(&counted, &pending, Start::Low, limit, MAX_ROWS_LIMITS).unwrap();
                counted.calls.into_inner()
            });
            assert_eq!(demands[0], demands[1], "confirmed size changed the calls");
            let calls = &demands[0];
            if limit == 0 {
                assert!(calls.is_empty(), "zero limit made calls: {calls:?}");
                continue;
            }
            assert!(
                calls.iter().filter(|call| **call == Call::Count).count() <= usize::from(add),
                "unexpected count calls: {calls:?}"
            );
            let mut keys: std::collections::BTreeSet<&[u8]> =
                [b"000".as_slice(), b"003".as_slice()].into();
            if add {
                keys.insert(b"100");
            }
            for call in calls {
                if let Call::Get(key) = call {
                    assert!(
                        keys.remove(key.as_slice()),
                        "unexpected get for {key:?}: {calls:?}"
                    );
                }
            }
            let mut rows = calls.iter().filter_map(|call| match call {
                Call::Rows(limit) => Some(*limit),
                _ => None,
            });
            let asked = rows.next().unwrap_or(0);
            assert!(rows.next().is_none(), "more than one rows call: {calls:?}");
            assert!(
                asked <= limit.saturating_add(if add { 3 } else { 2 }),
                "requested {asked} with limit {limit}: {calls:?}"
            );
        }
    }

    let confirmed = confirmed(8);
    let long_title = [b't'; 65];
    for (description, operation, expected) in [
        (
            "add with an overlong title",
            op(0, b"missing", Some(&long_title)),
            vec![Call::Rows(1)],
        ),
        (
            "replace with an overlong title",
            op(1, b"003", Some(&long_title)),
            vec![Call::Rows(1)],
        ),
        (
            "append with empty text",
            op(3, b"003", Some(b"")),
            vec![Call::Rows(1)],
        ),
        (
            "add of a held key",
            op(0, b"003", Some(b"new")),
            vec![Call::Get(b"003".to_vec()), Call::Rows(2)],
        ),
    ] {
        let counted = Counted::new(&confirmed, None);
        let pending = BTreeMap::from([(1, operation)]);
        read(&counted, &pending, Start::Low, 1, MAX_ROWS_LIMITS).unwrap();
        assert_eq!(counted.calls.into_inner(), expected, "{description}");
    }
}

#[test]
fn any_confirmed_failure_is_the_whole_answer() {
    let confirmed = confirmed(8);
    let pending = actions(true);
    let counted = Counted::new(&confirmed, None);
    read(&counted, &pending, Start::Low, 2, LIMITS).unwrap();
    let calls = counted.calls.into_inner();
    assert!(calls.contains(&Call::Count));
    assert!(calls.contains(&Call::Get(b"000".to_vec())));
    assert!(calls.iter().any(|call| matches!(call, Call::Rows(_))));
    for n in 1..=calls.len() {
        let failing = Counted::new(&confirmed, Some(n));
        assert_eq!(
            read(&failing, &pending, Start::Low, 2, LIMITS),
            Err(n),
            "call {n}: {:?}",
            calls[n - 1]
        );
        assert_eq!(failing.calls.into_inner(), calls[..n]);
    }
}
