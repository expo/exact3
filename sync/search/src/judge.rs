//! The predicates. Each is a function of the trace (the calls and their returns, the events,
//! what the store held after each, and the server's history) and of the answers under
//! judgment, and each check names the sentence it comes from. Nothing here is taken from the
//! client under judgment: what a promise requires is derived first, from the app's calls, the
//! store's images (the port's typed records), the batches the world knows
//! to be in the store, and the server's replies read with `wire`, and only then compared with
//! an answer.
//!
//! The trace is folded as it grows into `Facts` (one per world) and into one `Summary` per
//! batch held by the store, so that a power cut, which removes batches, removes their
//! summaries with them.

mod history;
pub(crate) mod ledger;
mod recovery;
pub use history::ServerHistory;
pub use ledger::Summary;
pub use recovery::{judge_certified, judge_records};
pub(crate) use recovery::{judge_cut, judge_load};

use crate::print::{Editing, Shared};
use crate::store::Contents;
use crate::wire::{self, Reply, Request, Response, Rows, Verdict};
use exact_sync_api::{
    CallError, Edit, Handle, Installation, Intent, Limits, NotSaved, Poll, Saved, Stored, ViewRow,
    Write,
};
use std::collections::{BTreeMap, BTreeSet};

// ------------------------------------------------------------------------------ sentences

pub const NUMBER: &str = "§3.1 Number: An installation numbers the actions it saves 1, 2, 3 and on, in the order saved, leaving no number out.";
pub const CERTIFIED: &str = "§3.1 Certified: `open` gives an uncertified owner ... `certify()` certifies the owner, with no commit when the image is durable and with one strict commit otherwise. A new store holds no image: its first `certify()` commits its installation id.";
pub const CERTIFY_CALL: &str = "§3.3 `certify()`: Makes durable what the owner found at open. On a certified owner it commits nothing. Returns *L*; or *unknown*.";
pub const ACT_CALL: &str = "§3.3 `act(operation, edits)`: Saves an action in one strict batch: the operation at number *L* + 1, and the edits.";
pub const NEW_KEY: &str = "NEW_KEY (§3.3): An add is saved under the key given, byte for byte, and the saved reply carries it.";
pub const NOT_SAVED: &str = "§3.3: *Not saved* has these reasons, the first that holds: the operation is not one the collection's codec can write; the pending actions and kept refusals together number 64. An operation the rule would refuse on the rows shown is saved all the same.";
pub const DISMISS_CALL: &str = "P2: A dismissal succeeds with one strict batch. A handle the store does not keep returns *not kept* and commits nothing (§3.3).";
pub const INSTALL_CALL: &str =
    "§3.3 `install(reply)`: Applies a reply in one batch, strict when it keeps a refusal.";
pub const WRITES_CALL: &str = "§3.3 `writes()`: The pending actions and *K*, in number order: each handle, *pending* or *refused* with its reason, and the operation's exact bytes.";
pub const STATE: &str = "§3.3: *F*, the frontier, at most *L* ... The numbers above *F* through *L* are exactly the pending actions, each with its operation; *K*, the kept refusals: numbers at or below *F*, each with its reason and its operation.";
pub const EDITS: &str = "§3.3: The edits of a call are unconditional and applied in order, so the last edit of a key decides it.";
pub const OPEN_CALL_PEER: &str =
    "§3.3 `open(store, incarnation)`: returns ... *wrong peer* for a store of another incarnation.";
pub const OPEN_CALL: &str = "§3.3 `open(store, incarnation)`: An uncertified owner with authority, whatever became of the owner before it.";
pub const FIRST_VIEW_CALL: &str = "§3.3 `first_view()`: The view (P6) of the image an uncertified owner opened; `window()`'s answer on a certified one.";

pub const P1: &str = "P1: After `act` returns *saved* with number *n*, every certified owner of that store has *L* ≥ *n*, and number *n* is that action.";
pub const P2_NONE: &str =
    "P2: A call that returns anything but its success or *unknown* committed no batch.";
pub const P2_ACT: &str = "P2: For `act` returning *unknown* with number *n*: the first `certify()` of a later owner to succeed gives *L*, and the batch is in the store exactly when *n* ≤ *L*.";
const P2_ACT_KEY: &str = "P2: LLP 1203.000 §6.4: A settled add returns its key.";
pub const P2_DISMISS: &str = "P2: For `dismiss`: the first `writes()` of a later certified owner, read before another dismissal of that handle, lists the refusal exactly when the batch is not in the store.";
pub const P3: &str = "P3: Each of these is whole or absent in every image of the store, and applied once: an action's operation with its edits; a dismissal with its edits; a reply's rows, position and frontier with the pending actions it retires and the refusals it keeps.";
pub const ROW7: &str = "P11: LLP 1203.000 §5.7 row 7: one batch: the images (a whole response replaces every row), the position, the frontier, the removal of each entry above F through the frontier, and each of those the response refuses kept with its reason. An outcome at or below F is not read.";
pub const P4_POLL: &str = "P4: For a certified owner of installation *i*, `poll` of installation *j* and number *n* is the first of these that holds: *not this store's* when *j* is not *i*; *not saved* when *n* is 0 or above *L*; *pending* when *n* is above *F*; *refused* with reason *r* when *K* holds *n* with *r*; *settled* otherwise.";
pub const P4_K: &str = "P4: *K* holds *n* with *r* only when the server refused *n* with *r*.";
pub const P4_SETTLED: &str = "P4: A number at or below *F* that *K* does not hold was accepted by the server, or was refused and a batch dismissing it is in the store.";
pub const P5_KEPT: &str = "P5: Once `install` has returned *installed* for a batch that keeps a refusal, or `certify()` has returned with it in the store, every certified owner has it in *K*, with its reason and its operation's exact bytes, until a batch that dismisses it is in the store. Nothing in §3.2 removes it.";
pub const P5_WAYS: &str = "P5: *K* changes in two ways only: an `install` adds the refusals among the numbers it passes, and a dismissal removes one. A reply that repeats an older refusal adds nothing.";
pub const P6: &str = "P6: `window()` is `fold(confirmed, pending)`. Begin with the confirmed rows. For each pending action in number order, take `apply` of the rows so far and its operation; where `apply` refuses, keep the rows so far. A row of the result is marked pending when the confirmed rows hold no row of its key, or hold a different image for it. A key the pending actions remove has no row in the view.";
pub const P6_FIRST: &str =
    "P6: `first_view()` is the same function of the image an uncertified owner opened.";
