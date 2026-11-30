use std::collections::BTreeMap;

use exact_sync_api::{
    decode_head, decode_kept, decode_pending, encode_head, encode_kept, encode_pending, Batch,
    CallError, Commit, Core, Edit, Fork, Handle, Head, Inadmissible, Installation, Intent, Kept,
    Limits, NotInstalled, NotSaved, Owner, Poll, Port, RowChanges, Rows, Saved, Stored, ViewRow,
    Write, WrongPeer,
};
use exact_sync_client::ReferenceClient;
use exact_sync_search::store::{Fate, ModelPort, StoreFailure, FATES};

const LIMITS: Limits = Limits {
    rows: 4,
    pending: 8,
    kept: 8,
    ..exact_sync_search::world::LIMITS
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Records {
    head: Option<Vec<u8>>,
    pending: BTreeMap<u64, Vec<u8>>,
    kept: BTreeMap<u64, Vec<u8>>,
    confirmed: Rows,
    position: [u8; 8],
    device_only: Rows,
}

impl Records {
    fn write(&mut self, batch: &Batch) {
        if let Some(head) = &batch.head {
            self.head = Some(encode_head(head));
        }
        for (&number, value) in &batch.pending {
            write(
                &mut self.pending,
                number,
                value.as_deref().map(encode_pending),
            );
        }
        for (&number, value) in &batch.kept {
            write(&mut self.kept, number, value.as_ref().map(encode_kept));
        }
        match &batch.confirmed {
            RowChanges::Replace(rows) => self.confirmed = rows.clone(),
            RowChanges::Edit(edits) => write_edits(&mut self.confirmed, edits),
        }
        if let Some((_, next)) = batch.position {
            self.position = next.to_be_bytes();
        }
        write_edits(&mut self.device_only, &batch.device_only);
    }

    fn read(&self) -> Stored {
        Stored {
            head: self
                .head
                .as_deref()
                .map(|bytes| decode_head(bytes).unwrap()),
            pending: self
                .pending
                .iter()
                .map(|(&n, b)| (n, decode_pending(b).unwrap()))
                .collect(),
            kept: self
                .kept
                .iter()
                .map(|(&n, b)| (n, decode_kept(b).unwrap()))
                .collect(),
            confirmed: self.confirmed.clone(),
            position: u64::from_be_bytes(self.position),
        }
    }
}

fn write<K: Ord>(records: &mut BTreeMap<K, Vec<u8>>, key: K, value: Option<Vec<u8>>) {
    if let Some(bytes) = value {
        records.insert(key, bytes);
    } else {
        records.remove(&key);
    }
}

fn write_edits(rows: &mut Rows, edits: &[Edit]) {
    for edit in edits {
        write(rows, edit.key.clone(), edit.value.clone());
    }
}

#[derive(Clone, Debug)]
struct RecordedPort {
    model: ModelPort,
    records: Records,
}

impl Port for RecordedPort {
    type Error = StoreFailure;

    fn load(&mut self) -> Result<(Stored, bool), Self::Error> {
        let (model, durable) = self.model.load()?;
        let read = self.records.read();
        assert_eq!(read, model);
        Ok((read, durable))
    }

    fn commit(&mut self, batch: &Batch) -> Commit<Self::Error> {
        let answer = self.model.commit(batch);
        if answer == Commit::Applied {
            self.records.write(batch);
        }
        answer
    }
}

impl Fork for RecordedPort {
    fn fork(&self) -> Self {
        Self {
            model: self.model.fork(),
            records: self.records.clone(),
        }
    }
}

struct Generated;

impl Core for Generated {
    fn open(stored: &Stored, incarnation: u64) -> Result<(), WrongPeer> {
        ReferenceClient::open(stored, incarnation)
    }

    fn certify(
        stored: &Stored,
        durable: bool,
        incarnation: u64,
        installation: Installation,
        limits: Limits,
    ) -> Result<(u64, Option<Batch>), WrongPeer> {
        ReferenceClient::certify(stored, durable, incarnation, installation, limits)
    }

    fn install(stored: &Stored, input: &[u8], _: Limits) -> Result<Batch, NotInstalled> {
        let &[mode, key, value, flags] = input else {
            return Err(NotInstalled::NotAReply);
        };
        Ok(proposal(stored, mode, key, value, flags))
    }

    fn act(
        stored: &Stored,
        intent: &Intent,
        edits: &[Edit],
        limits: Limits,
    ) -> Result<(Batch, Saved), NotSaved> {
        ReferenceClient::act(stored, intent, edits, limits)
    }
    fn dismiss(stored: &Stored, handle: Handle, edits: &[Edit]) -> Option<Batch> {
        ReferenceClient::dismiss(stored, handle, edits)
    }
    fn poll(stored: &Stored, handle: Handle) -> Poll {
        ReferenceClient::poll(stored, handle)
    }
    fn writes(stored: &Stored) -> Vec<Write> {
        ReferenceClient::writes(stored)
    }
    fn window(stored: &Stored, limits: Limits) -> Vec<ViewRow> {
        ReferenceClient::window(stored, limits)
    }
    fn request(stored: &Stored, limits: Limits) -> Vec<u8> {
        ReferenceClient::request(stored, limits)
    }
}

fn proposal(stored: &Stored, mode: u8, key: u8, value: u8, flags: u8) -> Batch {
    let head = stored.head.as_ref().unwrap();
    let next = Some((stored.position, stored.position + 1 + u64::from(flags % 3)));
    let image = vec![value; 1 + usize::from(flags % 9)];
    let row_key = vec![key % 4];
    let row = |key, value| Edit { key, value };
    let mut batch = Batch::default();
    match mode {
        0 => {
            batch.head = Some(Head {
                frontier: head.frontier + 1,
                last_saved: head.last_saved.max(head.frontier + 1),
                frontier_chain: [value; 32],
                ..head.clone()
            });
            batch.position = next;
            batch.confirmed = RowChanges::Edit(vec![
                row(row_key.clone(), Some(vec![!value])),
                row(vec![(key % 4 + 1) % 4], Some(vec![value])),
                row(row_key, (flags & 1 == 0).then_some(image)),
            ]);
        }
        1 => batch.strict = true,
        2 => {
            batch.strict = true;
            batch.head = stored.head_for_strict_batch();
        }
        3 => {
            batch.position = next;
            batch.confirmed =
                RowChanges::Replace((0..flags % 5).map(|n| (vec![n], image.clone())).collect());
        }
        4 => {
            batch
                .pending
                .insert(u64::from(key % 4), Some(image.clone()));
            batch.kept.insert(
                u64::from(value % 4),
                Some(Kept {
                    reason: flags,
                    operation: image,
                }),
            );
        }
        5 => {
            let original = stored.confirmed.get(&row_key).cloned();
            batch.confirmed = if flags % 3 == 0 {
                RowChanges::Replace(stored.confirmed.clone())
            } else {
                RowChanges::Edit(vec![
                    row(row_key.clone(), Some(image)),
                    row(row_key, original),
                ])
            };
        }
        6 => {
            batch.strict = true;
            batch.device_only = vec![
                row(row_key.clone(), Some(vec![!value])),
                row(row_key, (flags & 1 == 0).then_some(image)),
            ];
        }
        7 => {
            batch.pending.insert(u64::from(flags % 4), None);
            batch.kept.insert(u64::from(key % 4), None);
        }
        8 => {}
        9 => {
            batch.position = Some(if flags & 1 == 0 {
                (stored.position + 1, stored.position + 2)
            } else {
                (stored.position, stored.position - 1)
            });
        }
        10 => batch.device_only = vec![row(row_key, Some(image))],
        11 => batch.confirmed = RowChanges::Edit(vec![row(vec![4], Some(image))]),
        12 => {
            batch.head = Some(Head {
                strict_frontier: head.frontier + 1,
                frontier: head.frontier + 1,
                last_saved: head.last_saved.max(head.frontier + 1),
                ..head.clone()
            });
        }
        13 => {
            batch.head = Some(Head {
                frontier: head.last_saved + 1,
                ..head.clone()
            })
        }
        14 => {
            batch
                .pending
                .extend((0..=u64::from(LIMITS.pending)).map(|n| (n, Some(image.clone()))));
        }
        15 => {
            batch.position = next;
            batch.confirmed = RowChanges::Replace(
                (0..=LIMITS.rows as u8)
                    .map(|n| (vec![n], image.clone()))
                    .collect(),
            );
        }
        _ => unreachable!("generated batch mode"),
    }
    batch
}

fn refuses_without_writing(port: &mut RecordedPort, batch: &Batch, fate: Fate, rule: Inadmissible) {
    let before = port.model.contents().clone();
    let durable = port.model.durable();
    let cut_points = port.model.cut_points();
    let records = port.records.clone();
    port.model.choose_fate(fate);
    assert_eq!(
        port.commit(batch),
        Commit::Failed(StoreFailure::InvalidBatch(rule))
    );
    assert_eq!(port.model.contents(), &before);
    assert_eq!(port.model.durable(), durable);
    assert_eq!(port.model.cut_points(), cut_points);
    assert_eq!(port.records, records);
}

#[test]
fn generated_admitted_history_reloads_as_the_owners_form() {
    let expected_rule = [0, 4, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7];
    let mut counts = [0; 9];
    for seed in 1..=16u32 {
        let mut state = seed;
        let mut port = RecordedPort {
            model: ModelPort::new(LIMITS, 64),
            records: Records::default(),
        };
        let no_head = if seed % 2 == 0 {
            Batch {
                pending: [(u64::from(seed), Some(vec![seed as u8]))].into(),
                ..Batch::default()
            }
        } else {
            Batch {
                position: Some((0, u64::from(seed))),
                ..Batch::default()
            }
        };
        let error = port.records.read().admit(&no_head, LIMITS).unwrap_err();
        assert_eq!(error.rule(), 8);
        refuses_without_writing(&mut port, &no_head, FATES[seed as usize % 4], error);
        counts[8] += 1;

        let mut owner = Owner::<Generated, _>::open(port, 1, [seed as u8; 16], LIMITS).unwrap();
        assert_eq!(owner.certify(), Ok(0));
        for step in 0..256 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let [_, key, value, flags] = state.to_be_bytes();
            let mode = step % 16;
            let before = owner.identity();
            let mut port = owner.fork().into_port();
            let stored = port.records.read();
            let batch = proposal(&stored, mode as u8, key, value, flags);
            let admitted = stored.admit(&batch, LIMITS);
            let rule = admitted.err().map_or(0, Inadmissible::rule);
            assert_eq!(
                rule, expected_rule[mode],
                "seed {seed}, step {step}: {batch:?}"
            );
            counts[usize::from(rule)] += 1;
            let input = [mode as u8, key, value, flags];
            if let Err(error) = admitted {
                // Even a different scheduled fate cannot make an inadmissible batch commit.
                refuses_without_writing(&mut port, &batch, FATES[usize::from(flags) % 4], error);
                assert_eq!(owner.install(&input), Err(CallError::InvalidBatch(error)));
                assert_eq!(owner.identity(), before);
            } else {
                let image = port.records.clone();
                port.model.choose_fate(Fate::Failed);
                assert_eq!(port.commit(&batch), Commit::Failed(StoreFailure::Injected));
                assert_eq!(port.records, image);
                assert_eq!(&port.model.contents().stored, &stored);
                assert_eq!(owner.install(&input), Ok(()));
            }
            let mut port = owner.fork().into_port();
            let (loaded, _) = port.load().unwrap();
            assert_eq!(ReferenceClient::writes(&loaded), owner.writes().unwrap());
            assert_eq!(
                ReferenceClient::window(&loaded, LIMITS),
                owner.window().unwrap()
            );
            assert_eq!(
                ReferenceClient::request(&loaded, LIMITS),
                owner.request().unwrap()
            );
            assert_eq!(owner.certify(), Ok(loaded.last_saved()));
            assert_eq!(port.records.device_only, port.model.contents().device_only);
        }
    }
    println!(
        "generated proposals: {} admitted; refused by rules 1–8: {:?}",
        counts[0],
        &counts[1..]
    );
    for (rule, (count, floor)) in counts
        .into_iter()
        .zip([2048, 256, 256, 256, 512, 256, 256, 256, 16])
        .enumerate()
    {
        assert!(
            count >= floor,
            "rule {rule}: {count} below {floor} (rule 0 means admitted)"
        );
    }
}
