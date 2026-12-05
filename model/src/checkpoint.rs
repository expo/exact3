use crate::record::{proposal, proposal_text};
use crate::*;
#[allow(unused_imports)]
use alloc::{
    collections::BTreeSet,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

pub(crate) fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}
pub(crate) fn unhex(text: &str) -> Result<String, String> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return Err("Invalid checkpoint encoding; use pairs of hexadecimal digits.".into());
    }
    let bytes = (0..text.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&text[i..i + 2], 16)
                .map_err(|_| "Invalid hexadecimal digit.".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    String::from_utf8(bytes).map_err(|_| "Checkpoint must encode UTF-8.".into())
}
impl DurableState {
    /// Versioned, deterministic durable checkpoint, also embedded in restore inputs.
    pub fn to_text(&self) -> String {
        let state = self
            .state
            .iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(" ");
        let caps = self
            .capabilities
            .iter()
            .map(|v| {
                let c = &v.work.identity;
                let (status, next) = match v.status {
                    Status::Pending { next } => ("pending", next),
                    Status::Consumed => ("consumed", 0),
                    Status::Cancelled => ("cancelled", 0),
                };
                format!(
                    "{} {} {} {} {} {} {} {}",
                    c.ticket,
                    c.session,
                    c.generation,
                    v.work.operation,
                    status,
                    next,
                    u8::from(v.transport_pending),
                    proposal_text(&Proposal {
                        writes: vec![],
                        effects: vec![v.work.intent.clone()]
                    })
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let held = self
            .held
            .iter()
            .map(|v| {
                format!(
                    "{} {}",
                    v.operation,
                    proposal_text(&Proposal {
                        writes: vec![],
                        effects: vec![v.intent.clone()]
                    })
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        hex(&format!(
            "exact-durable 2 {} {} {}\n{}\n{}\n{}\n{}",
            self.session,
            self.next_ticket,
            self.next_operation,
            state,
            hex(&caps),
            hex(&request_text(&self.requests)),
            hex(&held)
        ))
    }
    pub fn from_text(text: &str) -> Result<Self, String> {
        fn num<T: core::str::FromStr>(s: &str) -> Result<T, String> {
            s.parse().map_err(|_| "Invalid checkpoint integer.".into())
        }
        fn intent(s: &str) -> Result<Intent, String> {
            let p = proposal(s)?;
            if !p.writes.is_empty() || p.effects.len() != 1 {
                return Err("Checkpoint work needs one intent.".into());
            }
            Ok(p.effects[0].clone())
        }
        let text = unhex(text)?;
        let rows: Vec<_> = text.split('\n').collect();
        if rows.len() != 5 {
            return Err("Checkpoint needs five rows.".into());
        }
        let h: Vec<_> = rows[0].split_whitespace().collect();
        if h.len() != 5 || h[..2] != ["exact-durable", "2"] {
            return Err("Use exact-durable 2.".into());
        }
        let words: Vec<_> = rows[1].split_whitespace().collect();
        if !words.len().is_multiple_of(2) {
            return Err("State needs key/value pairs.".into());
        }
        let mut state = State::new();
        for pair in words.chunks_exact(2) {
            if state.insert(num(pair[0])?, num(pair[1])?).is_some() {
                return Err("Duplicate state key.".into());
            }
        }
        let mut capabilities = vec![];
        for row in unhex(rows[2])?.lines() {
            let f: Vec<_> = row.splitn(8, ' ').collect();
            if f.len() != 8 {
                return Err("Incomplete checkpoint capability.".into());
            }
            let intent = intent(f[7])?;
            let next = num(f[5])?;
            let status = match f[4] {
                "pending" => Status::Pending { next },
                "consumed" if next == 0 => Status::Consumed,
                "cancelled" if next == 0 => Status::Cancelled,
                _ => return Err("Invalid capability status.".into()),
            };
            let transport_pending = match f[6] {
                "0" => false,
                "1" => true,
                _ => return Err("Invalid transport status.".into()),
            };
            capabilities.push(CapabilityView {
                work: Work {
                    identity: CapabilityInfo {
                        ticket: num(f[0])?,
                        session: num(f[1])?,
                        generation: num(f[2])?,
                        owner: intent.owner,
                        kind: intent.kind,
                    },
                    intent,
                    operation: num(f[3])?,
                },
                status,
                transport_pending,
            });
        }
        let mut held = vec![];
        for row in unhex(rows[4])?.lines() {
            let (op, p) = row.split_once(' ').ok_or("Incomplete held intent.")?;
            held.push(HeldWork {
                operation: num(op)?,
                intent: intent(p)?,
            });
        }
        let checkpoint = Self {
            session: num(h[2])?,
            next_ticket: num(h[3])?,
            next_operation: num(h[4])?,
            state,
            capabilities,
            requests: parse_requests(&unhex(rows[3])?)?,
            held,
        };
        checkpoint.validate()?;
        Ok(checkpoint)
    }

    fn validate(&self) -> Result<(), String> {
        let mut tickets = BTreeSet::new();
        let mut operations = BTreeSet::new();
        for r in &self.requests {
            if r.operation == 0
                || r.operation >= self.next_operation
                || !operations.insert(r.operation)
            {
                return Err(
                    "Invalid request identity; supply a checkpoint produced by the model.".into(),
                );
            }
            let actual: Vec<_> = self
                .capabilities
                .iter()
                .filter(|v| v.work.operation == r.operation)
                .map(|v| v.work.identity.ticket)
                .collect();
            if actual != r.tickets {
                return Err("Request tickets disagree with checkpoint work.".into());
            }
            if r.accepted.len() > 1 {
                return Err("A durable operation can land only once.".into());
            }
        }
        for v in &self.capabilities {
            let c = &v.work.identity;
            if c.ticket == 0
                || c.ticket >= self.next_ticket
                || !tickets.insert(c.ticket)
                || c.class() != Class::Durable
                || c.owner != 0
                || c.session > self.session
                || !operations.contains(&v.work.operation)
            {
                return Err(
                    "Invalid durable capability; supply a checkpoint produced by the model.".into(),
                );
            }
        }
        let mut held = BTreeSet::new();
        for h in &self.held {
            if h.intent.owner != 0
                || !matches!(h.intent.kind, Kind::Durable(_))
                || !operations.contains(&h.operation)
                || !held.insert(h.operation)
            {
                return Err(
                    "Invalid held durable intent; supply a checkpoint produced by the model."
                        .into(),
                );
            }
        }
        if self.session == u64::MAX || self.next_ticket == 0 || self.next_operation == 0 {
            return Err(
                "Checkpoint identity range is exhausted; start a new session namespace.".into(),
            );
        }
        Ok(())
    }
}
