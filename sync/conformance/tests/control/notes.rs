use std::collections::BTreeMap;

use super::wire::{write_text, Kind, Reader};
use super::{Boundary, Limits};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(super) enum Reason {
    TitleTooLong = 1,
    Missing = 2,
    Exists = 3,
    Malformed = 4,
    Exhausted = 5,
    BodyTooLong = 6,
    Full = 7,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Row {
    title: String,
    body: String,
}

impl Row {
    pub(super) fn write(&self, bytes: &mut Vec<u8>) {
        write_text(bytes, &self.title);
        write_text(bytes, &self.body);
    }
}

enum Operation<'a> {
    Add(&'a str),
    Replace(&'a str),
    Remove,
    Append(&'a str),
}

impl<'a> Operation<'a> {
    fn read(bytes: &'a [u8]) -> Option<(&'a str, Self)> {
        let mut reader = Reader::new(bytes);
        let tag = reader.byte()?;
        let key = reader.text(1, 128)?;
        let operation = match tag {
            0 => Self::Add(reader.text(0, 4_096)?),
            1 => Self::Replace(reader.text(0, 4_096)?),
            2 => Self::Remove,
            3 => Self::Append(reader.text(0, 4_096)?),
            _ => return None,
        };
        reader.end()?;
        Some((key, operation))
    }
}

pub(super) enum Change<'a> {
    Put(&'a str, Row),
    Remove(&'a str),
}

pub(super) enum Effect<'a> {
    Refused(Reason),
    Unchanged,
    Changed(Change<'a>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Live {
    row: Row,
    position: u64,
}

pub(super) type Image<'a> = (&'a str, Option<&'a Row>);

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Collection {
    live: BTreeMap<String, Live>,
    removed: BTreeMap<String, u64>,
    floor: u64,
}

impl Collection {
    /// Decide the Notes rule without modifying the collection (LLP 1203.000 §5.3).
    pub(super) fn apply<'a>(
        &self,
        bytes: &'a [u8],
        rows: u16,
        counts: Option<&mut Boundary>,
    ) -> Effect<'a> {
        use Effect::{Changed, Refused, Unchanged};

        let Some((key, operation)) = Operation::read(bytes) else {
            return Refused(Reason::Malformed);
        };
        let live = self.live.get(key);
        match operation {
            Operation::Add(title) => {
                if title.len() > 64 {
                    return Refused(Reason::TitleTooLong);
                }
                if live.is_some() {
                    return Refused(Reason::Exists);
                }
                if let Some(counts) = counts {
                    counts.observe(self.live.len() as u64 + 1, rows);
                }
                if self.live.len() >= usize::from(rows) {
                    return Refused(Reason::Full);
                }
                Changed(Change::Put(
                    key,
                    Row {
                        title: title.into(),
                        body: String::new(),
                    },
                ))
            }
            Operation::Replace(title) => {
                if title.len() > 64 {
                    return Refused(Reason::TitleTooLong);
                }
                let Some(Live { row, .. }) = live else {
                    return Refused(Reason::Missing);
                };
                if title == row.title {
                    return Unchanged;
                }
                Changed(Change::Put(
                    key,
                    Row {
                        title: title.into(),
                        body: row.body.clone(),
                    },
                ))
            }
            Operation::Remove => {
                if live.is_none() {
                    return Unchanged;
                }
                Changed(Change::Remove(key))
            }
            Operation::Append(text) => {
                let Some(Live { row, .. }) = live else {
                    return Refused(Reason::Missing);
                };
                if text.is_empty() {
                    return Unchanged;
                }
                if row.body.len() + text.len() > 256 {
                    return Refused(Reason::BodyTooLong);
                }
                let mut body = row.body.clone();
                body.push_str(text);
                Changed(Change::Put(
                    key,
                    Row {
                        title: row.title.clone(),
                        body,
                    },
                ))
            }
        }
    }

    /// Stamp the change and keep at most GONE removals (LLP 1203.000 §5.4).
    pub(super) fn record(
        &mut self,
        change: Change<'_>,
        position: u64,
        gone: u16,
        counts: Option<&mut Boundary>,
    ) {
        match change {
            Change::Put(key, row) => {
                self.removed.remove(key);
                self.live.insert(key.into(), Live { row, position });
            }
            Change::Remove(key) => {
                self.live.remove(key);
                self.removed.insert(key.into(), position);
                if let Some(counts) = counts {
                    counts.observe(self.removed.len() as u64, gone);
                }
                // One removal can add only one entry to a previously bounded map.
                if self.removed.len() <= usize::from(gone) {
                    return;
                }
                if let Some((key, position)) =
                    self.removed.iter().min_by_key(|(_, position)| *position)
                {
                    let key = key.clone();
                    self.floor = *position;
                    self.removed.remove(&key);
                }
            }
        }
    }

    /// Select the images owed at this base (LLP 1203.000 §5.5, Answering).
    pub(super) fn images(
        &self,
        base: u64,
        limits: Limits,
        owed_over: Option<&mut usize>,
    ) -> (Kind, Vec<Image<'_>>) {
        if base >= self.floor {
            let live = self
                .live
                .iter()
                .filter(|(_, live)| live.position > base)
                .map(|(key, live)| (key.as_str(), Some(&live.row)));
            let removed = self
                .removed
                .iter()
                .filter(|(_, position)| **position > base)
                .map(|(key, _)| (key.as_str(), None));
            let mut owed = live.chain(removed);
            let mut images: Vec<_> = owed.by_ref().take(usize::from(limits.rows)).collect();
            if owed.next().is_none() {
                images.sort_unstable_by(|(left, _), (right, _)| {
                    left.as_bytes().cmp(right.as_bytes())
                });
                return (Kind::Changes, images);
            }
            if let Some(count) = owed_over {
                *count += 1;
            }
        }

        let live = self
            .live
            .iter()
            .map(|(key, live)| (key.as_str(), Some(&live.row)));
        (Kind::Whole, live.collect())
    }
}