pub const P7_STORE: &str = "P7 (§3.7, from the store): the confirmed rows it holds equal the server's rows at the position it holds, and the installation's frontier at that position is *F*.";
pub const P7_WINDOW: &str = "P7 (§3.7, through `window()`): those rows folded with the pending operations are exactly the rows shown.";
pub const P8_MONO: &str = "P8: *L*, *F* and the position never decrease, and `install` raises *F* only together with the verdict of every number it passes.";
pub const P8_CUT: &str = "P8: A power cut takes back nothing else: no saved action, no refusal P5 covers, no dismissal that returned.";
pub const P9_RUN: &str = "P9: A request made while actions are pending carries a leading part of them that is not empty; its length is the client's choice.";
pub const P9: &str = "P9: Then each exchange retires the run it sent, and after at most *p* exchanges, or one when *p* is 0, nothing is pending, the position is the server's last, and the view equals the server's rows.";
pub const P10: &str = "P10: A store failure or lost result fences the owner. Every later call of that owner returns *lost authority* without reading or writing. *Too large* (§3.3) leaves the whole batch out of the store and the owner retains authority.";
pub const BUSY_AUTHORITY: &str =
    "P10: A commit refused as busy leaves the owner's authority and certification unchanged.";
pub const BUSY_FORM: &str =
    "P2: A commit refused as busy leaves the owner's form unchanged and takes no action number.";
pub const REFUSED_AUTHORITY: &str =
    "P10: An owner whose store answers too large retains its authority.";
pub const P11: &str = "P11: `install` applies a reply in one batch or changes nothing. A reply whose position is not above the owner's changes nothing.";

#[derive(Clone, Debug)]
pub struct Refusal {
    pub promise: &'static str,
    pub sentence: &'static str,
    pub detail: String,
}

pub type Judged = Result<(), Refusal>;

pub fn promise_of(sentence: &'static str) -> &'static str {
    let end = sentence.find([':', ' ']).unwrap_or(sentence.len());
    &sentence[..end]
}

macro_rules! require {
    ($cond:expr, $sentence:expr, $($fmt:tt)+) => {
        if !$cond {
            return Err($crate::judge::Refusal {
                promise: $crate::judge::promise_of($sentence),
                sentence: $sentence,
                detail: format!($($fmt)+),
            });
        }
    };
}
pub(crate) use require;

// ------------------------------------------------------------------------------ the trace

/// What the world fixes once: the judge's constants.
#[derive(Clone, Debug)]
pub struct Setup {
    pub incarnation: u64,
    pub installation: Installation,
    /// The world's own installation, which sends nothing and asks from base 0.
    pub observer: Installation,
    pub limits: Limits,
}

/// The server's history at one position, as its replies (and the observer's) say.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Stand {
    pub rows: Rows,
    /// The installation's frontier at that position.
    pub frontier: u64,
}

/// The trace, folded.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Trace {
    /// Numbers `act` returned *saved* with (and an *unknown* that `certify` found in the
    /// store: P2 says it is in the store, P8 that a power cut takes back no saved action).
    pub saved: BTreeSet<u64>,
    /// For each number an applied `act` batch holds, the operation's exact bytes, from the
    /// app's intent (P1 "number *n* is that action"). Pruned when a power cut removes it.
    pub assigned: BTreeMap<u64, Vec<u8>>,
    /// An `act` that returned *unknown*, not yet read by a `certify()`.
    pub unknown_act: Option<u64>,
    /// `dismiss` calls that returned *unknown*, not yet followed by another dismissal of the
    /// handle.
    pub unknown_dismiss: BTreeSet<u64>,
    /// The refusals P5 covers, with their reasons.
    pub covered: BTreeMap<u64, u8>,
    /// Dismissals that returned (P8).
    pub dismiss_returned: BTreeSet<u64>,
    /// The installation's verdicts in responses from the server. Altered packets add none.
    pub verdicts: BTreeMap<u64, Verdict>,
    /// The store has a copy that has been opened (`Menu::copied`): two stores hold one
    /// installation id. From then on P4, P7, P8 and P9 are not judged for either (§3.5).
    pub copied: bool,
    /// For each number the server has decided, the operation it decided (from the runs the
    /// world delivered), kept only where a copied store is in the menu.
    pub decided: BTreeMap<u64, Vec<u8>>,
    /// Some store of this installation has been told *copied store* (§3.5).
    pub told_copied: bool,
    /// A *whole* reply was sent from a base below `floor` (seen against a twin server that
    /// forgets no removal; `Menu::tight` only). Coverage, not a judgment.
    pub whole_below_floor: bool,
}

