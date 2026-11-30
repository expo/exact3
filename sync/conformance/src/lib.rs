//! Compare replies to the reference server byte for byte (LLP 1203.000 §5).

pub mod check;
pub mod history;
pub mod wire;

use std::collections::BTreeMap;

use check::{nearest, replay, run_history, shrink, Checked, History, Make, Miss};
use exact_sync_reference as reference;
use history::Call;
use wire::{Field, Limits};

pub fn m_limits(l: Limits) -> reference::Limits {
    reference::Limits {
        run: l.run,
        kept: l.kept,
        rows: l.rows,
        gone: l.gone,
    }
}

/// The fields of a reply to `call`, in wire order.
pub fn fields(call: &Call, reply: &[u8], limits: Limits) -> Vec<Field> {
    if reply.starts_with(b"PANIC") {
        return vec![Field {
            name: "panic".into(),
            value: String::from_utf8_lossy(reply).into(),
        }];
    }
    match call {
        Call::Request(_) => wire::read_reply(reply, limits).0,
        Call::Other(_) => {
            let mut f = Vec::new();
            for (i, b) in reply.iter().enumerate() {
                let name = ["other.result", "other.reason"]
                    .get(i)
                    .copied()
                    .unwrap_or("other.after");
                f.push(Field {
                    name: name.into(),
                    value: b.to_string(),
                });
            }
            if reply.is_empty() {
                f.push(Field {
                    name: "other.result".into(),
                    value: "none".into(),
                });
            }
            f
        }
        _ => vec![Field {
            name: "reply".into(),
            value: wire::hex(reply),
        }],
    }
}

/// The first field where two replies differ: its index in both lists and its name.
pub fn first_difference(a: &[Field], b: &[Field]) -> Option<(usize, String)> {
    let n = a.len().max(b.len());
    for i in 0..n {
        match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) if x == y => continue,
            (Some(x), Some(y)) if x.name == y.name => return Some((i, x.name.clone())),
            (Some(x), Some(y)) => return Some((i, format!("{} / {}", x.name, y.name))),
            (Some(x), None) | (None, Some(x)) => return Some((i, x.name.clone())),
            (None, None) => unreachable!(),
        }
    }
    None
}

fn strip_indexes(name: &str) -> String {
    let mut out = String::new();
    let mut skip = false;
    for ch in name.chars() {
        match ch {
            '[' => {
                skip = true;
                out.push_str("[]");
            }
            ']' => skip = false,
            _ if skip => {}
            _ => out.push(ch),
        }
    }
    out
}

/// At most `n` characters of `s`, by characters: a group label quotes decoded text.
fn cut(s: String, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s
    }
}

fn show_field(f: &Field) -> String {
    cut(format!("{}={}", f.name, f.value), 60)
}

/// The group a miss belongs to: the first field that differs from the nearest carried state's
/// (indexes stripped) and, for a field whose values are few (a tag, kind, reason, verdict or
/// presence), both values.
pub fn group_of(call: &Call, reply: &[u8], expected: &[Vec<u8>], limits: Limits) -> String {
    let (want, i, name) = nearest(call, reply, expected, limits);
    let got = fields(call, reply, limits);
    let want = fields(call, &want, limits);
    let base = strip_indexes(&name);
    let few = [
        "tag",
        "kind",
        "reason",
        "verdict",
        "presence",
        "unreadable",
        "panic",
        "other.result",
        "count",
        "reply",
    ];
    if few.iter().any(|w| base.contains(w)) {
        let v = |f: &[Field]| f.get(i).map_or("(nothing)".to_string(), show_field);
        format!("{base}: got {} / reference {}", v(&got), v(&want))
    } else {
        base
    }
}

/// Which servers missed, named: of three, the one that stands alone.
pub fn who(missed: &[&str], of: usize) -> String {
    match (missed, of) {
        ([one], 3) => format!("{one} stands alone"),
        _ => missed.join(" + "),
    }
}

