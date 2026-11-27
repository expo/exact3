//! Optional publication and event exports; each page links the readers it uses.
use crate::{core::data, Entry, Reader, Session};
use exact_game_core::{Outbound, Publish};
use exact_game_session::PublicationReader;
use std::collections::{HashMap, VecDeque};

/// Encoded host value (0), event (1), loss (2), withdrawal (3), refusal (4) or snapshot end (5).
#[derive(Clone, Debug, PartialEq, Eq, exact_game_core::Data)]
pub struct HostRecord {
    pub kind: u8,
    #[data(owned)]
    pub name: String,
    #[data(owned)]
    pub payload: Vec<u8>,
}
impl HostRecord {
    fn new(kind: u8, name: &str, payload: &[u8]) -> Self {
        Self {
            kind,
            name: name.into(),
            payload: payload.into(),
        }
    }
    fn refused(name: &str, field: &str, actual: u32, limit: u32, unit: u8) -> Self {
        let mut payload = vec![unit];
        payload.extend(actual.to_le_bytes());
        payload.extend(limit.to_le_bytes());
        payload.extend(field.as_bytes());
        Self::new(4, name, &payload)
    }
}
fn write(s: &mut Session, queue: &mut VecDeque<HostRecord>, held: &mut Held) -> u32 {
    let mut rows = Vec::new();
    let mut bytes = 4;
    while let Some(mut row) = queue.pop_front() {
        let previous = held.0.get(&row.name).copied().unwrap_or(0);
        let total = held.1 - previous + row.payload.len();
        if row.kind == 0 && total > 262_144 {
            held.2.push(row.name.clone());
            row = HostRecord::refused(&row.name, "<record>", total as u32, 262_144, 0);
        }
        let size = 9 + row.name.len() + row.payload.len();
        if size + 4 > 65_536 {
            row = HostRecord::refused(&row.name, "<packet>", (size + 4) as u32, 65_536, 0);
        }
        let size = 9 + row.name.len() + row.payload.len();
        if bytes + size > 65_536 {
            queue.push_front(row);
            break;
        }
        held.3 |= matches!(row.kind, 0 | 3) && previous > row.payload.len();
        if row.kind == 0 {
            held.1 = total;
            held.0.insert(row.name.clone(), row.payload.len());
        }
        if row.kind == 3 {
            held.1 -= held.0.remove(&row.name).unwrap_or(0);
        }
        bytes += size;
        rows.push(row);
    }
    s.output.clear();
    if !rows.is_empty() {
        s.output = data::encode(&rows);
    }
    0
}
type Held = (HashMap<String, usize>, usize, Vec<String>, bool);
type TakeMessages = fn(&mut Session, &Reader, &mut Vec<HostRecord>) -> u32;
fn live<T>(result: Result<T, exact_game_session::Refusal>) -> T {
    result.unwrap_or_else(|_| panic!("a live publication reader"))
}
/// One page's publication cursor and its separately attached event reader.
#[derive(Default)]
pub struct Bridge {
    publications: Option<PublicationReader>,
    messages: Option<(Reader, TakeMessages)>,
    pending: VecDeque<HostRecord>,
    held: Held,
    omitted: Vec<String>,
    epoch: u64,
}
impl Bridge {
    fn offer(&mut self, rows: &mut Vec<HostRecord>, name: &str, value: Option<&Publish>) {
        self.held.2.retain(|waiting| waiting != name);
        if !self.omitted.iter().any(|omitted| omitted == name) {
            rows.push(if let Some(r) = value.and_then(Publish::refusal) {
                HostRecord::refused(name, &r.0, r.1, r.2, r.3)
            } else {
                let bytes = value.map_or(&[][..], Publish::bytes);
                HostRecord::new(value.map_or(3, |_| 0), name, bytes)
            });
        }
    }
    /// Omits a manifest name without a plain form before any publication is taken.
    pub fn omit(&mut self, s: &mut Session) -> u32 {
        let done = data::decode::<String>(&s.bytes).map(|name| self.omitted.push(name));
        s.done(done.map_err(|error| crate::refusal::bad_input(crate::refusal::decode_error(error))))
    }