#[derive(Clone)]
pub struct Facts {
    pub(crate) trace: Shared<Trace>,
    pub history: ServerHistory,
}

impl Default for Facts {
    fn default() -> Self {
        Self {
            trace: Shared::new(Trace::default()),
            history: ServerHistory::default(),
        }
    }
}

impl std::ops::Deref for Facts {
    type Target = Trace;

    fn deref(&self) -> &Trace {
        &self.trace
    }
}

impl Facts {
    pub(crate) fn edit(&mut self) -> Editing<'_, Trace> {
        self.trace.edit()
    }

    /// Whether the store is outside what P4, P7, P8 and P9 speak of: an altered reply was
    /// applied (§3.4's last paragraph), or the store has an opened copy (§3.5).
    pub fn outside(&self, sum: &Summary) -> bool {
        sum.altered || self.copied
    }
}

pub const WHATEVER_BYTES: &str = "§3.4: P1, P2, P3, P5, P6, P10 and P11 hold whatever bytes a server sends: P6 is a function of the store alone, and `install` takes no row that is not a row. P4, P7, P8 and P9 are about a server that keeps §3.6, under either contract.";
pub const COPIED: &str = "§3.5: A copied store. Two stores with one installation id, as after a restored backup, break P4. The numbered contract detects the copy and tells the app *copied store* (§9). (Judged: when either store installs a reply passing a number whose operation, as the server decided it, is not that store's own, one of the two was told *copied store* before.)";
pub const ROW8: &str = "LLP 1203.000 §5.7: Row 8 of §5.5 never refuses this client. The limit on its pending actions and kept refusals together (§3.3: 64 in version 1, 2 in the search) is at most the server's KEPT, which is the one row 8 reads.";
pub const RECERTIFY: &str =
    "§3.3 `certify()`: On a certified owner it commits nothing. Returns *L*.";

/// The exact bytes of the operation an intent saves (§5.3). `None` if unwritable.
pub fn intent_bytes(intent: &Intent) -> Option<Vec<u8>> {
    encode_intent(intent).map(|(bytes, _)| bytes)
}

fn encode_intent(intent: &Intent) -> Option<(Vec<u8>, Option<&[u8]>)> {
    let bytes = match intent {
        Intent::Add { key, title } => {
            let bytes = wire::encode_op(0, key, Some(title))?;
            return Some((bytes, Some(key)));
        }
        Intent::Replace { key, title } => wire::encode_op(1, key, Some(title)),
        Intent::Remove { key } => wire::encode_op(2, key, None),
        Intent::Append { key, text } => wire::encode_op(3, key, Some(text)),
    }?;
    Some((bytes, None))
}

pub fn apply_edits(
    before: &BTreeMap<Vec<u8>, Vec<u8>>,
    edits: &[Edit],
) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut m = before.clone();
    for e in edits {
        match &e.value {
            Some(v) => {
                m.insert(e.key.clone(), v.clone());
            }
            None => {
                m.remove(&e.key);
            }
        }
    }
    m
}

/// The fields an image's readers show, so two can be compared and printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fields {
    pub device_only: BTreeMap<Vec<u8>, Vec<u8>>,
    pub last: u64,
    pub frontier: u64,
    pub position: u64,
    pub confirmed: Rows,
}

impl Fields {
    pub fn of(contents: &Contents) -> Fields {
        Fields {
            device_only: contents.device_only.clone(),
            last: contents.stored.last_saved(),
            frontier: contents.stored.frontier(),
            position: contents.stored.position,
            confirmed: contents.stored.confirmed.clone(),
        }
    }
}

// ------------------------------------------------------------------------------ at a call

/// The batch and answer an act owes for the intent it was given.
/// `before` is the store's image at the call and `sum` its summary. Returns the bytes the
/// action holds at its number when it commits.
pub fn judge_act<E>(
    setup: &Setup,
    before: &Fields,
    sum: &Summary,
    intent: &Intent,
    edits: &[Edit],
    attempted: Option<bool>,
    applied: Option<&Contents>,
    answer: &Result<Saved, CallError<E, NotSaved>>,
) -> Result<Option<Vec<u8>>, Refusal> {
    let number = before.last + 1;
    let encoded = encode_intent(intent);
    let waiting = (before.last - before.frontier.min(before.last)) as usize + sum.kept.len();
    let want = match &encoded {
        None => Some(NotSaved::NotAnOperation),
        Some(_) if waiting >= setup.limits.pending as usize => Some(NotSaved::Full),
        Some(_) => None,
    };
    let not_saved = match answer {
        Err(CallError::Refused(reason)) => Some(*reason),
        _ => None,
    };
    require!(
        want == not_saved && (want.is_none() == attempted.is_some()),
        NOT_SAVED,
        "act gave {not_saved:?}, attempted {attempted:?}; first refusal is {want:?}"
    );
    if let Some(strict) = attempted {
        require!(strict, ACT_CALL, "the batch of act was relaxed");
    }
    let want_key = encoded.as_ref().and_then(|(_, key)| *key);
    if let Ok((handle, key)) = answer {
        require!(
            handle.installation == setup.installation && handle.number == number,
            P1,
            "act gave handle {handle:?}; expected action {number} of this installation"
        );
        require!(
            key.as_deref() == want_key,
            if want_key.is_some() { NEW_KEY } else { P1 },
            "act returned key {key:?}; expected {want_key:?} for action {number}"
        );
    }
    if let Err(CallError::Unknown { key, .. }) = answer {
        require!(
            key.as_deref() == want_key,
            P2_ACT_KEY,
            "unknown save for action {number} returned key {key:?}; expected {want_key:?}"
        );
    }
    if let Some(image) = applied {
        let after = Fields::of(image);
        require!(
            after.last == number,
            P3,
            "the batch of act holds L = {}, not {number}",
            after.last
        );
        if let (Some(key), Some(operation)) = (want_key, image.stored.pending.get(&number)) {
            let saved = wire::decode_op(operation);
            require!(
                matches!(&saved, Some((0, saved_key, _)) if saved_key == key),
                NEW_KEY,
                "act saved {saved:?}; expected an add of key {key:?} for action {number}"
            );
        }
        require!(
            after.device_only == apply_edits(&before.device_only, edits),
            P3,
            "the batch of act did not apply the device-only edits in order"
        );
        require!(
            after.frontier == before.frontier
                && after.position == before.position
                && after.confirmed == before.confirmed,
            P3,
            "the batch of act changed the frontier, position or confirmed rows"
        );
    }
    Ok(encoded.map(|(bytes, _)| bytes))
}

