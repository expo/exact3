//! The judge of LLP 1190 C9's growth laws: what the laws' command reads, and the verdict
//! on each reading. It holds no counter, so that a seeded reading can be judged on any
//! host; the command (`tests/laws.rs`) hands it readings in retired instructions.
//!
//! An operation is read at each size C9 names, and each Rows operation that has a target
//! at its first, a middle and its last. A selective operation is judged whole and by
//! bracket: its input, after the decoder allowance for a reply; each publication attempt
//! on its own, for each node that attempt changes, or whole where it changes none, the
//! empty take that ends the turn and a take before each acknowledgement among them; and
//! its acknowledgement. A bulk operation is judged whole and by bracket at twelve times
//! per tenfold, and its attempts that change no node at the flat bound. The core lays out
//! in the input turn, before that turn commits, so an input bracket holds the turn and its
//! layout together, and no bracket holds layout alone.
use crate::drive::{by_kind, total, Op, BLOCKED};
use exact_engine_cost::law;

/// `engine/cost`'s declared decoder allowances, instructions per body byte.
pub const DECODE: f64 = 123.;
pub const NOTES_DECODE: f64 = 122.;
pub const FLAT: f64 = 1.25;
pub const SIZES: [usize; 4] = [10, 100, 1_000, 10_000];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Law {
    Flat,
    /// A reply: its work after the decoder allowance, floored at one instruction.
    Residual,
    Bulk,
}

/// One publication attempt.
#[derive(Clone, Copy, Debug)]
pub struct Attempt {
    pub instructions: f64,
    /// The nodes its revision changes; none where it publishes no revision.
    pub changed: usize,
    /// Whether it was made before the last revision was acknowledged, and publishes none.
    pub blocked: bool,
}

/// One operation at one size, by bracket, in instructions.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    /// Every bracket but the host's application and the blocked takes.
    pub work: f64,
    /// Every input bracket, with the layout its turns run.
    pub input: f64,
    /// Every publication attempt, in the order they were made.
    pub attempts: Vec<Attempt>,
    pub acknowledge: f64,
    /// The revisions it publishes, each acknowledged.
    pub revisions: usize,
    /// The bytes of the body it decodes.
    pub bytes: usize,
}
impl Reading {
    /// The reading `phases` make, with the nodes each publication attempt changes.
    pub fn of(phases: &[(String, u64)], changes: &[usize], bytes: usize) -> Self {
        let kinds = by_kind(phases);
        let kind = |name: &str| kinds[name].as_u64().unwrap_or(0) as f64;
        assert!(kinds["layout"].is_null(), "no subject has a layout entry");
        let takes = ["take", "layout+scene", BLOCKED];
        let made: Vec<_> = (phases.iter())
            .filter(|(label, _)| takes.contains(&label.as_str()))
            .collect();
        assert_eq!(made.len(), changes.len(), "a count for each attempt");
        Self {
            work: total(phases) as f64,
            input: kind("input"),
            attempts: (made.iter().zip(changes))
                .map(|((label, instructions), &changed)| Attempt {
                    instructions: *instructions as f64,
                    changed,
                    blocked: label == BLOCKED,
                })
                .collect(),
            acknowledge: kind("acknowledge"),
            revisions: (phases.iter())
                .filter(|(label, _)| label == "acknowledge")
                .count(),
            bytes,
        }
    }
}

/// Each growth `law` judges over `reads`, one a size, with its bound: a flat operation or a
/// residual from the first size to every larger one, against the flat bound; a bulk one
/// over every interval, against twelve times per tenfold of it.
pub fn growths(law: Law, reads: &[f64]) -> Vec<(usize, usize, f64, f64)> {
    let pairs: Vec<(usize, usize)> = match law {
        Law::Bulk => (1..SIZES.len()).map(|i| (i - 1, i)).collect(),
        _ => (1..SIZES.len()).map(|i| (0, i)).collect(),
    };
    let bound = |a: usize, b: usize| match law {
        Law::Bulk => 12f64.powf((SIZES[b] as f64 / SIZES[a] as f64).log10()),
        _ => FLAT,
    };
    (pairs.into_iter())
        .map(|(a, b)| (SIZES[a], SIZES[b], reads[b] / reads[a], bound(a, b)))
        .collect()
}

