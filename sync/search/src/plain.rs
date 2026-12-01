//! An independent Notes core and the changed versions used to check the judge.

use crate::wire::{self, Reply, Request, Verdict};
use exact_sync_api::{
    Batch, Core, Edit, Handle, Head, Installation, Intent, Kept, Limits, NotInstalled, NotSaved,
    Poll, RowChanges, Saved, Stored, ViewRow, Write, WrongPeer,
};
use std::collections::BTreeMap;

/// The seeded wrong versions: number, the promise it is meant to break, what it changes.
pub const SEEDED: &[(u32, &str, &str)] = &[
    (1, "§3.3", "act saves in a relaxed batch, not a strict one"),
    (
        2,
        "NEW_KEY",
        "an add saves another key from the previous number",
    ),
    (
        3,
        "P3",
        "act tells the handle but its batch does not hold the action",
    ),
    (4, "P2", "certify() returns F, not L"),
    (5, "P3", "act drops its edits"),
    (6, "P3", "dismiss drops its edits"),
    (7, "P4", "poll answers settled for a pending number"),
    (
        8,
        "P4",
        "poll of another installation's handle is read as this one's",
    ),
    (9, "§3.3", "install keeps a refusal in a relaxed batch"),
    (
        10,
        "§3.3",
        "install retires a refused number without keeping it",
    ),
    (
        11,
        "P5",
        "install reads outcomes at or below F, keeping an older refusal again",
    ),
    (
        12,
        "P6",
        "window marks a row pending by operation, not by image",
    ),
    (13, "P6", "the fold ignores a pending removal"),
    (14, "P9", "install of a changes reply ignores removals"),
    (
        15,
        "P9",
        "a whole reply is merged into the rows instead of replacing them",
    ),
    (16, "P2", "dismiss saves in a relaxed batch"),
    (
        17,
        "P8",
        "install raises F to L, past numbers with no outcome",
    ),
    (18, "P9", "request() carries no operation"),
    (
        19,
        "§5.7",
        "request()'s acknowledged is the frontier at the last commit, relaxed included",
    ),
    (
        20,
        "P11",
        "install takes a reply at the owner's own position",
    ),
    (21, "P11", "install takes a stale response as changes"),
    (
        22,
        "P11",
        "install answers a stale response with copied store",
    ),
    (
        23,
        "P6",
        "first_view() shows the confirmed rows without the pending actions",
    ),
    (24, "P4", "writes() lists a kept refusal with reason 0"),
    (
        25,
        "P10",
        "open answers wrong peer for a store that holds a pending action",
    ),
    (
        26,
        "§3.1",
        "open gives an owner already certified when the store says its image is durable",
    ),
    (
        27,
        "P5",
        "dismiss's batch holds the edits but not the removal, which only the owner remembers",
    ),
    (28, "P11", "install takes a reply whose frontier is above L"),
    (
        29,
        "P11",
        "install takes a response for another installation",
    ),
    (
        30,
        "§3.1",
        "certify() commits nothing over any image it found, durable or not",
    ),
    (
        31,
        "P5",
        "install of a whole reply clears the kept refusals",
    ),
    (
        32,
        "P5",
        "dismiss removes every kept refusal, not only the one named",
    ),
    (
        33,
        "§5.7",
        "request()'s chain is the chain at F, not at the end of its run",
    ),
    (34, "P4", "poll of a number above L answers pending"),
    (35, "P9", "install of a whole reply keeps the old position"),
    (
        36,
        "P11",
        "install takes changes whose base is above its position",
    ),
    (37, "P11", "install takes a reply whose frontier is below F"),
    (
        38,
        "P11",
        "install does not compare the reply's chain with its own",
    ),
    (
        39,
        "P6",
        "the window folds the pending actions without the ROWS limit",
    ),
    (
        40,
        "P11",
        "install takes a reply whose acknowledged is above F",
    ),
    (
        41,
        "P11",
        "install takes a reply with no outcome for a number it passes",
    ),
    (
        42,
        "P11",
        "install takes changes that leave more than ROWS rows",
    ),
    (
        43,
        "P11",
        "the reader takes a response that repeats a key (the last image of it stands)",
    ),
    (
        44,
        "P11",
        "the reader takes outcomes that repeat a number or descend",
    ),
    (45, "P11", "install answers a gap nothing new"),
    (46, "P11", "install answers a gap not a reply"),
    (
        47,
        "P11",
        "install answers a frontier above L nothing new, not copied store",
    ),
    (
        48,
        "P11",
        "install reads neither row 4 nor the chain: it takes the other store's decisions",
    ),
    (49, "§5.7", "request()'s acknowledged is always 0"),
    (50, "§3.3", "act's limit is KEPT + 1, not PENDING"),
    (
        51,
        "P11",
        "install of a refusal packet commits a batch (the image as it was)",
    ),
    (
        52,
        "P11",
        "install answers a refusal wrong peer with wrong peer",
    ),
    (53, "§3.3", "certify() on a certified owner commits"),
    (
        54,
        "§3.3",
        "open checks the incarnation only of a store that holds an action",
    ),
    (55, "§3.3", "certify() on a certified owner returns F"),
    (60, "P11", "install checks incarnation before installation"),
    (
        61,
        "P11",
        "install checks for a copied store before incarnation",
    ),
    (62, "P9", "install reads an unknown reason as unreadable"),
    (
        63,
        "NEW_KEY",
        "an add saves under a derived key and returns the caller's key",
    ),
    (
        64,
        "P1",
        "an add saves a different title under the caller's key",
    ),
];