pub fn judge_certify(
    setup: &Setup,
    before: &Contents,
    durable: bool,
    attempted: Option<bool>,
    applied: Option<&Contents>,
) -> Judged {
    require!(
        attempted == (!durable).then_some(true),
        CERTIFIED,
        "certify attempted {attempted:?} after open reported durable = {durable}"
    );
    if let Some(after) = applied {
        let mut head = before
            .stored
            .head
            .clone()
            .unwrap_or_else(|| exact_sync_api::Head {
                incarnation: setup.incarnation,
                installation: setup.installation,
                last_saved: 0,
                frontier: 0,
                strict_frontier: 0,
                frontier_chain: wire::chain0(&setup.installation, setup.incarnation),
            });
        head.strict_frontier = head.frontier;
        require!(
            after.stored.head.as_ref() == Some(&head) && Fields::of(after) == Fields::of(before),
            CERTIFY_CALL,
            "certify changed the records it opened or saved a different installation"
        );
    }
    Ok(())
}

pub fn judge_dismiss(
    setup: &Setup,
    before: &Fields,
    sum: &Summary,
    handle: &Handle,
    edits: &[Edit],
    attempted: Option<bool>,
    applied: Option<&Contents>,
) -> Judged {
    let kept = handle.installation == setup.installation && sum.kept.contains_key(&handle.number);
    require!(
        attempted == kept.then_some(true),
        P2_NONE,
        "dismiss of {} attempted {attempted:?}, kept = {kept}",
        handle.number
    );
    if let Some(image) = applied {
        let after = Fields::of(image);
        require!(
            after.device_only == apply_edits(&before.device_only, edits),
            P3,
            "the batch of dismiss did not apply the device-only edits in order"
        );
        require!(
            after.last == before.last
                && after.frontier == before.frontier
                && after.position == before.position
                && after.confirmed == before.confirmed,
            P3,
            "the batch of dismiss changed L, F, the position or the rows"
        );
    }
    Ok(())
}

/// The confirmed rows after a response is applied (LLP 1203.000 §5.7 row 7).
pub fn rows_after(before: &Rows, r: &Response) -> Rows {
    let mut rows = if r.kind == wire::WHOLE {
        Rows::new()
    } else {
        before.clone()
    };
    for (k, v) in &r.images {
        match v {
            Some(row) => {
                rows.insert(k.clone(), row.clone());
            }
            None => {
                rows.remove(k);
            }
        }
    }
    rows
}

/// The refusals a response keeps when installed over frontier `f`: those among the numbers
/// it passes (P5).
pub fn keeps(r: &Response, f: u64) -> BTreeMap<u64, u8> {
    r.outcomes
        .iter()
        .filter(|(n, _)| *n > f && *n <= r.frontier)
        .filter_map(|(n, v)| match v {
            Verdict::Refused(x) => Some((*n, *x)),
            Verdict::Accepted => None,
        })
        .collect()
}

/// `install(reply)`.
pub fn judge_install(
    setup: &Setup,
    before: &Fields,
    reply: &[u8],
    committed: Option<(&Contents, bool)>,
    trusted: bool,
    row7: bool,
) -> Judged {
    let Some((image, strict)) = committed else {
        return Ok(());
    };
    let decoded = wire::decode_reply(reply, setup.limits.rows, setup.limits.kept);
    let Reply::Response(r) = decoded else {
        return Err(Refusal { promise: "P11", sentence: P11, detail: format!("install committed a batch for a reply that is not a readable response: {decoded:?}") });
    };
    require!(
        r.position > before.position,
        P11,
        "install committed a reply at position {} over an owner at position {}",
        r.position,
        before.position
    );
    let a = Fields::of(image);
    require!(
        !trusted
            || (a.last >= before.last
                && a.frontier >= before.frontier
                && a.position >= before.position),
        P8_MONO,
        "install took the store from L {} F {} position {} to L {} F {} position {}",
        before.last,
        before.frontier,
        before.position,
        a.last,
        a.frontier,
        a.position
    );
    for n in before.frontier + 1..=a.frontier {
        if !trusted {
            break;
        }
        require!(
            r.outcomes.iter().any(|(m, _)| *m == n),
            P8_MONO,
            "install raised F from {} to {} and the reply has no outcome for {n}",
            before.frontier,
            a.frontier
        );
    }
    require!(
        a.device_only == before.device_only && a.last == before.last,
        P3,
        "install changed L or the device-only collection"
    );
    // A focused P7 test can disable the row 7 comparison.
    if row7 && (r.kind == wire::CHANGES || r.kind == wire::WHOLE) {
        require!(
            a.position == r.position && a.frontier == r.frontier,
            ROW7,
            "install holds position {} frontier {}; the reply says {} and {}",
            a.position,
            a.frontier,
            r.position,
            r.frontier
        );
        require!(
            image.stored.head.as_ref().is_some_and(|head| {
                head.incarnation == setup.incarnation
                    && head.installation == setup.installation
                    && head.frontier_chain == r.chain
            }),
            ROW7,
            "install left a head with the wrong peer, installation or chain"
        );
        let rows = rows_after(&before.confirmed, &r);
        require!(
            a.confirmed == rows,
            ROW7,
            "install holds rows {:?}; the reply over {:?} gives {:?}",
            show_rows(&a.confirmed),
            show_rows(&before.confirmed),
            show_rows(&rows)
        );
    }
    let k = keeps(&r, before.frontier);
    require!(
        k.is_empty() || strict,
        INSTALL_CALL,
        "install kept refusals {k:?} in a relaxed batch"
    );
    Ok(())
}