/// The group of a history's first miss, by replaying it to that call: who missed, and where.
pub fn difference_group(make: Make, h: &History) -> String {
    let Some(f) = replay(make, h.incarnation, h.limits, h.start, &h.calls) else {
        return "none".into();
    };
    let of = f.replies.len();
    let missed: Vec<&str> = f
        .replies
        .iter()
        .filter(|(_, r)| r.is_err())
        .map(|(n, _)| *n)
        .collect();
    let field = f
        .replies
        .iter()
        .find_map(|(_, r)| r.as_ref().err())
        .map_or("none".into(), |Miss { reply, expected }| {
            group_of(&h.calls[f.at], reply, expected, h.limits)
        });
    if of == 1 {
        field
    } else {
        format!("{}: {field}", who(&missed, of))
    }
}

pub fn describe_call(call: &Call, limits: Limits) -> String {
    match call {
        Call::Register(id) => format!("register {}", &wire::hex(id)[..8]),
        Call::Restart => "restart".into(),
        Call::Start {
            incarnation,
            position,
        } => format!("start: incarnation {incarnation}, position {position}"),
        Call::Other(b) => format!("other {}", wire::show_op(b)),
        Call::StopOther(b, n) => format!("STOPPED other (number {n}) {}", wire::show_op(b)),
        Call::StopRequest(b, n) => format!(
            "STOPPED (number {n}) {}",
            describe_call(&Call::Request(b.clone()), limits)
        ),
        Call::Request(b) => match wire::read_request(b, limits) {
            Ok(r) => {
                let ops: Vec<String> = r.ops.iter().map(|o| wire::show_op(o)).collect();
                let ops = if ops.len() > 6 {
                    format!(
                        "{} … ({} ops) … {}",
                        ops[..3].join("; "),
                        ops.len(),
                        ops[ops.len() - 2..].join("; ")
                    )
                } else {
                    ops.join("; ")
                };
                format!(
                    "request inst {} base {} ack {} first {} chain {} [{}]",
                    &wire::hex(&r.installation)[..8],
                    r.base,
                    r.acknowledged,
                    r.first,
                    &wire::hex(&r.chain)[..8],
                    ops
                )
            }
            Err(e) => format!(
                "request unreadable by this reader ({e}): {} bytes {}",
                b.len(),
                &wire::hex(&b[..b.len().min(24)])
            ),
        },
    }
}

pub fn describe_reply(call: &Call, reply: &[u8], limits: Limits) -> String {
    match call {
        Call::Register(_)
        | Call::Restart
        | Call::Start { .. }
        | Call::StopRequest(..)
        | Call::StopOther(..)
            if reply.is_empty() =>
        {
            String::new()
        }
        _ => {
            let f = fields(call, reply, limits);
            let s: Vec<String> = f
                .iter()
                .filter(|x| x.name != "installation" && x.name != "incarnation")
                .map(show_field)
                .collect();
            if s.len() > 24 {
                format!("{} … ({} fields)", s[..24].join(" "), s.len())
            } else {
                s.join(" ")
            }
        }
    }
}

/// One group of differences: how many histories, and the smallest shortened history.
pub struct Group {
    pub name: String,
    pub histories: usize,
    /// (seed, limits, incarnation, start, calls)
    pub example: Option<(u64, Limits, u64, u64, Vec<Call>)>,
}

pub struct Count {
    pub limits: Limits,
    pub histories: usize,
    pub calls: usize,
    pub differing: usize,
    pub groups: Vec<Group>,
    pub moved: [u64; 10],
    pub stopped: usize,
    pub started_near_end: usize,
    pub most_held: usize,
}

