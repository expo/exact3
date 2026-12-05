use crate::*;
#[allow(unused_imports)]
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::fmt::Write as _;
use core::str::FromStr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub index: u64,
    pub input: Command,
    pub reads: State,
    pub proposal: Proposal,
    pub verdict: Verdict,
    pub released: Vec<Ticket>,
    pub waited: Vec<Record>,
    /// Logical held UI operations cancelled by this reload.
    pub cancelled: Vec<u64>,
}

impl Record {
    pub(crate) fn new(index: u64, input: Command) -> Self {
        Self {
            index,
            input,
            reads: State::new(),
            proposal: Proposal::default(),
            verdict: Verdict::Idle,
            released: vec![],
            waited: vec![],
            cancelled: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    pub scenario: u16,
    pub seed: u64,
    pub commands: Vec<Command>,
}

struct Tokens<'a>(core::str::SplitWhitespace<'a>);
impl<'a> Tokens<'a> {
    fn word(&mut self) -> Result<&'a str, String> {
        self.0
            .next()
            .ok_or_else(|| "Truncated record; supply every field.".into())
    }
    fn number<T: FromStr>(&mut self) -> Result<T, String> {
        self.word()?
            .parse()
            .map_err(|_| "Invalid number; use a bounded decimal integer.".into())
    }
    fn end(&mut self) -> Result<(), String> {
        if self.0.next().is_some() {
            Err("Trailing fields; use record version 2.".into())
        } else {
            Ok(())
        }
    }
}

fn named<T: Copy + core::fmt::Debug>(word: &str, values: &[T]) -> Result<T, String> {
    values
        .iter()
        .find(|v| format!("{v:?}") == word)
        .copied()
        .ok_or_else(|| format!("Unknown tag {word}; use a version 2 tag."))
}

fn kind_text(kind: Kind) -> &'static str {
    match kind {
        Kind::OneShot => "one",
        Kind::Subscription => "stream",
        Kind::Durable(Recovery::Idempotent) => "recover",
        Kind::Durable(Recovery::Unknown) => "unknown",
    }
}
fn kind(t: &mut Tokens<'_>) -> Result<Kind, String> {
    match t.word()? {
        "one" => Ok(Kind::OneShot),
        "stream" => Ok(Kind::Subscription),
        "recover" => Ok(Kind::Durable(Recovery::Idempotent)),
        "unknown" => Ok(Kind::Durable(Recovery::Unknown)),
        _ => Err("Unknown protocol; use one, stream, recover or unknown.".into()),
    }
}
fn source_text(s: Source) -> String {
    format!("{} {} {}", s.file, s.start, s.end)
}
fn source(t: &mut Tokens<'_>) -> Result<Source, String> {
    let s = Source {
        file: t.number()?,
        start: t.number()?,
        end: t.number()?,
    };
    if s.end < s.start {
        return Err("Invalid source range; end must follow start.".into());
    }
    Ok(s)
}
fn completion_text(c: Completion) -> String {
    match c.answer {
        Answer::Value(v) => format!("{} value {v}", c.sequence),
        Answer::Failed(status) => format!("{} failed {status}", c.sequence),
    }
}
fn completion(t: &mut Tokens<'_>) -> Result<Completion, String> {
    let sequence = t.number()?;
    let answer = match t.word()? {
        "value" => Answer::Value(t.number()?),
        "failed" => Answer::Failed(t.number()?),
        _ => return Err("Unknown answer; use value or failed.".into()),
    };
    Ok(Completion { sequence, answer })
}