pub const INSTALL_TABLE: &str = "P11: Under the numbered wire, what `install` answers is the first row of §5.7's table that holds. LLP 1203.000 §5.7: A reply is applied by `install`, which answers the first row that holds: 1 a refusal packet, *refused by the server*; 2 not a readable response, or one for another installation, *not a reply to this store*; 3 another incarnation, *wrong peer*; 4 a gap or a mismatch, a frontier above *L*, or an `acknowledged` above *F*, *copied store*; 5 stale, or a position not above the client's, *nothing new*; 6 *changes* with a base above the client's position, a frontier below *F*, a chain that is not the client's own at that frontier, a number above *F* through the frontier with no outcome, or *changes* whose images would leave more than ROWS rows, *not a reply to this store*; 7 otherwise *installed*.";

/// The answer `install` owes a reply (LLP 1203.000 §5.7's table), from the store's state and the
/// operations of the actions given its numbers: `None` for *installed*.
pub fn install_answer(
    setup: &Setup,
    facts: &Facts,
    before: &Fields,
    reply: &[u8],
) -> Option<exact_sync_api::NotInstalled> {
    use exact_sync_api::NotInstalled::*;
    let r = match wire::decode_reply(reply, setup.limits.rows, setup.limits.kept) {
        Reply::Refusal(x) => return Some(RefusedByServer(x)),
        Reply::Unreadable => return Some(NotAReply),
        Reply::Response(r) => r,
    };
    if r.installation != setup.installation {
        return Some(NotAReply);
    }
    if r.incarnation != setup.incarnation {
        return Some(WrongPeer);
    }
    if r.kind == wire::GAP
        || r.kind == wire::MISMATCH
        || r.frontier > before.last
        || r.acknowledged > before.frontier
    {
        return Some(CopiedStore);
    }
    if r.kind == wire::STALE || r.position <= before.position {
        return Some(NothingNew);
    }
    let own_chain = (1..=r.frontier).try_fold(
        wire::chain0(&setup.installation, setup.incarnation),
        |c, n| facts.assigned.get(&n).map(|op| wire::chain_next(&c, op)),
    );
    let missing =
        (before.frontier + 1..=r.frontier).any(|n| !r.outcomes.iter().any(|(m, _)| *m == n));
    if (r.kind == wire::CHANGES && r.base > before.position)
        || r.frontier < before.frontier
        || own_chain != Some(r.chain)
        || missing
        || (r.kind == wire::CHANGES
            && rows_after(&before.confirmed, &r).len() > setup.limits.rows as usize)
    {
        return Some(NotAReply);
    }
    None
}

pub fn judge_install_answer(
    setup: &Setup,
    facts: &Facts,
    before: &Fields,
    reply: &[u8],
    got: Option<exact_sync_api::NotInstalled>,
) -> Judged {
    let want = install_answer(setup, facts, before, reply);
    require!(
        got == want,
        INSTALL_TABLE,
        "install answered {}; the table's first row that holds gives {}",
        got.map(|g| format!("{g:?}")).unwrap_or("installed".into()),
        want.map(|g| format!("{g:?}")).unwrap_or("installed".into())
    );
    Ok(())
}

/// §3.5's detection of a copy: when a store installs a reply that passes a number whose
/// operation, as the server decided it, is not this store's own at that number, one of the two
/// stores must already have been told *copied store*.
// the other's decision is one whose operation is not this store's own at n.
pub fn judge_copy_install(facts: &Facts, before: &Fields, r: &Response) -> Judged {
    if facts.told_copied {
        return Ok(());
    }
    for n in before.frontier + 1..=r.frontier {
        let own = facts.assigned.get(&n);
        if let Some(d) = facts.decided.get(&n) {
            require!(own == Some(d), COPIED, "install passed {n}, which the server decided as {}; this store's action {n} is {}, and neither store has been told copied store", show(d), own.map(|o| show(o)).unwrap_or_else(|| "none".into()));
        }
    }
    Ok(())
}

pub const REQUEST_CALL: &str = "§5.7: A request carries its incarnation and installation, its position as base, the frontier at its last strict commit as acknowledged, F + 1 as first number, a leading part of its pending log, and its chain at the run's end.";

