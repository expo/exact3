//! Typed records a host reads from presentation, outside saved simulation state.
use crate::{data, Data};
use std::{collections::HashMap, marker::PhantomData, rc::Rc};

/// A declared host record's name and type. Use the same declaration for the
/// publication and the build's exported shape.
pub struct Publication<T> {
    name: &'static str,
    marker: PhantomData<fn() -> T>,
}
impl<T> Copy for Publication<T> {}
impl<T> Clone for Publication<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: Data> Publication<T> {
    /// Declares one name for a record type; names must be distinct within a game.
    pub const fn named(name: &'static str) -> Self {
        Self {
            name,
            marker: PhantomData,
        }
    }
    /// The host's name and canonical shape, for a build's sidecar.
    pub fn shape(self) -> (&'static str, data::Shape) {
        (self.name, T::shape())
    }
}

/// The latest canonical record of a declared name. State it with
/// `GlobalOut::look` from saved state; it is never a message, save or hash input.
/// An entity writer cannot be used as a global writer:
/// ```compile_fail
/// use exact_game_core::*;
/// fn entity(out: &mut Out<'_>) {
///     GlobalOut::look(out, Publish::new(Publication::<u32>::named("hud"), &1));
/// }
/// ```
/// ```
/// use exact_game_core::*;
/// fn global(out: &mut GlobalOut<'_>) {
///     out.look(Publish::new(Publication::<u32>::named("hud"), &1));
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publish {
    name: &'static str,
    bytes: Rc<[u8]>,
    refusal: Option<PublicationRefusal>,
    born: u64,
}
impl Publish {
    /// Encodes a record of the declaration's type. A scope that does not rerun
    /// calls none of this; byte equality decides whether a rerun changed it.
    pub fn new<T: Data>(name: Publication<T>, value: &T) -> Self {
        let bytes = data::encode(value);
        Self {
            name: name.name,
            refusal: publication_limit(&T::shape(), &bytes),
            bytes: bytes.into(),
            born: 0,
        }
    }
    /// The declared name, which the host's sidecar gives a shape.
    pub fn name(&self) -> &'static str {
        self.name
    }
    /// The presentation serial at which this current publication began.
    pub fn born(&self) -> u64 {
        self.born
    }
    /// Canonical `Data` bytes, decoded with the declaration's shape.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// The capacity this value exceeds before a page boundary.
    pub fn refusal(&self) -> Option<&PublicationRefusal> {
        self.refusal.as_ref()
    }
}

/// A field over capacity: unit 0 is bytes, 1 is items, 2 is malformed data, and 3 is an integer outside the plain range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicationRefusal(pub Rc<str>, pub u32, pub u32, pub u8);