/// Runs `n` histories from `seed0` at `limits` against the servers `make` makes, grouping each
/// history that misses by who missed and the first field that differs; one history per group
/// (the first, then any shorter) is shortened.
pub fn count(
    make: Make,
    seed0: u64,
    n: u64,
    limits: Limits,
    len: usize,
    shrink_each: usize,
) -> Count {
    let mut groups: BTreeMap<String, (usize, Vec<(u64, u64, u64, Vec<Call>)>)> = BTreeMap::new();
    let mut calls = 0;
    let mut differing = 0;
    let mut moved = [0; 10];
    let mut stopped = 0;
    let mut started_near_end = 0;
    let mut most_held = 1;
    for seed in seed0..seed0 + n {
        let h = run_history(make, seed, limits, len);
        calls += h.calls.len();
        for (a, b) in moved.iter_mut().zip(h.moved) {
            *a += b;
        }
        stopped += h
            .calls
            .iter()
            .filter(|c| matches!(c, Call::StopRequest(..) | Call::StopOther(..)))
            .count();
        started_near_end += usize::from(h.start > 0);
        most_held = most_held.max(h.most_held);
        if let Some(i) = h.differ_at {
            differing += 1;
            let g = difference_group(make, &h);
            let e = groups.entry(g).or_insert((0, Vec::new()));
            e.0 += 1;
            if e.1.len() < shrink_each {
                e.1.push((seed, h.incarnation, h.start, h.calls[..=i].to_vec()));
            }
        }
    }
    let mut out: Vec<Group> = groups
        .into_iter()
        .map(|(name, (k, ex))| {
            let mut best: Option<(u64, Limits, u64, u64, Vec<Call>)> = None;
            for (seed, inc, start, calls) in ex {
                let s = shrink(make, inc, limits, start, &calls);
                if best.as_ref().is_none_or(|b| s.len() < b.4.len()) {
                    best = Some((seed, limits, inc, start, s));
                }
            }
            Group {
                name,
                histories: k,
                example: best,
            }
        })
        .collect();
    out.sort_by(|a, b| b.histories.cmp(&a.histories).then(a.name.cmp(&b.name)));
    Count {
        limits,
        histories: n as usize,
        calls,
        differing,
        groups: out,
        moved,
        stopped,
        started_near_end,
        most_held,
    }
}