pub struct Plain<const BUG: u32>;

impl<const BUG: u32> Plain<BUG> {
    fn chain_at(stored: &Stored, head: &Head, number: u64) -> [u8; 32] {
        let count = number.min(head.last_saved).saturating_sub(head.frontier);
        stored
            .pending
            .values()
            .take(count as usize)
            .fold(head.frontier_chain, |chain, op| {
                wire::chain_next(&chain, op)
            })
    }
}

impl<const BUG: u32> Core for Plain<BUG> {
    fn open(stored: &Stored, incarnation: u64) -> Result<(), WrongPeer> {
        if let Some(head) = &stored.head {
            if (head.incarnation != incarnation && (BUG != 54 || head.last_saved > 0))
                || (BUG == 25 && head.last_saved > head.frontier)
            {
                return Err(WrongPeer);
            }
        }
        Ok(())
    }

    fn certify(
        stored: &Stored,
        durable: bool,
        incarnation: u64,
        installation: Installation,
        _limits: Limits,
    ) -> Result<(u64, Option<Batch>), WrongPeer> {
        let told = if BUG == 4 {
            stored.frontier()
        } else {
            stored.last_saved()
        };
        if stored.head.is_some() && ((durable && BUG != 59) || BUG == 30) {
            return Ok((told, None));
        }
        let head = if stored.head.is_some() {
            stored.head_for_strict_batch()
        } else {
            Some(Head {
                incarnation,
                installation,
                last_saved: 0,
                frontier: 0,
                strict_frontier: 0,
                frontier_chain: wire::chain0(&installation, incarnation),
            })
        };
        Ok((
            told,
            Some(Batch {
                head,
                strict: true,
                ..Batch::default()
            }),
        ))
    }

    fn act(
        stored: &Stored,
        intent: &Intent,
        edits: &[Edit],
        limits: Limits,
    ) -> Result<(Batch, Saved), NotSaved> {
        let head = stored.head.as_ref().expect("certified store has a head");
        let number = head.last_saved.checked_add(1).ok_or(NotSaved::Full)?;
        let mut key = None;
        let operation = match intent {
            Intent::Add { key: given, title } => {
                let chosen = match BUG {
                    2 => wire::note_key(&head.installation, head.last_saved),
                    63 => wire::note_key(&head.installation, number),
                    _ => given.clone(),
                };
                let operation = wire::encode_op(0, &chosen, Some(title));
                let operation = if BUG == 64 && operation.is_some() {
                    let other_title: &[u8] = if title.is_empty() { b"t" } else { b"" };
                    wire::encode_op(0, &chosen, Some(other_title))
                } else {
                    operation
                };
                key = Some(if BUG == 63 { given.clone() } else { chosen });
                operation
            }
            Intent::Replace { key, title } => wire::encode_op(1, key, Some(title)),
            Intent::Remove { key } => wire::encode_op(2, key, None),
            Intent::Append { key, text } if BUG == 56 => {
                wire::encode_op(3, String::from_utf8_lossy(key).as_bytes(), Some(text))
            }
            Intent::Append { key, text } => wire::encode_op(3, key, Some(text)),
        }
        .ok_or(NotSaved::NotAnOperation)?;
        let full = if BUG == 50 {
            usize::from(limits.kept) + 1
        } else {
            usize::from(limits.pending)
        };
        if stored.pending.len() + stored.kept.len() >= full {
            return Err(NotSaved::Full);
        }
        let mut batch = Batch {
            strict: BUG != 1,
            ..Batch::default()
        };
        if BUG != 3 {
            batch.head = Some(Head {
                last_saved: number,
                strict_frontier: if batch.strict {
                    head.frontier
                } else {
                    head.strict_frontier
                },
                ..head.clone()
            });
            batch.pending.insert(number, Some(operation));
        }
        if BUG != 5 {
            batch.device_only = edits.to_vec();
        }
        Ok((
            batch,
            (
                Handle {
                    installation: head.installation,
                    number,
                },
                key,
            ),
        ))
    }