    /// Attaches publications only when the page supplied that callback.
    pub fn new(s: &mut Session, publications: bool) -> Self {
        Self {
            publications: publications.then(|| s.shared().publications()),
            ..Self::default()
        }
    }
    /// The current publication history, even while an older packet waits for credit.
    pub fn history(&mut self, s: &mut Session) -> u64 {
        self.publications
            .as_mut()
            .map_or(0, |reader| live(s.shared().publication_history(reader)))
    }
    /// Encodes changed publications, withdrawals and attached events; an unchanged take is empty.
    pub fn take(&mut self, s: &mut Session) -> u32 {
        let epoch = self.history(s);
        let snapshot = epoch != std::mem::replace(&mut self.epoch, epoch);
        if snapshot {
            self.pending.clear();
            self.held = Default::default();
        }
        if !self.pending.is_empty() {
            return write(s, &mut self.pending, &mut self.held);
        }
        let mut rows = Vec::new();
        if let Some(mut reader) = self.publications.take() {
            let done = s.shared().take_publications(&mut reader, &mut |p| {
                self.offer(&mut rows, p.name(), p.value());
            });
            self.publications = Some(reader);
            if done.is_err() {
                return s.done(done);
            }
        }
        if std::mem::take(&mut self.held.3) {
            live(s.shared().read(|sim| {
                for name in std::mem::take(&mut self.held.2) {
                    if let Some(value) = sim.looks().publication(&name) {
                        self.offer(&mut rows, &name, Some(value));
                    }
                }
            }));
        }
        if let Some((reader, take)) = &self.messages {
            let code = take(s, reader, &mut rows);
            if code != 0 {
                return code;
            }
        }
        if snapshot {
            rows.push(HostRecord::new(5, "", &[]));
        }
        self.pending.extend(rows);
        write(s, &mut self.pending, &mut self.held)
    }
}
/// Attaches confirmed events. A publication-only export never links this function.
pub fn bridge_messages(s: &mut Session, bridge: &mut Bridge) -> u32 {
    bridge.messages = Some((s.reader(), take_messages));
    0
}
fn take_messages(s: &mut Session, reader: &Reader, rows: &mut Vec<HostRecord>) -> u32 {
    s.take(reader, &mut |_, unread| {
        if unread.lost != 0 {
            rows.push(HostRecord::new(2, "", &unread.lost.to_le_bytes()));
        }
        for entry in unread.entries {
            if let Entry::Out {
                out: Outbound::Message(m),
                ..
            } = entry
            {
                rows.push(HostRecord::new(1, &m.topic, &m.payload));
            }
        }
    })
}
/// Exports publications and control reconciliation, without event delivery.
#[macro_export]
macro_rules! export_bridge {
    () => {
        $crate::calls! {
            bridge_new(s, publications: bool) -> *mut $crate::Bridge = Box::into_raw(Box::new($crate::Bridge::new(s, publications)));
            bridge_omit(s, reader: &mut $crate::Bridge) -> u32 = reader.omit(s);
            bridge_holding(s) -> u32 = $crate::bridge_holding(s);
            bridge_history(s, reader: &mut $crate::Bridge) -> u64 = reader.history(s);
            bridge_take(s, reader: &mut $crate::Bridge) -> u32 = reader.take(s);
        }
    };
}
/// Exports confirmed messages separately from publications.
#[macro_export]
macro_rules! export_messages {
    () => {
        $crate::calls! {
            messages_attach(s, reader: &mut $crate::Bridge) -> u32 = $crate::bridge_messages(s, reader);
        }
    };
}
/// Returns the world's held and pending inputs for reconciliation after a reset.
pub fn bridge_holding(s: &mut Session) -> u32 {
    let done = s.shared().read(|sim| sim.holding());
    let done = done.map(|held| s.output = data::encode(&held));
    s.done(done)
}