pub fn judge_request(
    stored: &Stored,
    acknowledged: u64,
    limits: Limits,
    bytes: &[u8],
) -> Result<Request, Refusal> {
    let head = stored
        .head
        .as_ref()
        .expect("a request comes from a certified owner");
    let Some(req) = wire::decode_request(bytes, limits.run) else {
        return Err(Refusal {
            promise: promise_of(REQUEST_CALL),
            sentence: REQUEST_CALL,
            detail: format!("request() made {} unreadable bytes", bytes.len()),
        });
    };
    let fields = [
        ("incarnation", req.incarnation, head.incarnation),
        ("base", req.base, stored.position),
        ("acknowledged", req.acknowledged, acknowledged),
        ("first number", req.first, head.frontier + 1),
    ];
    require!(
        req.installation == head.installation,
        REQUEST_CALL,
        "request installation is {:?}; the store holds {:?}",
        req.installation,
        head.installation
    );
    for (name, got, want) in fields {
        require!(
            got == want,
            REQUEST_CALL,
            "request {name} is {got}; the history and store give {want}"
        );
    }
    let pending = stored.pending.len();
    require!(
        (pending == 0) == req.ops.is_empty() && req.ops.len() <= pending,
        P9_RUN,
        "a request with {pending} pending carries {} operations",
        req.ops.len()
    );
    let mut chain = head.frontier_chain;
    for ((&n, want), got) in stored.pending.iter().zip(&req.ops) {
        require!(
            want == got,
            P1,
            "the request carries {} at number {n}; the action saved there is {}",
            show(got),
            show(want)
        );
        chain = wire::chain_next(&chain, want);
    }
    require!(
        req.chain == chain,
        REQUEST_CALL,
        "request chain is {:02x?}; the run's chain is {:02x?}",
        req.chain,
        chain
    );
    Ok(req)
}

// ------------------------------------------------------------------------------ at a state

/// P7 from the store, for every image the store holds.
pub fn judge_image(facts: &Facts, sum: &Summary, image: &Fields) -> Judged {
    require!(
        image.frontier <= image.last,
        STATE,
        "the store holds F = {} above L = {}",
        image.frontier,
        image.last
    );
    if facts.outside(sum) {
        return Ok(());
    }
    // only positions at the end of an exchange or a change are in the history.
    let stand = facts.history.get(&image.position);
    require!(
        stand.is_some(),
        P7_STORE,
        "the store holds position {}, at which no reply of the server stood",
        image.position
    );
    let stand = stand.unwrap();
    require!(
        stand.rows == image.confirmed,
        P7_STORE,
        "the store holds rows {:?} at position {}; the server's rows there are {:?}",
        show_rows(&image.confirmed),
        image.position,
        show_rows(&stand.rows)
    );
    require!(
        stand.frontier == image.frontier,
        P7_STORE,
        "the store holds F = {} at position {}; the installation's frontier there is {}",
        image.frontier,
        image.position,
        stand.frontier
    );
    require!(
        image.frontier <= image.last,
        STATE,
        "the store holds F = {} above L = {}",
        image.frontier,
        image.last
    );
    Ok(())
}

/// The pending operations the store holds, from the bytes of the actions given their numbers.
pub fn pending_ops<'a>(facts: &'a Facts, image: &Fields) -> Result<Vec<&'a [u8]>, Refusal> {
    let mut ops = Vec::new();
    for n in image.frontier + 1..=image.last {
        let b = facts.assigned.get(&n);
        require!(
            b.is_some(),
            P3,
            "the store holds L = {} but no applied act batch holds number {n}",
            image.last
        );
        ops.push(b.unwrap().as_slice());
    }
    Ok(ops)
}

/// `first_view()` of an uncertified owner (P6).
pub fn judge_first_view(setup: &Setup, facts: &Facts, image: &Fields, shown: &[ViewRow]) -> Judged {
    // P6 uses the rows and pending log held by this store.
    let ops = pending_ops(facts, image)?;
    let folded = wire::fold(&image.confirmed, ops, setup.limits.rows);
    let want = wire::view(&image.confirmed, &folded);
    require!(
        shown == want.as_slice(),
        P6_FIRST,
        "first_view() shows {}; the view of the image opened is {}",
        show_view(shown),
        show_view(&want)
    );
    Ok(())
}

