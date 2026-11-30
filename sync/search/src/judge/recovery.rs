use super::*;

pub(super) const CUT_FLOOR: &str =
    "P8: A power cut takes the store no earlier than the last strict commit that returned.";
pub(super) const CUT_PREFIX: &str =
    "P3: A power cut keeps a leading part of the batches, with each batch whole.";
pub(super) const LOAD_IMAGE: &str =
    "§3.3: The load record agrees with the last saved number, frontier and position of the stored form.";

pub(crate) fn judge_load(
    load: crate::store::Load,
    stored: &Stored,
    ledger: &ledger::Ledger,
) -> Judged {
    let floor = ledger.floor();
    require!(
        load.last >= floor.last && load.frontier >= floor.frontier && load.position >= floor.position,
        CUT_FLOOR,
        "load returned L = {}, F = {}, position {}; strict returned floor is L = {}, F = {}, position {}",
        load.last, load.frontier, load.position, floor.last, floor.frontier, floor.position
    );
    let (last, frontier, position) = (stored.last_saved(), stored.frontier(), stored.position);
    require!(
        (load.last, load.frontier, load.position) == (last, frontier, position),
        LOAD_IMAGE,
        "load returned L = {}, F = {}, position {}; the stored form holds L = {last}, F = {frontier}, position {position}",
        load.last, load.frontier, load.position
    );
    Ok(())
}

pub(crate) fn judge_cut(facts: &Facts, contents: &Contents, ledger: &ledger::Ledger) -> Judged {
    let expected = ledger.current();
    judge_records(facts, contents, expected)?;
    let stored = &contents.stored;
    let floor = ledger.floor();
    require!(
        stored.last_saved() >= floor.last
            && stored.frontier() >= floor.frontier
            && stored.position >= floor.position,
        CUT_FLOOR,
        "power cut kept L = {}, F = {}, position {}; strict returned floor is L = {}, F = {}, position {}",
        stored.last_saved(), stored.frontier(), stored.position, floor.last, floor.frontier, floor.position
    );
    require!(
        stored.frontier() == expected.frontier
            && stored.position == expected.position
            && stored.confirmed == expected.confirmed,
        CUT_PREFIX,
        "power cut kept F = {}, position {}, rows {:?}; the selected prefix gives F = {}, position {}, rows {:?}",
        stored.frontier(), stored.position, show_rows(&stored.confirmed),
        expected.frontier, expected.position, show_rows(&expected.confirmed)
    );
    Ok(())
}

/// What `certify()` returning *L* must say: the store's *L* (P2), at least every saved
/// number (P1), and the answer to an *unknown* `act` (P2).
pub fn judge_certified(facts: &Facts, image: &Fields, sum: &Summary, told: u64) -> Judged {
    require!(
        told == image.last,
        P2_ACT,
        "certify returned L = {told}; the store holds L = {}",
        image.last
    );
    require!(
        image.last == sum.last,
        P3,
        "the store holds L = {} but its batches hold {} actions",
        image.last,
        sum.last
    );
    if let Some(&n) = facts.saved.iter().next_back() {
        require!(
            told >= n,
            P1,
            "certify returned L = {told} after act returned saved {n}"
        );
    }
    if let Some(n) = facts.unknown_act {
        let in_store = sum.last >= n;
        require!((n <= told) == in_store, P2_ACT, "act returned unknown {n}; certify returned L = {told}, and the batch is {}in the store", if in_store { "" } else { "not " });
    }
    Ok(())
}

/// `dismiss`. `before`/`sum` as for `act`.
/// Judge the applied records against the intent and server histories, even when the
/// owner no longer has authority to answer reads.
pub fn judge_records(facts: &Facts, contents: &Contents, sum: &Summary) -> Judged {
    require!(
        contents.device_only == sum.device_only,
        P3,
        "device-only records differ from the ordered edits of the batches held by the store"
    );
    let stored = &contents.stored;
    let (last, frontier) = (stored.last_saved(), stored.frontier());
    require!(
        last == sum.last && frontier <= last,
        P3,
        "store has L = {last}, F = {frontier}; its batches saved {} actions",
        sum.last
    );
    require!(
        stored.pending.len() as u64 == last - frontier,
        P3,
        "the store's pending record count differs from L - F"
    );
    for number in frontier + 1..=last {
        require!(
            stored
                .pending
                .get(&number)
                .is_some_and(|op| facts.assigned.get(&number) == Some(op)),
            P1,
            "pending record {number} differs from its saved intent"
        );
    }
    require!(
        stored.kept.len() == sum.kept.len(),
        P5_WAYS,
        "the store holds the wrong number of kept records"
    );
    for (&number, &reason) in &sum.kept {
        require!(
            stored.kept.get(&number).is_some_and(
                |r| r.reason == reason && facts.assigned.get(&number) == Some(&r.operation)
            ),
            P5_WAYS,
            "kept record {number} differs from the verdict or saved intent"
        );
        require!(
            facts.outside(sum) || facts.verdicts.get(&number) == Some(&Verdict::Refused(reason)),
            P4_K,
            "kept record {number} has no matching server verdict"
        );
    }
    if let Some(&saved) = facts.saved.last() {
        require!(
            saved <= last,
            P1,
            "the store holds L = {last} after act returned saved {saved}"
        );
    }
    for (number, reason) in &facts.covered {
        require!(
            sum.dismissed.contains(number) || sum.kept.get(number) == Some(reason),
            P5_KEPT,
            "covered refusal {number} disappeared from the store"
        );
    }
    Ok(())
}
