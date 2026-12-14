//! Typed records a host reads from presentation, outside saved simulation state.
use crate::{data, Data};
use std::{marker::PhantomData, rc::Rc};

#[cfg(debug_assertions)]
mod name_work;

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
#[derive(Clone, Eq)]
pub struct Publish {
    name: &'static str,
    bytes: Rc<[u8]>,
    shape: fn() -> data::Shape,
    refusal: Option<PublicationRefusal>,
    born: u64,
}
impl std::fmt::Debug for Publish {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Publish")
            .field("name", &self.name)
            .field("bytes", &self.bytes)
            .field("refusal", &self.refusal)
            .field("born", &self.born)
            .finish()
    }
}
impl PartialEq for Publish {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.bytes == other.bytes
            && self.refusal == other.refusal
            && self.born == other.born
            && (std::ptr::fn_addr_eq(self.shape, other.shape) || (self.shape)() == (other.shape)())
    }
}

impl Publish {
    /// Encodes a record of the declaration's type.
    pub fn new<T: Data>(name: Publication<T>, value: &T) -> Self {
        let bytes = data::encode(value);
        Self {
            name: name.name,
            refusal: publication_limit(&T::shape(), &bytes),
            shape: T::shape,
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
    type Check = Result<(), PublicationRefusal>;
    fn refused(path: &str, actual: u32, limit: u32, unit: u8) -> PublicationRefusal {
        let path = if path.is_empty() { "<value>" } else { path };
        PublicationRefusal(path.into(), actual, limit, unit)
    }
    fn fields(fields: &[data::Field], r: &mut data::Reader, path: &mut String) -> Check {
        let n = path.len();
        for field in fields {
            if n != 0 {
                path.push('.');
            }
            path.push_str(field.name);
            read(&field.shape, r, path)?;
            path.truncate(n);
        }
        Ok(())
    }
    fn read(shape: &data::Shape, r: &mut data::Reader, path: &mut String) -> Check {
        use data::Shape::*;
        let malformed = |_| refused(path, 0, 0, 2);
        let mut length = |cap, default, unit| {
            let n = r.u32().map_err(malformed)?;
            let limit = if cap == u32::MAX { default } else { cap };
            (n <= limit)
                .then_some(n)
                .ok_or_else(|| refused(path, n, limit, unit))
        };
        let take = |r: &mut data::Reader, n| r.take(n).map(drop).map_err(malformed);
        let integer = |magnitude: u64| {
            (magnitude <= 9_007_199_254_740_991)
                .then_some(())
                .ok_or_else(|| refused(path, 0, 0, 3))
        };
        match shape {
            Bool => r.bool().map(drop).map_err(malformed),
            U8 | I8 => take(r, 1),
            U16 | I16 => take(r, 2),
            U32 | I32 | F32 => take(r, 4),
            F64 => take(r, 8),
            U64 => integer(r.u64().map_err(malformed)?),
            I64 => integer(r.i64().map_err(malformed)?.unsigned_abs()),
            Str(cap) => {
                let n = length(cap.0, 4096, 0)?;
                take(r, n as usize)
            }
            Seq(item, cap) => (0..length(cap.0, 256, 1)?).try_for_each(|_| read(item, r, path)),
            Array(item, n) => (0..*n).try_for_each(|_| read(item, r, path)),
            Option(item) => match r.bool().map_err(malformed)? {
                true => read(item, r, path),
                false => Ok(()),
            },
            Record(record) => fields(&record.fields, r, path),
            Enum(e) => {
                let tag = r.u32().map_err(malformed)?;
                let variant = e
                    .variants
                    .iter()
                    .find(|variant| variant.tag == tag)
                    .ok_or_else(|| refused(path, 0, 0, 2))?;
                fields(&variant.fields, r, path)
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
    /// Whether a name remains published, by one lookup among the names.
    pub fn has_publication(&self, name: &str) -> bool {
        self.publication(name).is_some()
    }
    pub fn read_publication<T: Data>(&self, key: Publication<T>) -> Result<Option<T>, String> {
        let Some(value) = self.publication(key.name) else {
            return Ok(None);
        };
        let (name, requested) = key.shape();
        let published = (value.shape)();
        if published != requested {
            return Err(format!(
                "publication `{name}` holds {published:?}, requested {requested:?}; fix: use the publisher's Publication declaration"
            ));
        }
        data::decode(value.bytes()).map(Some).map_err(|why| {
            format!("cannot decode publication `{name}` as {published:?}: {why}; fix: make the Data decoder match the encoder")
        })
    }

    /// The latest value of a name without walking other publications.
    pub fn publication(&self, name: &str) -> Option<&Publish> {
        let rows = self.publication_rows()?;
        rows.names.get(name).map(|at| &rows.values[at])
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

/// Publication names to their places, kept sorted by name for lookup. A name is
/// a type's declared `&'static str`, so a game has few; a sorted list links no
/// hash table into a page.
#[derive(Clone, Default)]
pub struct Names(
    Vec<(&'static str, usize)>,
    #[cfg(debug_assertions)] name_work::Work,
);

#[cfg(not(debug_assertions))]
impl Names {
    pub fn get(&self, name: &str) -> Option<usize> {
        self.find(name).ok().map(|i| self.0[i].1)
    }

    pub fn insert(&mut self, name: &'static str, at: usize) {
        match self.find(name) {
            Ok(i) => self.0[i].1 = at,
            Err(i) => self.0.insert(i, (name, at)),
        }
    }

    pub fn remove(&mut self, name: &str) -> Option<usize> {
        self.find(name).ok().map(|i| self.0.remove(i).1)
    }

    pub fn reserve(&mut self, additional: usize) {
        self.0.reserve(additional);
    }

    fn find(&self, name: &str) -> Result<usize, usize> {
        self.0.binary_search_by(|(held, _)| (*held).cmp(name))
    }
}

/// The publication list's projection. Names are used only for lookup;
/// iteration follows the declaration vector and the ordered change log.
#[derive(Clone, Default)]
struct Rows {
    values: Vec<Publish>,
    names: Names,
    log: Vec<(u64, PublicationChange)>,
    pending: Vec<Pending>,
}
impl Rows {
    pub fn record(&mut self, serial: u64, mut change: PublicationChange) {
        if let Some(value) = &mut change.value {
            if let Some(at) = self.names.get(change.name) {
                value.born = self.values[at].born;
                self.values[at] = value.clone();
            } else {
                value.born = serial;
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
                Pending::Set(slot) => {
                    let value = looks.projected_value(slot);
                    PublicationChange::stated(value.downcast_ref::<Published>().unwrap().0.clone())
                }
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
        let unsigned = Publication::named("unsigned");
        assert_eq!(
            Publish::new(unsigned, &9_007_199_254_740_991u64).refusal(),
            None
        );
        for n in [9_007_199_254_740_992, u64::MAX] {
            assert_eq!(
                Publish::new(unsigned, &n).refusal(),
                Some(&PublicationRefusal("<value>".into(), 0, 0, 3))
            );
        }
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
    fn a_variant_reports_the_failing_field_after_its_siblings() {
        #[derive(Clone, Data)]
        enum Panel {
            Empty,
            Open { first: Payload, last: Payload },
        }
        let row = |n| Payload {
            items: vec![0; n],
            text: String::new(),
        };
        let panel = |n| Panel::Open {
            first: row(256),
            last: row(n),
        };
        let name = Publication::named("panel");
        assert_eq!(Publish::new(name, &Panel::Empty).refusal(), None);
        assert_eq!(Publish::new(name, &panel(256)).refusal(), None);
        assert_eq!(
            Publish::new(name, &panel(257)).refusal(),
            Some(&PublicationRefusal("last.items".into(), 257, 256, 1))
        );
        let mut bytes = data::encode(&panel(0));
        bytes.pop();
        assert_eq!(
            publication_limit(&Panel::shape(), &bytes),
            Some(PublicationRefusal("last.text".into(), 0, 0, 2))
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