    fn poll(stored: &Stored, handle: Handle) -> Poll {
        let head = stored.head.as_ref().expect("certified store has a head");
        let n = handle.number;
        if handle.installation != head.installation && BUG != 8 {
            Poll::NotThisStores
        } else if (BUG == 34 && n > head.last_saved)
            || (BUG == 57 && n > head.last_saved.saturating_add(2))
        {
            Poll::Pending
        } else if n == 0 || n > head.last_saved {
            Poll::NotSaved
        } else if n > head.frontier {
            if BUG == 7 {
                Poll::Settled
            } else {
                Poll::Pending
            }
        } else if let Some(kept) = stored.kept.get(&n) {
            Poll::Refused(kept.reason)
        } else {
            Poll::Settled
        }
    }

    fn writes(stored: &Stored) -> Vec<Write> {
        let installation = stored
            .head
            .as_ref()
            .expect("certified store has a head")
            .installation;
        stored
            .kept
            .iter()
            .map(|(&number, kept)| {
                (
                    number,
                    Some(if BUG == 24 { 0 } else { kept.reason }),
                    &kept.operation,
                )
            })
            .chain(
                stored
                    .pending
                    .iter()
                    .map(|(&number, op)| (number, None, op)),
            )
            .map(|(number, refused, op)| Write {
                handle: Handle {
                    installation,
                    number,
                },
                refused,
                operation: op.clone(),
            })
            .collect()
    }

    fn dismiss(stored: &Stored, handle: Handle, edits: &[Edit]) -> Option<Batch> {
        let head = stored.head.as_ref().expect("certified store has a head");
        if handle.installation != head.installation || !stored.kept.contains_key(&handle.number) {
            return None;
        }
        let mut batch = Batch {
            strict: BUG != 16,
            head: (BUG != 16)
                .then(|| stored.head_for_strict_batch())
                .flatten(),
            ..Batch::default()
        };
        batch.kept.insert(handle.number, None);
        if BUG == 32 {
            batch
                .kept
                .extend(stored.kept.keys().map(|&number| (number, None)));
        }
        if BUG != 6 {
            batch.device_only = edits.to_vec();
        }
        Some(batch)
    }

    fn window(stored: &Stored, limits: Limits) -> Vec<ViewRow> {
        let rows = if BUG == 39 { u16::MAX } else { limits.rows };
        let folded = if BUG == 13 {
            let mut folded = stored.confirmed.clone();
            for op in stored.pending.values() {
                if let wire::Applied::Changed(k, Some(v)) = wire::apply(&folded, op, rows) {
                    folded.insert(k, v);
                }
            }
            folded
        } else {
            wire::fold(
                &stored.confirmed,
                stored.pending.values().map(Vec::as_slice),
                rows,
            )
        };
        let mut view = wire::view(&stored.confirmed, &folded);
        if BUG == 12 {
            for row in &mut view {
                row.pending = stored
                    .pending
                    .values()
                    .any(|op| wire::decode_op(op).is_some_and(|(_, key, _)| key == row.key));
            }
        }
        if BUG == 58 && stored.pending.is_empty() {
            view.extend(view.last().cloned());
        }
        view
    }

    fn request(stored: &Stored, limits: Limits) -> Vec<u8> {
        let head = stored.head.as_ref().expect("certified store has a head");
        let run = if BUG == 18 {
            0
        } else {
            usize::from(limits.run)
        };
        let ops: Vec<_> = stored.pending.values().take(run).cloned().collect();
        let chain = if BUG == 33 {
            head.frontier_chain
        } else {
            Self::chain_at(stored, head, head.frontier + ops.len() as u64)
        };
        let acknowledged = match BUG {
            19 => head.frontier,
            49 => 0,
            _ => head.strict_frontier,
        };
        wire::encode_request(&Request {
            incarnation: head.incarnation,
            installation: head.installation,
            base: stored.position,
            acknowledged,
            first: head.frontier + 1,
            chain,
            ops,
        })
    }