/// What the answers of a certified owner must be: `writes()`, `poll`, `window()` and
/// `first_view()`.
pub fn judge_certified_owner(
    setup: &Setup,
    facts: &Facts,
    image: &Fields,
    sum: &Summary,
    writes: &[Write],
    poll: &mut dyn FnMut(Handle) -> Poll,
    window: &[ViewRow],
    first_view: &[ViewRow],
) -> Judged {
    let (l, f) = (image.last, image.frontier);
    require!(
        l == sum.last,
        P3,
        "the store holds L = {l} but its batches hold {} actions",
        sum.last
    );
    if let Some(&n) = facts.saved.iter().next_back() {
        require!(
            l >= n,
            P1,
            "a certified owner has L = {l} after act returned saved {n}"
        );
    }
    let ops = pending_ops(facts, image)?;

    // writes(): the pending actions and K, in number order, each with its exact bytes.
    let mut last_number = 0;
    let mut pending = Vec::new();
    let mut kept = BTreeMap::new();
    for w in writes {
        require!(
            w.handle.installation == setup.installation,
            WRITES_CALL,
            "writes() lists a handle of another installation"
        );
        require!(
            w.handle.number > last_number,
            WRITES_CALL,
            "writes() is not in number order: {} after {last_number}",
            w.handle.number
        );
        last_number = w.handle.number;
        let n = w.handle.number;
        let b = facts.assigned.get(&n);
        require!(
            b == Some(&w.operation),
            P1,
            "writes() lists {} at number {n}; the action given that number is {}",
            show(&w.operation),
            b.map(|b| show(b)).unwrap_or_else(|| "none".into())
        );
        match w.refused {
            None => pending.push(n),
            Some(r) => {
                kept.insert(n, r);
            }
        }
    }
    let want_pending: Vec<u64> = (f + 1..=l).collect();
    require!(
        pending == want_pending,
        STATE,
        "writes() lists pending {pending:?}; the store holds F = {f} and L = {l}"
    );
    for (&n, &r) in &kept {
        require!(n <= f, STATE, "writes() lists refused {n} above F = {f}");
        let v = facts.verdicts.get(&n);
        require!(
            facts.outside(sum) || v == Some(&Verdict::Refused(r)),
            P4_K,
            "K holds {n} with reason {r}; the server's verdict on {n} is {v:?}"
        );
    }
    for (&n, &r) in &facts.covered {
        if !sum.dismissed.contains(&n) {
            require!(kept.get(&n) == Some(&r), P5_KEPT, "the refusal of {n} with reason {r} is covered and no dismissal of it is in the store; writes() lists K = {kept:?}");
        }
    }
    // K is the fold of the batches the store holds, lost results counted when applied.
    require!(
        kept == sum.kept,
        P5_WAYS,
        "writes() lists K = {kept:?}; the batches in the store keep {:?}",
        sum.kept
    );
    for &n in &facts.dismiss_returned {
        require!(
            facts.outside(sum) || !kept.contains_key(&n),
            P8_CUT,
            "the dismissal of {n} returned, and K holds {n} again"
        );
    }
    // every later certified state, until another dismissal of the handle.
    for &n in &facts.unknown_dismiss {
        let in_store = sum.dismissed.contains(&n);
        require!(
            kept.contains_key(&n) != in_store,
            P2_DISMISS,
            "dismiss of {n} returned unknown; the batch is {}in the store and writes() {} it",
            if in_store { "" } else { "not " },
            if kept.contains_key(&n) {
                "lists"
            } else {
                "does not list"
            }
        );
    }
    for n in 1..=f {
        if !sum.kept.contains_key(&n) {
            let v = facts.verdicts.get(&n);
            let ok = v == Some(&Verdict::Accepted)
                || (matches!(v, Some(Verdict::Refused(_))) && sum.dismissed.contains(&n));
            require!(ok || facts.outside(sum), P4_SETTLED, "{n} is at or below F = {f} and not in K; the server's verdict is {v:?} and {}dismissal of it is in the store", if sum.dismissed.contains(&n) { "a " } else { "no " });
        }
    }

    // Poll every number in the bounded history and sample large and foreign handles.
    let known = facts
        .saved
        .iter()
        .chain(facts.assigned.keys())
        .chain(facts.unknown_act.iter())
        .copied()
        .max()
        .unwrap_or(0);
    let far = [l.saturating_add(3), u64::MAX / 2, u64::MAX];
    let handles = (0..=l.max(known).saturating_add(2))
        .chain(far)
        .map(|number| Handle {
            installation: setup.installation,
            number,
        })
        .chain([0, 1].into_iter().chain(far).map(|number| Handle {
            installation: setup.observer,
            number,
        }));
    for h in handles {
        let n = h.number;
        let want = if h.installation != setup.installation {
            Poll::NotThisStores
        } else if n == 0 || n > l {
            Poll::NotSaved
        } else if n > f {
            Poll::Pending
        } else if let Some(&r) = sum.kept.get(&n) {
            Poll::Refused(r)
        } else {
            Poll::Settled
        };
        let got = poll(h);
        require!(
            got == want || facts.outside(sum),
            P4_POLL,
            "poll({n}{}) returned {got:?}; with L = {l}, F = {f}, K = {:?} it is {want:?}",
            if h.installation == setup.installation {
                ""
            } else {
                " of another installation"
            },
            sum.kept
        );
    }

    // window(): P6 over the store's confirmed rows, P7 over the server's rows at its position.
    let folded = wire::fold(&image.confirmed, ops.iter().copied(), setup.limits.rows);
    let want = wire::view(&image.confirmed, &folded);
    require!(
        window == want.as_slice(),
        P6,
        "window() shows {}; fold(confirmed {:?}, pending {:?}) is {}",
        show_view(window),
        show_rows(&image.confirmed),
        ops.iter().map(|o| show(o)).collect::<Vec<_>>(),
        show_view(&want)
    );
    if !facts.outside(sum) {
        if let Some(stand) = facts.history.get(&image.position) {
            let server = wire::fold(&stand.rows, ops.iter().copied(), setup.limits.rows);
            require!(
                window.iter().map(|row| (&row.key, &row.row)).eq(server.iter()),
                P7_WINDOW,
                "window() shows {}; the server's rows at position {} folded with the pending operations are {:?}",
                show_view(window),
                image.position,
                show_rows(&server)
            );
        }
    }
    require!(
        first_view == window,
        FIRST_VIEW_CALL,
        "first_view() on a certified owner shows {}; window() shows {}",
        show_view(first_view),
        show_view(window)
    );
    Ok(())
}

// ------------------------------------------------------------------------------ printing

pub fn show(b: &[u8]) -> String {
    if let Some((tag, key, field)) = wire::decode_op(b) {
        let name = ["add", "replace", "remove", "append"][tag as usize];
        let key = show_key(&key);
        match field {
            Some(f) if f.len() > 12 => format!("{name}({key}, {} bytes)", f.len()),
            Some(f) => format!("{name}({key}, {:?})", String::from_utf8_lossy(&f)),
            None => format!("{name}({key})"),
        }
    } else if b.len() > 8 {
        format!("raw({} bytes)", b.len())
    } else {
        format!("raw({b:02x?})")
    }
}

fn show_key(key: &[u8]) -> String {
    let text = String::from_utf8_lossy(key);
    match text.char_indices().nth(14) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into_owned(),
    }
}