impl Command {
    pub fn to_text(&self) -> String {
        match self {
            Self::Call {
                call,
                owner,
                action,
            } => {
                let mode = match call {
                    Call::Posted => "post".into(),
                    Call::Sync(s) => format!("{s:?}"),
                };
                format!("call {mode} {owner} {action}")
            }
            Self::Deliver { ticket, completion } => {
                format!("deliver {ticket} {}", completion_text(*completion))
            }
            Self::ForeignDelivery {
                session,
                ticket,
                completion,
            } => {
                format!(
                    "foreign {session} {ticket} {}",
                    completion_text(*completion)
                )
            }
            Self::Drop(t) => format!("drop {t}"),
            Self::Retire(o) => format!("retire {o}"),
            Self::Life { owner, life } => format!("life {owner} {life:?}"),
            Self::Create { parent, kind, key } => format!("create {parent} {kind:?} {key}"),
            Self::Drain => "drain".into(),
            Self::Delay => "delay".into(),
            Self::Suspend => "suspend".into(),
            Self::Resume => "resume".into(),
            Self::Reload => "reload".into(),
            Self::RefuseNext => "refuse".into(),
            Self::End => "end".into(),
            Self::Restore => "restore".into(),
            Self::RestoreFrom(image) => format!("restore-from {}", image.to_text()),
        }
    }
    pub fn from_text(text: &str) -> Result<Self, String> {
        let mut t = Tokens(text.split_whitespace());
        let command = match t.word()? {
            "call" => {
                let call = match t.word()? {
                    "post" => Call::Posted,
                    word => Call::Sync(named(word, SyncCall::ALL)?),
                };
                Self::Call {
                    call,
                    owner: t.number()?,
                    action: t.number()?,
                }
            }
            "deliver" => Self::Deliver {
                ticket: t.number()?,
                completion: completion(&mut t)?,
            },
            "foreign" => Self::ForeignDelivery {
                session: t.number()?,
                ticket: t.number()?,
                completion: completion(&mut t)?,
            },
            "drop" => Self::Drop(t.number()?),
            "retire" => Self::Retire(t.number()?),
            "life" => Self::Life {
                owner: t.number()?,
                life: named(
                    t.word()?,
                    &[
                        Life::Active,
                        Life::HiddenKept,
                        Life::HiddenPaused,
                        Life::Inactive,
                        Life::Retired,
                    ],
                )?,
            },
            "create" => Self::Create {
                parent: t.number()?,
                kind: named(
                    t.word()?,
                    &[
                        OwnerKind::Session,
                        OwnerKind::Visit,
                        OwnerKind::Component,
                        OwnerKind::Argument,
                    ],
                )?,
                key: t.number()?,
            },
            "drain" => Self::Drain,
            "delay" => Self::Delay,
            "suspend" => Self::Suspend,
            "resume" => Self::Resume,
            "reload" => Self::Reload,
            "refuse" => Self::RefuseNext,
            "end" => Self::End,
            "restore" => Self::Restore,
            "restore-from" => Self::RestoreFrom(Box::new(DurableState::from_text(t.word()?)?)),
            _ => return Err("Unknown command; use schedule version 2.".into()),
        };
        t.end()?;
        Ok(command)
    }
}

pub(crate) fn proposal_text(p: &Proposal) -> String {
    let mut s = p.writes.len().to_string();
    for w in &p.writes {
        write!(s, " {} {} {}", w.key, w.value, source_text(w.source)).expect("string");
    }
    write!(s, " {}", p.effects.len()).expect("string");
    for e in &p.effects {
        let (order, key) = match e.ordering {
            Ordering::Independent => ("independent", 0),
            Ordering::Read(k) => ("read", k),
            Ordering::Send(k) => ("send", k),
        };
        write!(
            s,
            " {} {} {} {} {} {}",
            e.owner,
            kind_text(e.kind),
            e.handler,
            order,
            key,
            source_text(e.source)
        )
        .expect("string");
    }
    s
}
pub(crate) fn proposal(text: &str) -> Result<Proposal, String> {
    let mut t = Tokens(text.split_whitespace());
    let mut p = Proposal::default();
    for _ in 0..t.number::<usize>()? {
        p.writes.push(Write {
            key: t.number()?,
            value: t.number()?,
            source: source(&mut t)?,
        });
    }
    for _ in 0..t.number::<usize>()? {
        let owner = t.number()?;
        let kind = kind(&mut t)?;
        let handler = t.number()?;
        let tag = t.word()?;
        let key = t.number()?;
        let ordering = match tag {
            "independent" if key == 0 => Ordering::Independent,
            "read" => Ordering::Read(key),
            "send" => Ordering::Send(key),
            _ => return Err("Invalid ordering; use independent 0, read key or send key.".into()),
        };
        p.effects.push(Intent {
            owner,
            kind,
            handler,
            ordering,
            source: source(&mut t)?,
        });
    }
    t.end()?;
    Ok(p)
}
fn numbers<T: FromStr>(text: &str) -> Result<Vec<T>, String> {
    text.split_whitespace()
        .map(|v| v.parse().map_err(|_| "Invalid integer list.".into()))
        .collect()
}

pub fn trace_text(records: &[Record]) -> String {
    let mut text = String::from("exact-trace 2\n");
    for r in records {
        let reads = r
            .reads
            .iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(" ");
        let tickets = r
            .released
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let released = if tickets.is_empty() {
            "0".into()
        } else {
            format!("{} {tickets}", r.released.len())
        };
        writeln!(
            text,
            "{}\t{}\t{}\t{}\t{:?}\t{}\t{}\t{}",
            r.index,
            r.input.to_text(),
            reads,
            proposal_text(&r.proposal),
            r.verdict,
            released,
            if r.waited.is_empty() {
                "-".into()
            } else {
                crate::checkpoint::hex(&trace_text(&r.waited))
            },
            core::iter::once(r.cancelled.len().to_string())
                .chain(r.cancelled.iter().map(u64::to_string))
                .collect::<Vec<_>>()
                .join(" ")
        )
        .expect("string");
    }
    text
}