fn publication_limit(shape: &data::Shape, bytes: &[u8]) -> Option<PublicationRefusal> {
    fn refused(path: &str, actual: u32, limit: u32, unit: u8) -> PublicationRefusal {
        let path = if path.is_empty() { "<value>" } else { path };
        PublicationRefusal(path.into(), actual, limit, unit)
    }
    fn below(
        shape: &data::Shape,
        r: &mut data::Reader,
        path: &mut String,
        field: &str,
    ) -> Result<(), PublicationRefusal> {
        let n = path.len();
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(field);
        let done = read(shape, r, path);
        path.truncate(n);
        done
    }
    fn read(
        shape: &data::Shape,
        r: &mut data::Reader,
        path: &mut String,
    ) -> Result<(), PublicationRefusal> {
        use data::Shape::*;
        let take =
            |r: &mut data::Reader, n| r.take(n).map(drop).map_err(|_| refused(path, 0, 0, 2));
        match shape {
            Bool => r.bool().map(drop).map_err(|_| refused(path, 0, 0, 2)),
            U8 | I8 => take(r, 1),
            U16 | I16 => take(r, 2),
            U32 | I32 | F32 => take(r, 4),
            F64 => take(r, 8),
            U64 | I64 => {
                let value = r.u64().map_err(|_| refused(path, 0, 0, 2))?;
                let magnitude = if matches!(shape, I64) {
                    (value as i64).unsigned_abs()
                } else {
                    value
                };
                (magnitude <= 9_007_199_254_740_991)
                    .then_some(())
                    .ok_or_else(|| refused(path, 0, 0, 3))
            }
            Str(cap) => {
                let n = r.u32().map_err(|_| refused(path, 0, 0, 2))?;
                let limit = if cap.0 == u32::MAX { 4096 } else { cap.0 };
                (n <= limit)
                    .then_some(())
                    .ok_or_else(|| refused(path, n, limit, 0))?;
                take(r, n as usize)
            }
            Seq(item, cap) => {
                let n = r.u32().map_err(|_| refused(path, 0, 0, 2))?;
                let limit = if cap.0 == u32::MAX { 256 } else { cap.0 };
                (n <= limit)
                    .then_some(())
                    .ok_or_else(|| refused(path, n, limit, 1))?;
                (0..n).try_for_each(|_| read(item, r, path))
            }
            Array(item, n) => (0..*n).try_for_each(|_| read(item, r, path)),
            Option(item) => match r.bool().map_err(|_| refused(path, 0, 0, 2))? {
                true => read(item, r, path),
                false => Ok(()),
            },
            Record(record) => record
                .fields
                .iter()
                .try_for_each(|field| below(&field.shape, r, path, field.name)),
            Enum(e) => {
                let tag = r.u32().map_err(|_| refused(path, 0, 0, 2))?;
                e.variants
                    .iter()
                    .find(|variant| variant.tag == tag)
                    .ok_or_else(|| refused(path, 0, 0, 2))?
                    .fields
                    .iter()
                    .try_for_each(|field| below(&field.shape, r, path, field.name))
            }
        }
    }
    let mut reader = data::Reader::new(bytes);
    let mut path = String::new();
    read(shape, &mut reader, &mut path)
        .and_then(|()| reader.finish().map_err(|_| refused(&path, 0, 0, 2)))
        .err()
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Published(pub Publish);
crate::components! { looks: [Published] }

impl crate::Looks {
    fn publication_rows(&self) -> Option<&Rows> {
        self.projection.as_ref()?.state.any().downcast_ref()
    }
    /// Every current publication, for attachment or a reader behind the log.
    pub fn publications(&self) -> impl Iterator<Item = &Publish> {
        self.publication_rows()
            .into_iter()
            .flat_map(|rows| rows.values.iter())
    }
    /// Changes of `publish::list()` alone; reconcile all names after `starts_over`.
    pub fn publication_changes(&self, since: u64) -> impl Iterator<Item = &PublicationChange> {
        self.publication_rows().into_iter().flat_map(move |rows| {
            let from = rows.log.partition_point(|(serial, _)| *serial <= since);
            rows.log[from..].iter().map(|(_, value)| value)
        })
    }
    /// Whether a name remains published, in expected constant lookup work.
    pub fn has_publication(&self, name: &str) -> bool {
        self.publication(name).is_some()
    }
    /// The latest value of a name without walking other publications.
    pub fn publication(&self, name: &str) -> Option<&Publish> {
        let rows = self.publication_rows()?;
        rows.names.get(name).map(|&at| &rows.values[at])
    }
}
pub(crate) fn attach(looks: &mut crate::Looks) {
    use crate::Component;
    looks
        .projection
        .get_or_insert_with(|| crate::looks::Projected {
            look: Published::ID,
            state: Box::<Rows>::default(),
        });
}

/// A publication's latest bytes, or its withdrawal. A later value of the same
/// name starts a new publication even when its bytes equal the withdrawn value.
#[derive(Clone)]
pub struct PublicationChange {
    pub(crate) name: &'static str,
    pub(crate) value: Option<Publish>,
}
impl PublicationChange {
    /// The declared name, retained for a withdrawal after its value is gone.
    pub fn name(&self) -> &'static str {
        self.name
    }
    /// The current record, or `None` when the host must remove its value.
    pub fn value(&self) -> Option<&Publish> {
        self.value.as_ref()
    }
    /// Canonical bytes of the current record, or `None` for a withdrawal.
    pub fn bytes(&self) -> Option<&[u8]> {
        self.value().map(Publish::bytes)
    }
    /// A withdrawal for a name the reader previously held.
    pub fn withdrawn(name: &'static str) -> Self {
        Self { name, value: None }
    }
    /// A current record, borrowed by each host callback during delivery.
    pub fn stated(value: Publish) -> Self {
        Self {
            name: value.name,
            value: Some(value),
        }
    }
}