pub fn show_rows(rows: &Rows) -> Vec<String> {
    rows.iter()
        .map(|(k, r)| {
            let k = show_key(k);
            match wire::decode_row(r) {
                Some((t, b)) => format!(
                    "{k}={:?}/{:?}",
                    String::from_utf8_lossy(&t),
                    String::from_utf8_lossy(&b)
                ),
                None => format!("{k}=<{} bytes>", r.len()),
            }
        })
        .collect()
}

pub fn show_view(v: &[ViewRow]) -> String {
    let rows: Rows = v.iter().map(|r| (r.key.clone(), r.row.clone())).collect();
    let marks: Vec<bool> = v.iter().map(|r| r.pending).collect();
    format!("{:?} pending {:?}", show_rows(&rows), marks)
}

#[cfg(test)]
mod tests {
    //! The judge’s acceptance checks.
    mod acknowledgement;
    mod cut_faults;
    mod identity;
    mod owner_faults;
    mod refusals;
    mod transition_faults;
    use super::*;
    use crate::wire::{encode_response, Response, CHANGES, GAP, STALE, WHOLE};
    use exact_sync_api::NotInstalled::*;

    fn world_after(
        menu: &crate::world::Menu,
        events: &[crate::world::Event],
    ) -> crate::world::World<exact_sync_client::ReferenceClient> {
        let mut world = crate::world::World::new(menu);
        for &event in events {
            world = world.step(menu, event, &mut None).unwrap().unwrap();
        }
        world
    }

    fn setup() -> Setup {
        Setup {
            incarnation: 7,
            installation: [1; 16],
            observer: [2; 16],
            limits: Limits {
                run: 2,
                kept: 4,
                rows: 2,
                gone: 2,
                pending: 2,
            },
        }
    }

    #[test]
    fn the_install_table() {
        let s = setup();
        let op = wire::encode_op(2, b"k", None).unwrap();
        let mut facts = Facts::default();
        facts.edit().assigned.insert(1, op.clone());
        let chain1 = wire::chain_next(&wire::chain0(&s.installation, s.incarnation), &op);
        // The store: one action pending (L = 1, F = 0) at position 3.
        let before = Fields {
            device_only: Default::default(),
            last: 1,
            frontier: 0,
            position: 3,
            confirmed: Rows::new(),
        };
        let good = Response {
            kind: CHANGES,
            incarnation: 7,
            installation: [1; 16],
            base: 3,
            position: 4,
            frontier: 1,
            acknowledged: 0,
            chain: chain1,
            images: vec![],
            outcomes: vec![(1, Verdict::Accepted)],
        };
        let answer = |r: &Response| install_answer(&s, &facts, &before, &encode_response(r));
        assert_eq!(
            install_answer(&s, &facts, &before, &[3, 2]),
            Some(RefusedByServer(2)),
            "row 1"
        );
        assert_eq!(
            install_answer(&s, &facts, &before, &[2]),
            Some(NotAReply),
            "row 2: unreadable"
        );
        assert_eq!(
            answer(&Response {
                installation: [2; 16],
                ..good.clone()
            }),
            Some(NotAReply),
            "row 2: another installation"
        );
        assert_eq!(
            answer(&Response {
                incarnation: 8,
                ..good.clone()
            }),
            Some(WrongPeer),
            "row 3"
        );
        assert_eq!(
            answer(&Response {
                kind: GAP,
                ..good.clone()
            }),
            Some(CopiedStore),
            "row 4: gap"
        );
        assert_eq!(
            answer(&Response {
                frontier: 2,
                ..good.clone()
            }),
            Some(CopiedStore),
            "row 4: frontier above L"
        );
        assert_eq!(
            answer(&Response {
                acknowledged: 1,
                ..good.clone()
            }),
            Some(CopiedStore),
            "row 4: acknowledged above F"
        );
        assert_eq!(
            answer(&Response {
                kind: STALE,
                ..good.clone()
            }),
            Some(NothingNew),
            "row 5: stale"
        );
        assert_eq!(
            answer(&Response {
                position: 3,
                ..good.clone()
            }),
            Some(NothingNew),
            "row 5: position not above"
        );
        assert_eq!(
            answer(&Response {
                base: 4,
                ..good.clone()
            }),
            Some(NotAReply),
            "row 6: base above"
        );
        assert_eq!(
            answer(&Response {
                kind: WHOLE,
                base: 4,
                ..good.clone()
            }),
            None,
            "row 6's base is for changes only"
        );
        assert_eq!(
            answer(&Response {
                chain: [0; 32],
                ..good.clone()
            }),
            Some(NotAReply),
            "row 6: chain"
        );
        assert_eq!(
            answer(&Response {
                outcomes: vec![],
                ..good.clone()
            }),
            Some(NotAReply),
            "row 6: no outcome"
        );
        let three = vec![
            (b"a".to_vec(), Some(wire::encode_row(b"t", b""))),
            (b"b".to_vec(), Some(wire::encode_row(b"t", b""))),
            (b"c".to_vec(), Some(wire::encode_row(b"t", b""))),
        ];
        assert_eq!(
            answer(&Response {
                images: three.clone(),
                ..good.clone()
            }),
            Some(NotAReply),
            "row 6: more than ROWS rows"
        );
        assert_eq!(answer(&good), None, "row 7");
        assert_eq!(
            answer(&Response {
                frontier: 0,
                outcomes: vec![],
                chain: wire::chain0(&s.installation, s.incarnation),
                ..good.clone()
            }),
            None,
            "row 7, deciding nothing"
        );
    }
}