pub fn parse_trace(text: &str) -> Result<Vec<Record>, String> {
    let mut lines = text.lines();
    if lines.next() != Some("exact-trace 2") {
        return Err("Unsupported trace; use exact-trace 2.".into());
    }
    let mut records = vec![];
    for line in lines {
        let fields: Vec<_> = line.split('\t').collect();
        if fields.len() != 8 {
            return Err("A trace row needs eight tab-separated fields.".into());
        }
        let mut reads = Tokens(fields[2].split_whitespace());
        let mut state = State::new();
        while let Some(k) = reads.0.next() {
            let key = k.parse().map_err(|_| "Invalid read key.")?;
            if state.insert(key, reads.number()?).is_some() {
                return Err("Duplicate read key.".into());
            }
        }
        let index = fields[0].parse().map_err(|_| "Invalid record index.")?;
        if index != records.len() as u64 {
            return Err("Record indexes must be contiguous from zero.".into());
        }
        let release_fields: Vec<u64> = numbers(fields[5])?;
        let Some((count, released)) = release_fields.split_first() else {
            return Err("Missing release count; encode an empty list as zero.".into());
        };
        if *count != released.len() as u64 {
            return Err("Release count differs from its ticket list.".into());
        }
        let cancellation_fields: Vec<u64> = numbers(fields[7])?;
        let Some((count, cancelled)) = cancellation_fields.split_first() else {
            return Err("Missing cancellation count; encode an empty list as zero.".into());
        };
        if *count != cancelled.len() as u64 {
            return Err("Cancellation count differs from its operation list.".into());
        }
        records.push(Record {
            index,
            input: Command::from_text(fields[1])?,
            reads: state,
            proposal: proposal(fields[3])?,
            verdict: named(fields[4], Verdict::ALL)?,
            released: released.to_vec(),
            cancelled: cancelled.to_vec(),
            waited: if fields[6] == "-" {
                vec![]
            } else {
                parse_trace(&crate::checkpoint::unhex(fields[6])?)?
            },
        });
    }
    Ok(records)
}

impl Schedule {
    pub fn to_text(&self) -> String {
        let mut text = format!("exact-schedule 2 {} {}\n", self.scenario, self.seed);
        for c in &self.commands {
            writeln!(text, "{}", c.to_text()).expect("string");
        }
        text
    }
    pub fn from_text(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        let mut header = Tokens(
            lines
                .next()
                .ok_or("Missing schedule header.")?
                .split_whitespace(),
        );
        if header.word()? != "exact-schedule" || header.word()? != "2" {
            return Err("Unsupported schedule; use exact-schedule 2.".into());
        }
        let scenario = header.number()?;
        let seed = header.number()?;
        header.end()?;
        Ok(Self {
            scenario,
            seed,
            commands: lines.map(Command::from_text).collect::<Result<_, _>>()?,
        })
    }
}

pub fn request_text(requests: &[RequestRecord]) -> String {
    let mut text = String::from("exact-requests 2\n");
    for r in requests {
        write!(
            text,
            "{} {} {} {} {}",
            r.operation,
            r.issued_turn,
            source_text(r.source),
            r.tickets.len(),
            r.tickets
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        )
        .expect("string");
        write!(text, " {}", r.accepted.len()).expect("string");
        for c in &r.accepted {
            write!(text, " {}", completion_text(*c)).expect("string");
        }
        match r.outcome {
            Outcome::Pending => text.push_str(" pending\n"),
            Outcome::Unknown => text.push_str(" unknown\n"),
            Outcome::Refused(cause) => writeln!(text, " refused {cause:?}").expect("string"),
            Outcome::Landed(answer) => writeln!(
                text,
                " landed {}",
                completion_text(Completion {
                    sequence: 0,
                    answer
                })
            )
            .expect("string"),
        }
    }
    text
}

pub fn parse_requests(text: &str) -> Result<Vec<RequestRecord>, String> {
    let mut lines = text.lines();
    if lines.next() != Some("exact-requests 2") {
        return Err("Unsupported request record; use version 2.".into());
    }
    lines
        .map(|line| {
            let mut t = Tokens(line.split_whitespace());
            let operation = t.number()?;
            let issued_turn = t.number()?;
            let source = source(&mut t)?;
            let tickets = (0..t.number::<usize>()?)
                .map(|_| t.number())
                .collect::<Result<_, _>>()?;
            let accepted = (0..t.number::<usize>()?)
                .map(|_| completion(&mut t))
                .collect::<Result<_, _>>()?;
            let outcome = match t.word()? {
                "pending" => Outcome::Pending,
                "unknown" => Outcome::Unknown,
                "landed" => Outcome::Landed(completion(&mut t)?.answer),
                "refused" => Outcome::Refused(named(t.word()?, Verdict::ALL)?),
                _ => return Err("Unknown outcome; use pending, unknown, landed or refused.".into()),
            };
            t.end()?;
            Ok(RequestRecord {
                operation,
                issued_turn,
                tickets,
                accepted,
                outcome,
                source,
            })
        })
        .collect()
}