    fn install(stored: &Stored, bytes: &[u8], limits: Limits) -> Result<Batch, NotInstalled> {
        use NotInstalled::*;
        let head = stored.head.as_ref().expect("certified store has a head");
        let r =
            match wire::decode_reply_ordered(bytes, limits.rows, limits.kept, BUG != 43, BUG != 44)
            {
                Reply::Refusal(_) if BUG == 51 => return Ok(Batch::default()),
                Reply::Refusal(2) if BUG == 52 => return Err(WrongPeer),
                Reply::Refusal(reason) => return Err(RefusedByServer(reason)),
                Reply::Unreadable => return Err(NotAReply),
                Reply::Response(response) => response,
            };
        if BUG == 62
            && r.outcomes.iter().any(|&(_, verdict)| {
                matches!(verdict, Verdict::Refused(reason) if !matches!(reason, 1..=4 | 6..=7))
            })
        {
            return Err(NotAReply);
        }
        if BUG == 60 && r.incarnation != head.incarnation {
            return Err(WrongPeer);
        }
        if r.installation != head.installation && BUG != 29 {
            return Err(NotAReply);
        }
        if BUG != 61 && r.incarnation != head.incarnation {
            return Err(WrongPeer);
        }
        if r.kind == wire::GAP && (BUG == 45 || BUG == 46) {
            return Err(if BUG == 45 { NothingNew } else { NotAReply });
        }
        if BUG == 47 && r.frontier > head.last_saved {
            return Err(NothingNew);
        }
        if BUG != 48
            && (r.kind == wire::GAP
                || r.kind == wire::MISMATCH
                || (r.frontier > head.last_saved && BUG != 28)
                || (r.acknowledged > head.frontier && BUG != 40))
        {
            return Err(CopiedStore);
        }
        if BUG == 61 && r.incarnation != head.incarnation {
            return Err(WrongPeer);
        }
        if r.kind == wire::STALE && BUG != 21 {
            return Err(if BUG == 22 { CopiedStore } else { NothingNew });
        }
        if r.position < stored.position || (r.position == stored.position && BUG != 20) {
            return Err(NothingNew);
        }
        if (r.kind == wire::CHANGES && r.base > stored.position && BUG != 36)
            || (r.frontier < head.frontier && BUG != 37)
            || (r.chain != Self::chain_at(stored, head, r.frontier) && BUG != 38 && BUG != 48)
        {
            return Err(NotAReply);
        }
        let outcomes: BTreeMap<_, _> = r.outcomes.into_iter().collect();
        if BUG != 41 && (head.frontier + 1..=r.frontier).any(|n| !outcomes.contains_key(&n)) {
            return Err(NotAReply);
        }
        let mut batch = Batch::default();
        if BUG == 31 && r.kind == wire::WHOLE {
            batch
                .kept
                .extend(stored.kept.keys().map(|&number| (number, None)));
        }
        let first = if BUG == 11 { 1 } else { head.frontier + 1 };
        let mut keeps = false;
        for (&number, &verdict) in outcomes
            .range(first..)
            .take_while(|(n, _)| **n <= r.frontier)
        {
            if let Verdict::Refused(reason) = verdict {
                if BUG == 10 || (number <= head.frontier && stored.kept.contains_key(&number)) {
                    continue;
                }
                let operation = stored.pending.get(&number).cloned().unwrap_or_default();
                batch.kept.insert(number, Some(Kept { reason, operation }));
                keeps = true;
            }
        }
        let frontier = if BUG == 17 {
            head.last_saved.max(r.frontier)
        } else {
            r.frontier
        };
        batch.pending.extend(
            stored
                .pending
                .range(..=frontier)
                .map(|(&number, _)| (number, None)),
        );
        batch.strict = keeps && BUG != 9;
        batch.head = Some(Head {
            frontier,
            strict_frontier: if batch.strict {
                frontier
            } else {
                head.strict_frontier
            },
            frontier_chain: Self::chain_at(stored, head, frontier),
            ..head.clone()
        });
        let position = if BUG == 35 && r.kind == wire::WHOLE {
            stored.position
        } else {
            r.position
        };
        batch.position = Some((stored.position, position));
        batch.confirmed = if r.kind == wire::WHOLE && BUG != 15 {
            RowChanges::Replace(
                r.images
                    .into_iter()
                    .filter_map(|(key, row)| row.map(|row| (key, row)))
                    .collect(),
            )
        } else {
            let mut count = stored.confirmed.len();
            let mut edits = Vec::new();
            for (key, value) in r.images.into_iter().collect::<BTreeMap<_, _>>() {
                if value.is_none() && BUG == 14 {
                    continue;
                }
                count += usize::from(value.is_some());
                count -= usize::from(stored.confirmed.contains_key(&key));
                edits.push(Edit { key, value });
            }
            if r.kind == wire::CHANGES && BUG != 42 && count > usize::from(limits.rows) {
                return Err(NotAReply);
            }
            RowChanges::Edit(edits)
        };
        Ok(batch)
    }
}