#[cfg(all(test, debug_assertions))]
mod packet_tests {
    use super::*;

    fn packet(payload: usize, seed_after_transfer: bool) {
        let rows = vec![HostRecord::new(0, "packet", &vec![0; payload])];
        let mut session = Session::new(0, 0);
        if seed_after_transfer {
            session.output = data::encode(&rows);
        } else {
            write(&mut session, &mut rows.into(), &mut Default::default());
        }
        assert!(
            session.output.len() <= 65_536,
            "the whole packet is bounded before transfer"
        );
        let rows: Vec<HostRecord> = data::decode(&session.output).unwrap();
        assert_eq!(rows[0].kind, u8::from(payload > 65_517) * 4);
    }

    #[test]
    fn whole_packet_crosses_at_its_limit_and_is_refused_one_byte_over() {
        packet(65_517, false);
        packet(65_518, false);
    }

    #[test]
    fn seeded_packet_limit_checked_after_transfer_is_refused() {
        assert!(std::panic::catch_unwind(|| packet(65_518, true)).is_err());
    }
    fn split(seed: bool) {
        let mut s = Session::new(0, 0);
        let mut held = Default::default();
        let mut queue: VecDeque<_> = (0..16)
            .map(|i| HostRecord::new(0, &i.to_string(), &data::encode(&"x".repeat(4096))))
            .chain([
                HostRecord::new(0, "small", &data::encode(&7u32)),
                HostRecord::new(5, "", &[]),
            ])
            .collect();
        let mut rows = Vec::new();
        while !queue.is_empty() {
            write(&mut s, &mut queue, &mut held);
            rows.extend(data::decode::<Vec<HostRecord>>(&s.output).unwrap());
            if seed {
                queue.clear();
            }
        }
        assert_eq!(
            rows.iter().filter(|r| r.kind == 0).count(),
            17,
            "every queued row crosses"
        );
        assert_eq!(
            rows.last().unwrap().kind,
            5,
            "snapshot ends after its last row"
        );
    }
    #[test]
    fn split_packets_and_the_lost_tail_seed() {
        split(false);
        assert!(std::panic::catch_unwind(|| split(true)).is_err());
    }
    fn aggregate(seed: bool) {
        let mut s = Session::new(0, 0);
        let mut held = Default::default();
        let mut transferred = Vec::new();
        for i in 0..64 {
            let row = HostRecord::new(0, &i.to_string(), &data::encode(&"x".repeat(4096)));
            if seed {
                s.output = data::encode(&vec![row]);
            } else {
                write(&mut s, &mut VecDeque::from([row]), &mut held);
            }
            transferred.extend(data::decode::<Vec<HostRecord>>(&s.output).unwrap());
        }
        let bytes: usize = transferred
            .iter()
            .filter(|r| r.kind == 0)
            .map(|r| r.payload.len())
            .sum();
        assert!(
            bytes <= 262_144,
            "the encoded record is bounded before transfer"
        );
        assert_eq!(transferred.last().unwrap().kind, 4);
        let mut queue =
            VecDeque::from([HostRecord::new(0, "63", &data::encode(&"small".to_owned()))]);
        write(&mut s, &mut queue, &mut held);
        assert_eq!(
            data::decode::<Vec<HostRecord>>(&s.output).unwrap()[0].kind,
            0
        );
        let prior = held.clone();
        let mut queue =
            VecDeque::from([HostRecord::new(0, "63", &data::encode(&"x".repeat(4096)))]);
        write(&mut s, &mut queue, &mut held);
        assert_eq!(
            (held.0, held.1),
            (prior.0, prior.1),
            "refusal retains the last accepted encoding"
        );
    }
    #[test]
    fn aggregate_is_checked_before_transfer_and_later_smaller_values_cross() {
        aggregate(false);
        assert!(std::panic::catch_unwind(|| aggregate(true)).is_err());
    }
}

#[cfg(all(test, debug_assertions))]
#[path = "../tests/deferred/mod.rs"]
mod deferred_tests;