/// Print `name`'s growths and return each that breaks its bound.
pub fn judge(name: &str, law_: Law, reads: &[f64]) -> Vec<String> {
    let judged = growths(law_, reads);
    let whole = reads[SIZES.len() - 1] / reads[0];
    println!("LAW core {name} {whole} judged {judged:?}");
    (judged.into_iter())
        .filter_map(|(a, b, growth, bound)| {
            let why = law(growth, bound, None).err()?;
            Some(format!("{name} from {a} to {b}: {why}"))
        })
        .collect()
}

/// Which kind of attempt one is, and so which attempt of another size it is read against:
/// a publication, a take before its acknowledgement or an empty take.
fn kind(a: &Attempt) -> usize {
    match (a.blocked, a.changed) {
        (true, _) => 1,
        (false, 0) => 2,
        (false, _) => 0,
    }
}

/// The brackets of `name` judged over `reads`, one a size: the input after `allowance` a
/// body byte where the law is a residual, each publication attempt, and the
/// acknowledgement. An attempt is read for each node it changes unless the operation is a
/// bulk one; one that changes none, an empty take or a blocked one, is read whole against
/// the flat bound in every operation. Each size makes the attempts the first makes, of the
/// same kinds in the same order, or it is a failure; where the operation's target is not
/// `shown` at every size, as a windowed list's may not be, a larger one may publish less and
/// each attempt it does not make is read as none. A revision with no blocked take before
/// its acknowledgement is a failure.
pub fn brackets(
    name: &str,
    law_: Law,
    allowance: f64,
    reads: &[Reading],
    shown: bool,
) -> Vec<String> {
    let residual = |r: &Reading| match law_ {
        Law::Residual => r.input - allowance * r.bytes as f64,
        _ => r.input,
    };
    let each = match law_ {
        Law::Bulk => Law::Bulk,
        _ => Law::Flat,
    };
    let mut out = floored(&format!("{name} input"), each, reads, residual);
    let acknowledge = format!("{name} acknowledge");
    out.extend(floored(&acknowledge, each, reads, |r| r.acknowledge));
    for (r, n) in reads.iter().zip(SIZES) {
        let blocked = r.attempts.iter().filter(|a| a.blocked).count();
        if blocked != r.revisions {
            let revisions = r.revisions;
            out.push(format!(
                "{name} take at {n}: {blocked} blocked takes beside {revisions} revisions"
            ));
        }
    }
    let made = |r: &Reading| r.attempts.iter().map(kind).collect::<Vec<_>>();
    let counts = |r: &Reading| {
        let mut c = [0; 3];
        made(r).iter().for_each(|&k| c[k] += 1);
        c
    };
    let first = &reads[0];
    let other = |r: &Reading| {
        let (a, b) = (counts(first), counts(r));
        match shown {
            true => made(r) != made(first),
            false => b[0] > a[0] || b[1] > a[1] || b[2] != a[2],
        }
    };
    if let Some((r, n)) = (reads.iter().zip(SIZES)).find(|(r, _)| other(r)) {
        let (a, b) = (first.attempts.len(), r.attempts.len());
        out.push(format!(
            "{name} take: {a} attempts at {} and {b} at {n}, or others",
            SIZES[0]
        ));
        return out;
    }
    for (i, of) in first.attempts.iter().enumerate() {
        let k = kind(of);
        let nth = first.attempts[..i].iter().filter(|a| kind(a) == k).count();
        let law_ = if k == 0 { each } else { Law::Flat };
        let what = if k == 1 { "blocked take" } else { "take" };
        let name = format!("{name} {what} {}", i + 1);
        out.extend(floored(&name, law_, reads, |r| {
            let Some(a) = r.attempts.iter().filter(|a| kind(a) == k).nth(nth) else {
                return 0.;
            };
            match law_ {
                Law::Bulk => a.instructions,
                _ => a.instructions / a.changed.max(1) as f64,
            }
        }));
    }
    out
}

/// Judge `read` over `reads`, one a size, each floored at one instruction and the base at
/// four, as C9 floors a clamped residual.
fn floored(
    name: &str,
    law_: Law,
    reads: &[Reading],
    read: impl Fn(&Reading) -> f64,
) -> Vec<String> {
    let mut v: Vec<f64> = reads.iter().map(|r| read(r).max(1.)).collect();
    v[0] = v[0].max(4.);
    judge(name, law_, &v)
}

/// The plan a Rows operation is read on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Subject {
    Rows,
    Scroll,
    /// The rows as a keyed list, mounted whole.
    List,
    /// And windowed.
    Window,
    /// The rows whose parent carries a label bound to state.
    Parent,
}

