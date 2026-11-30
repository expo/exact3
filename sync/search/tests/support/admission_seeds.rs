use exact_sync_api::{
    Batch, Core, Edit, Handle, Installation, Intent, Limits, NotInstalled, NotSaved, Poll,
    RowChanges, Saved, Stored, ViewRow, Write, WrongPeer,
};
use exact_sync_client::ReferenceClient;
use exact_sync_search::{search::search, wire, world::Menu};

const OLD_STRICT_STAMP: u8 = 4;
const RELAXED_STAMP: u8 = 9;

struct Changed<const RULE: u8>;

impl<const RULE: u8> Core for Changed<RULE> {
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
        let (last, mut batch) =
            ReferenceClient::certify(stored, durable, incarnation, installation, limits)?;
        if let Some(batch) = &mut batch {
            if RULE == OLD_STRICT_STAMP && stored.head.is_some() {
                batch.head = None;
            }
            if RULE == 8 && stored.head.is_none() {
                batch.head = None;
                batch.pending.insert(1, Some(vec![0]));
            }
        }
        Ok((last, batch))
    }

    fn act(
        stored: &Stored,
        intent: &Intent,
        edits: &[Edit],
        limits: Limits,
    ) -> Result<(Batch, Saved), NotSaved> {
        let (mut batch, saved) = ReferenceClient::act(stored, intent, edits, limits)?;
        let head = batch.head.as_mut().unwrap();
        match RULE {
            2 if !edits.is_empty() => {
                batch.strict = false;
                head.strict_frontier = stored.head.as_ref().unwrap().strict_frontier;
            }
            3 => {
                batch.confirmed = RowChanges::Edit(vec![Edit {
                    key: b"stray".to_vec(),
                    value: Some(wire::encode_row(b"x", b"")),
                }]);
            }
            OLD_STRICT_STAMP => {
                head.strict_frontier = stored.head.as_ref().unwrap().strict_frontier
            }
            5 => {
                head.frontier = head.last_saved + 1;
                head.strict_frontier = head.frontier;
            }
            6 => batch
                .pending
                .extend((1..=u64::from(limits.pending) + 1).map(|n| (n, Some(vec![0])))),
            _ => {}
        }
        Ok((batch, saved))
    }

    fn dismiss(stored: &Stored, handle: Handle, edits: &[Edit]) -> Option<Batch> {
        let mut batch = ReferenceClient::dismiss(stored, handle, edits)?;
        if RULE == OLD_STRICT_STAMP {
            batch.head = None;
        }
        Some(batch)
    }

    fn install(stored: &Stored, reply: &[u8], limits: Limits) -> Result<Batch, NotInstalled> {
        let mut batch = ReferenceClient::install(stored, reply, limits)?;
        let head = batch.head.as_mut().unwrap();
        match RULE {
            1 if stored.position > 0 => {
                batch.position = Some((stored.position, stored.position - 1))
            }
            OLD_STRICT_STAMP => {
                head.strict_frontier = stored.head.as_ref().unwrap().strict_frontier
            }
            7 => {
                batch.confirmed = RowChanges::Replace(
                    (0..=limits.rows)
                        .map(|n| (n.to_be_bytes().to_vec(), wire::encode_row(b"x", b"")))
                        .collect(),
                )
            }
            RELAXED_STAMP if !batch.strict => head.strict_frontier = head.frontier,
            _ => {}
        }
        Ok(batch)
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

fn refused<const RULE: u8>(depth: usize) {
    let mut menu = Menu::lean();
    // Deliver the invalid batches through explicit calls so the failing call is in the replay.
    menu.progress = false;
    menu.new_other = false;
    let outcome = search::<Changed<RULE>>(&menu, depth, None);
    let hit = outcome
        .found
        .as_ref()
        .unwrap_or_else(|| panic!("the changed logic must be refused:\n{outcome}"));
    assert_eq!(hit.depth, depth, "{}", hit.replay);
    let rule = if RULE == RELAXED_STAMP { 4 } else { RULE };
    assert!(
        hit.refusal
            .detail
            .contains(&format!("inadmissible batch (rule {rule}:")),
        "{}",
        hit.replay
    );
    assert!(
        hit.refusal.detail.ends_with("port calls: 0"),
        "{}",
        hit.replay
    );
    println!("{}", hit.replay);
}

#[test]
fn rejects_install_that_sets_position_back() {
    refused::<1>(9);
}
#[test]
fn rejects_relaxed_device_edits() {
    refused::<2>(3);
}
#[test]
fn rejects_row_change_without_position() {
    refused::<3>(3);
}
#[test]
fn rejects_logic_that_relies_on_apply_stamping() {
    refused::<OLD_STRICT_STAMP>(6);
}
#[test]
fn rejects_relaxed_install_that_raises_strict_frontier() {
    refused::<RELAXED_STAMP>(6);
}
#[test]
fn rejects_frontier_past_last_saved() {
    refused::<5>(3);
}
#[test]
fn rejects_too_many_entries() {
    refused::<6>(3);
}
#[test]
fn rejects_too_many_rows() {
    refused::<7>(6);
}
#[test]
fn rejects_entry_in_headless_form() {
    refused::<8>(2);
}