pub fn report(make: Make, c: &Count) -> String {
    let mut out = format!(
        "### Limits run {} kept {} rows {} gone {}\n\nhistories {} ({} started near 2^64 − 1), calls {}, stopped calls {}, most reference states carried {}, histories that differ {}\n\nmoved fields sent: {}\n\n",
        c.limits.run,
        c.limits.kept,
        c.limits.rows,
        c.limits.gone,
        c.histories,
        c.started_near_end,
        c.calls,
        c.stopped,
        c.most_held,
        c.differing,
        history::REQUEST_FIELDS.iter().zip(c.moved).map(|(n, k)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")
    );
    for g in &c.groups {
        out.push_str(&format!("#### {} histories: `{}`\n\n", g.histories, g.name));
        if let Some((seed, limits, inc, start, calls)) = &g.example {
            out.push_str(&format!(
                "seed {seed}, shortened to {} calls:\n\n```\n",
                calls.len()
            ));
            out.push_str(&check::describe(make, *inc, *limits, *start, calls));
            out.push_str("```\n\n");
        }
    }
    out
}

/// What the replies of a run of histories reached, by kind: the evidence that a count of no
/// differences is about calls that reached the rules, not calls refused at the door. The replies
/// tallied are `reference`'s, held to the reference like the others.
pub fn coverage(
    make: Make,
    seed0: u64,
    n: u64,
    limits: Limits,
    len: usize,
) -> BTreeMap<String, u64> {
    let mut t: BTreeMap<String, u64> = BTreeMap::new();
    let mut bump = |k: String| *t.entry(k).or_insert(0) += 1;
    for seed in seed0..seed0 + n {
        let h = run_history(make, seed, limits, len);
        let mut held =
            check::Held::<reference::Server>::start("reference", h.incarnation, limits, h.start);
        let mut max_pos = 0;
        if h.start > 0 {
            bump("history started near 2^64 − 1".into());
        }
        bump(format!(
            "history: most reference states carried {}",
            h.most_held
        ));
        for c in &h.calls {
            let before = held.held();
            let Ok(r) = held.call(c) else { break };
            if before > 1 {
                bump(format!("call made with {before} reference states carried"));
                let kind = match c {
                    Call::Request(_) => "request",
                    Call::Other(_) => "other",
                    _ => "door without a reply",
                };
                if held.held() < before {
                    bump(format!("states told apart by a reply ({kind})"));
                } else {
                    bump(format!("states carried and not told apart ({kind})"));
                }
            }
            match c {
                Call::Request(b) => {
                    let decoded = wire::read_reply(&r, limits).1;
                    match decoded {
                        Ok(wire::Reply::Refusal(x)) => bump(format!("request: refusal {x}")),
                        Ok(wire::Reply::Response(resp)) => {
                            let k = wire::KIND_NAMES[resp.kind as usize];
                            bump(format!("request: {k}"));
                            max_pos = max_pos.max(resp.position);
                            if resp.position == u64::MAX {
                                bump("response at position 2^64 − 1".into());
                            }
                            if resp.kind == 3 && resp.base > 0 {
                                bump("whole at a base above 0".into());
                            }
                            if resp.images.len() == limits.rows as usize {
                                bump("images = ROWS".into());
                            }
                            if resp.outcomes.len() == limits.kept as usize {
                                bump("outcomes = KEPT".into());
                            }
                            if resp.images.iter().any(|i| i.row.is_none()) {
                                bump("a removal image".into());
                            }
                            for o in &resp.outcomes {
                                bump(match o.refused {
                                    None => "outcome accepted".into(),
                                    Some(r) => format!("outcome refused {r}"),
                                });
                            }
                            if let Ok(req) = wire::read_request(b, limits) {
                                if req.ops.len() == limits.run as usize && resp.kind == 0 {
                                    bump("run of RUN decided".into());
                                }
                                if req.base > 0 && resp.kind == 0 {
                                    bump("changes from a base above 0".into());
                                }
                            }
                        }
                        Err(e) => bump(format!("request: UNREADABLE reply {e}")),
                    }
                    if b.len() > 65_536 {
                        bump("request over 65,536 bytes".into());
                    }
                }
                Call::Other(b) => {
                    bump(format!("other: {:?}", r));
                    if b.len() > 65_535 {
                        bump("other: operation over 65,535 bytes".into());
                    }
                }
                Call::Register(_) => bump("register".into()),
                Call::Restart => bump("restart".into()),
                Call::Start { .. } => bump("start in the middle of a history".into()),
                Call::StopRequest(..) => bump("stopped request".into()),
                Call::StopOther(..) => bump("stopped other".into()),
            }
        }
        bump(format!(
            "history max position {}",
            match max_pos {
                0..=9 => "0-9",
                10..=99 => "10-99",
                100..=299 => "100-299",
                300..=1_000_000 => "300+",
                _ => "near 2^64",
            }
        ));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply_with_full_title() -> (Call, Vec<u8>) {
        let installation = [0; 16];
        let mut server = reference::Server::start(1, m_limits(Limits::V1), 0);
        server.register(installation);
        assert_eq!(
            server.other(&wire::op(wire::ADD, b"k", Some(&[b'x'; 64]))),
            [1]
        );
        let request = wire::Request {
            incarnation: 1,
            installation,
            base: 0,
            acknowledged: 0,
            first: 1,
            chain: wire::chain0(&installation, 1),
            ops: Vec::new(),
        }
        .encode();
        let reply = server.request(&request);
        (Call::Request(request), reply)
    }

    #[test]
    fn difference_names_the_chain_when_only_its_last_byte_differs() {
        let (call, want) = reply_with_full_title();
        let mut got = want.clone();
        got[1 + 1 + 8 + 16 + 4 * 8 + 31] ^= 1;
        assert_eq!(nearest(&call, &got, &[want], Limits::V1).2, "chain");
    }

    #[test]
    fn difference_names_the_title_when_only_its_last_byte_differs() {
        let (call, want) = reply_with_full_title();
        let mut got = want.clone();
        let title = got.windows(64).position(|b| b == [b'x'; 64]).unwrap();
        got[title + 63] = b'y';
        assert_eq!(
            nearest(&call, &got, &[want], Limits::V1).2,
            "images[0].title"
        );
    }

    #[test]
    fn difference_falls_back_to_the_first_byte_offset() {
        let call = Call::Request(Vec::new());
        assert_eq!(
            nearest(&call, &[3, 1, 0], &[vec![3, 1, 1]], Limits::V1).2,
            "byte offset 2"
        );
    }

    /// Decoded packet fields can contain multibyte characters at the display limit.
    #[test]
    fn cut_keeps_characters_whole() {
        let s = format!("{}…{}", "x".repeat(58), "y".repeat(10));
        assert_eq!(cut(s.clone(), 60), format!("{}…y…", "x".repeat(58)));
        assert_eq!(cut("short".into(), 60), "short");
    }
}