/// What the command reads of Rows at `n` rows, each with its law: every operation of the
/// matrix, so each targeted one at its first, a middle and its last target; a scroll; a
/// property edit on the rows' parent; and the one-row reply into the keyed list, whole and
/// windowed, at the three targets. The order is the same at every size.
pub fn rows_laws(n: usize) -> Vec<(Subject, Op, Law)> {
    let law_of = |op: Op| match op {
        Op::Press(_) | Op::Scroll | Op::Parent => Law::Flat,
        Op::One(_) | Op::Equal => Law::Residual,
        Op::Boot | Op::All | Op::Insert(_) | Op::Remove(_) | Op::Move => Law::Bulk,
    };
    let matrix = Op::matrix(n);
    let mut v: Vec<(Subject, Op, Law)> = (matrix.iter())
        .map(|&op| (Subject::Rows, op, law_of(op)))
        .collect();
    v.push((Subject::Scroll, Op::Scroll, Law::Flat));
    v.push((Subject::Parent, Op::Parent, Law::Flat));
    for subject in [Subject::List, Subject::Window] {
        let ones = matrix.iter().filter(|op| matches!(op, Op::One(_)));
        v.extend(ones.map(|&op| (subject, op, Law::Residual)));
    }
    v
}

/// The name a Rows reading is reported under.
pub fn rows_name(subject: Subject, op: Op, n: usize) -> String {
    match subject {
        Subject::Rows | Subject::Scroll | Subject::Parent => op.name(n),
        Subject::List => format!("list-{}", op.name(n)),
        Subject::Window => format!("window-{}", op.name(n)),
    }
}

/// A Rows reading as its law reads it whole: a reply's work after its decoder allowance.
pub fn rows_whole(op: Op, r: &Reading) -> f64 {
    match op {
        Op::One(_) | Op::Equal => (r.work - DECODE * r.bytes as f64).max(1.),
        _ => r.work,
    }
}

/// Every failure of Rows' laws over `read`, which gives one operation's reading at one
/// size: each operation of [`rows_laws`] whole and by bracket.
pub fn judge_rows(mut read: impl FnMut(Subject, Op, usize) -> Reading) -> Vec<String> {
    let laws: Vec<Vec<(Subject, Op, Law)>> = SIZES.iter().map(|&n| rows_laws(n)).collect();
    let mut failures = vec![];
    for i in 0..laws[0].len() {
        let (subject, op, law_) = laws[0][i];
        let reads: Vec<Reading> = (SIZES.iter().zip(&laws))
            .map(|(&n, laws)| read(laws[i].0, laws[i].1, n))
            .collect();
        let name = rows_name(subject, op, SIZES[0]);
        let whole: Vec<f64> = reads.iter().map(|r| rows_whole(op, r)).collect();
        failures.extend(judge(&name, law_, &whole));
        // A windowed list's middle and last rows are in view at the first size alone.
        let shown = subject != Subject::Window || matches!(op, Op::One(0));
        failures.extend(brackets(&name, law_, DECODE, &reads, shown));
    }
    failures
}

/// Notes' seven turns by `engine/cost`'s number, each with the law C9 states for it.
pub const NOTES: [(usize, &str, Law); 7] = [
    (1, "notes-open", Law::Bulk),
    (2, "notes-list-reply", Law::Residual),
    (3, "notes-equal-reply", Law::Residual),
    (4, "notes-press-to-detail", Law::Flat),
    (5, "notes-type", Law::Flat),
    (6, "notes-back", Law::Flat),
    (7, "notes-save-and-refresh", Law::Residual),
];

/// Every failure of Notes' laws over `read`, which gives one turn's reading at one size
/// with the bytes of the bodies it decodes: each turn whole and by bracket. A reply is
/// read whole as its action after the decoder allowance, floored at one instruction and
/// against a base of at least four.
pub fn judge_notes(mut read: impl FnMut(usize, usize) -> Reading) -> Vec<String> {
    let mut failures = vec![];
    for (turn, name, law_) in NOTES {
        let reads: Vec<Reading> = SIZES.iter().map(|&n| read(turn, n)).collect();
        let mut whole: Vec<f64> = (reads.iter())
            .map(|r| match law_ {
                Law::Residual => (r.input - NOTES_DECODE * r.bytes as f64).max(1.),
                _ => r.work,
            })
            .collect();
        if law_ == Law::Residual {
            whole[0] = whole[0].max(4.);
        }
        failures.extend(judge(name, law_, &whole));
        failures.extend(brackets(name, law_, NOTES_DECODE, &reads, true));
    }
    failures
}