#[derive(Clone)]
enum Pending {
    Set(usize),
    Remove(&'static str),
}

/// The publication list's projection. Hash tables are used only for lookup;
/// iteration follows the declaration vector and the ordered change log.
#[derive(Clone, Default)]
struct Rows {
    values: Vec<Publish>,
    names: HashMap<&'static str, usize>,
    log: Vec<(u64, PublicationChange)>,
    pending: Vec<Pending>,
}
impl Rows {
    pub fn record(&mut self, serial: u64, mut change: PublicationChange) {
        if let Some(value) = &mut change.value {
            value.born = self
                .names
                .get(change.name)
                .map_or(serial, |&at| self.values[at].born);
            if let Some(&at) = self.names.get(change.name) {
                self.values[at] = value.clone();
            } else {
                self.names.insert(change.name, self.values.len());
                self.values.push(value.clone());
            }
        } else if let Some(at) = self.names.remove(change.name) {
            self.values.swap_remove(at);
            if let Some(moved) = self.values.get(at) {
                self.names.insert(moved.name, at);
            }
        }
        self.log.push((serial, change));
    }
}

impl crate::looks::Projection for Rows {
    fn copy(&self) -> Box<dyn crate::looks::Projection> {
        Box::new(self.clone())
    }
    fn any(&self) -> &dyn std::any::Any {
        self
    }
    fn begin(&mut self, serial: u64) {
        let forgotten = self.log.partition_point(|(at, _)| *at + 1 < serial);
        self.log.drain(..forgotten);
    }
    fn prepare(&mut self) {
        self.pending.clear();
    }
    fn reserve(&mut self) {
        self.values.reserve(self.pending.len());
        self.names.reserve(self.pending.len());
        self.log.reserve(self.pending.len());
    }
    fn record(&mut self, slot: usize, removed: Option<&dyn std::any::Any>) {
        self.pending.push(match removed {
            Some(value) => Pending::Remove(value.downcast_ref::<Published>().unwrap().0.name()),
            None => Pending::Set(slot),
        });
    }
    fn publish(&mut self, looks: &crate::Looks, serial: u64) {
        for i in 0..self.pending.len() {
            let change = match self.pending[i] {
                Pending::Set(slot) => PublicationChange::stated(
                    looks
                        .projected_value(slot)
                        .downcast_ref::<Published>()
                        .unwrap()
                        .0
                        .clone(),
                ),
                Pending::Remove(name) => PublicationChange::withdrawn(name),
            };
            self.record(serial, change);
        }
        self.pending.clear();
    }
}

#[cfg(all(test, debug_assertions))]
mod limit_tests {
    use super::*;

    #[derive(Clone, Data)]
    struct Payload {
        #[data(owned)]
        items: Vec<u8>,
        #[data(owned)]
        text: String,
    }

    fn check(value: Payload, field: &str, unit: u8, seed_after_transfer: bool) {
        let publication = Publish::new(Publication::named("hud"), &value);
        let refusal = publication.refusal();
        let transferred = if seed_after_transfer || refusal.is_none() {
            publication.bytes().to_vec()
        } else {
            Vec::new()
        };
        assert!(
            transferred.is_empty(),
            "the value is refused before transfer"
        );
        let refusal = refusal.unwrap();
        assert_eq!((&*refusal.0, refusal.3), (field, unit));
    }

    #[test]
    fn integer_limits_name_the_field_before_transfer() {
        #[derive(Clone, Copy, Data)]
        struct Wallet {
            coins: i64,
        }
        for value in [-9_007_199_254_740_991, 9_007_199_254_740_991] {
            assert!(
                Publish::new(Publication::named("wallet"), &Wallet { coins: value })
                    .refusal()
                    .is_none()
            );
        }
        for value in [i64::MIN, -9_007_199_254_740_992, 9_007_199_254_740_992] {
            let p = Publish::new(Publication::named("wallet"), &Wallet { coins: value });
            assert_eq!(p.refusal().map(|r| (&*r.0, r.3)), Some(("coins", 3)));
        }
        assert!(Publish::new(Publication::named("unsigned"), &u64::MAX)
            .refusal()
            .is_some());
    }

    #[test]
    fn default_publication_capacities_hold_nested_fields_at_their_limits() {
        let publication = Publish::new(
            Publication::named("hud"),
            &Payload {
                items: vec![0; 256],
                text: "x".repeat(4096),
            },
        );
        assert_eq!(publication.refusal(), None);
        check(
            Payload {
                items: vec![0; 257],
                text: String::new(),
            },
            "items",
            1,
            false,
        );
        check(
            Payload {
                items: Vec::new(),
                text: "x".repeat(4097),
            },
            "text",
            0,
            false,
        );
    }

    #[test]
    fn seeded_limit_checked_after_transfer_is_refused() {
        let value = Payload {
            items: vec![0; 257],
            text: String::new(),
        };
        assert!(std::panic::catch_unwind(|| check(value, "items", 1, true)).is_err());
    }
}
