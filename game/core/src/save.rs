//! The world's hash, and a durable save (LLP 1183 D5; LLP 1183.000 F6;
//! LLP 1183.003 T2).
//!
//! A save is a header that names its schema (the identity, the tick rate, the id of
//! the chance mix, and every component, field and variant by id and tag), then the
//! saved state packed with no tag on any row. A release reads it without names.
//! Neither the hash nor a save depends on the rows a page holds: a save written at
//! one page size loads at the other.
//! No landed save used `CONTENT` before this layout: clip libraries were `PACKED`,
//! which a content registration refuses by name.

use crate::chance::CHANCE_ID;
use crate::data::{Data, DecodeError, Hasher, Reader, Shape, Wire, Writer};
use crate::hier::LinkRule;
use crate::input::Pending;
use crate::outbox::{Cue, Message};
use crate::registry::{Registration, Schema, SimError};
use crate::sim::{Calls, Game, Identity, Sim};
use crate::world::World;
use exact_game_store::{At, Component, Entity, Fault, Store};
use std::borrow::Cow;
use std::fmt;
use std::panic::Location;
use std::rc::Rc;

mod lz;

const MAGIC: &[u8; 8] = b"EXACT3GS";
/// The format's version. It names the hash too: a save holds the digest of what
/// was emitted, which continues under the hash that made it and no other.
const VERSION: u32 = 5;
/// How a column or a resource is stored in a save: every present row, packed in
/// entity order.
const PACKED: u8 = 0;
/// A content resource: its digest is in the entry and its value section is empty.
const CONTENT: u8 = 1;
/// A packed column or resource section stored in LZ4-block compact form.
const COMPACT: u8 = 2;

/// Why a save was refused.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(not(all(target_arch = "wasm32", not(debug_assertions))), derive(Debug))]
pub enum LoadError {
    /// A content initialiser or a pending content edit was refused.
    Content(crate::data::refusal::Fragment),
    #[doc = "The bytes are not a save of this engine."]
    NotASave,
    #[doc = "The save's format version is not the one this build reads."]
    Version { saved: u32 },
    #[doc = "The save was made under another chance mix."]
    Chance { saved: u64, current: u64 },
    #[doc = "The save holds a component this game does not register."]
    UnknownComponent { id: u64 },
    #[doc = "The save holds a resource this game does not register."]
    UnknownResource { id: u64 },
    #[doc = "The header names one resource more than once."]
    DuplicateResource { id: u64 },
    #[doc = "A content resource has bytes in its value section."]
    ContentSection { id: u64 },
    #[doc = "The save holds state of a capability this game does not register."]
    UnknownCapability { name: String },
    #[doc = "The save names one capability more than once."]
    DuplicateCapability { name: String },
    #[doc = "A column or resource is stored in a form this build does not read."]
    UnknownStorage { id: u64, storage: u8 },
    #[doc = "A resource changed between ordinary saved state and immutable content."]
    ResourceClass {
        id: u64,
        name: &'static str,
        saved_content: bool,
    },
    #[doc = "The save was made at another tick rate."]
    Mismatch {
        what: &'static str,
        saved: u32,
        current: u32,
    },
    #[doc = "A content resource differs from the one that wrote the save."]
    ContentMismatch {
        id: u64,
        name: &'static str,
        saved: u64,
        current: u64,
    },
    #[doc = "The game's registration is refused."]
    Registration(SimError),
    #[doc = "A section does not decode."]
    Decode(DecodeError),
    #[doc = "A relation row breaks a rule of the parent relation at this entity."]
    Links { entity: Entity, rule: LinkRule },
}

impl From<DecodeError> for LoadError {
    fn from(error: DecodeError) -> LoadError {
        LoadError::Decode(error)
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Content(e) => crate::content::display(e, f),
            Self::NotASave => f.write_str("the bytes are not a save of this engine"),
            Self::Version { saved } => write!(f, "the save's format is version {saved}; this build reads {VERSION}"),
            Self::Chance { saved, current } => write!(f, "the save was made under chance mix {saved:#018x}; this build's is {current:#018x}"),
            Self::UnknownComponent { id } => write!(f, "the save holds component {id:#018x}, which this game does not register; register its list, or migrate the save"),
            Self::UnknownResource { id } => write!(f, "the save holds resource {id:#018x}, which this game does not register"),
            Self::DuplicateResource { id } => write!(f, "the save's header names resource {id:#018x} twice; write each resource once"),
            Self::ContentSection { id } => write!(f, "the content resource {id:#018x} has a non-empty value section; write its digest in the header and leave its section empty"),
            Self::UnknownCapability { name } => write!(f, "the save holds state of the capability `{name}`, which this game does not register"),
            Self::DuplicateCapability { name } => write!(f, "the save names capability `{name}` twice; write each capability once"),
            Self::UnknownStorage { id, storage } => write!(f, "{id:#018x} is stored in form {storage}, which this build does not read"),
            Self::ResourceClass { id: _, name, saved_content } => {
                let (saved, current) = if *saved_content { ("content", "an ordinary resource") } else { ("an ordinary resource", "content") };
                write!(f, "the resource `{name}` is {saved} in the save and {current} in this build; register it as content in both builds, or migrate the save")
            }
            Self::Mismatch { what, saved, current } => write!(f, "the save's {what} is {saved}; the game registers {current}"),
            Self::ContentMismatch { id: _, name, saved, current } => write!(f, "the content `{name}` has digest {current:#018x}, but the save names {saved:#018x}; use the content that wrote the save, or start a new game"),
            Self::Registration(error) => error.fmt(f),
            Self::Decode(error) => error.fmt(f),
            Self::Links { entity, rule } => write!(f, "the save's parent relation is broken at {entity}: {rule}; a save this engine wrote holds no such row"),
        }
    }
}

impl std::error::Error for LoadError {}

/// Metadata read by the same reader that loads a save; no world is constructed.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveHeader {
    pub identity: Identity,
    /// Content resources as `(id, digest)`, in id order.
    pub content: Vec<(u64, u64)>,
    pub description: crate::Description,
    pub tick: crate::Tick,
    pub seed: u64,
    pub arguments: Vec<u8>,
}

/// One column or resource of a save's header.
pub(crate) struct Entry {
    pub id: u64,
    pub shape: Option<Shape>,
    pub digest: Option<u64>,
    pub compact: bool,
}

impl Entry {
    pub(crate) fn shape(&self) -> &Shape {
        self.shape.as_ref().expect("a packed entry has a shape")
    }
}

/// A save taken apart: its header, and each section's bytes.
pub(crate) struct Parsed<'a> {
    pub version: u32,
    pub identity: Identity,
    pub hz: u32,
    pub args_shape: Shape,
    pub columns: Vec<Entry>,
    pub resources: Vec<Entry>,
    pub tick: u64,
    pub seed: u64,
    pub args: &'a [u8],
    pub content_args: &'a [u8],
    pub allocator: &'a [u8],
    pub column_rows: Vec<Cow<'a, [u8]>>,
    pub resource_values: Vec<Cow<'a, [u8]>>,
    pub input: &'a [u8],
    pub messages: &'a [u8],
    pub cues: &'a [u8],
    pub digest: u64,
    pub capabilities: Vec<(&'a str, &'a [u8])>,
}

impl<'a> Parsed<'a> {
    #[inline(never)]
    fn read_entries_counted<const SCAN: bool>(
        r: &mut Reader<'a>,
        content: bool,
        work: &mut impl FnMut(),
    ) -> Result<Vec<Entry>, LoadError> {
        let at = r.position();
        let count = r.count()?;
        if count > r.rest().len() / 9 {
            return Err(DecodeError::Invalid {
                at,
                what: "a count whose entries fit in the remaining bytes",
            }
            .into());
        }
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let (id, storage) = (r.u64()?, r.u8()?);
            let (shape, digest, compact) = match storage {
                PACKED => (Some(Shape::decode(r)?), None, false),
                COMPACT => (Some(Shape::decode(r)?), None, true),
                CONTENT if content => (None, Some(r.u64()?), false),
                _ => return Err(LoadError::UnknownStorage { id, storage }),
            };
            if content {
                let duplicate = if SCAN {
                    entries.iter().any(|entry: &Entry| {
                        work();
                        entry.id == id
                    })
                } else if let Some(previous) = entries.last() {
                    work();
                    if previous.id > id {
                        return Err(DecodeError::Invalid { at: r.position(), what: "resources in increasing id order; write each resource once in id order" }.into());
                    }
                    previous.id == id
                } else {
                    false
                };
                if duplicate {
                    return Err(LoadError::DuplicateResource { id });
                }
            }
            entries.push(Entry {
                id,
                shape,
                digest,
                compact,
            });
        }
        Ok(entries)
    }

    #[inline(never)]
    fn read_sections(
        r: &mut Reader<'a>,
        entries: &[Entry],
    ) -> Result<Vec<Cow<'a, [u8]>>, LoadError> {
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let raw = r.bytes()?;
            if entry.compact {
                out.push(Cow::Owned(lz::decompress(raw)?));
            } else {
                out.push(Cow::Borrowed(raw));
            }
        }
        Ok(out)
    }

    /// What every save begins with: its version and the identity of the game that
    /// wrote it; refuses bytes that are not a save of a version this build reads.
    fn head(r: &mut Reader<'a>) -> Result<(u32, Identity), LoadError> {
        if r.take(MAGIC.len()).ok() != Some(MAGIC) {
            return Err(LoadError::NotASave);
        }
        let saved = r.u32()?;
        if !(3..=VERSION).contains(&saved) {
            return Err(LoadError::Version { saved });
        }
        Ok((saved, Identity::decode(r)?))
    }

    #[inline(never)]
    pub fn read(bytes: &'a [u8]) -> Result<Parsed<'a>, LoadError> {
        Self::read_counted::<false>(bytes, &mut || {})
    }

    fn read_registered(bytes: &'a [u8], _schema: &Schema) -> Result<Parsed<'a>, LoadError> {
        #[cfg(all(test, debug_assertions))]
        {
            let work = &_schema.registration.load_work;
            let mut count = || work.order.set(work.order.get() + 1);
            if work.scan_order {
                return Self::read_counted::<true>(bytes, &mut count);
            }
            Self::read_counted::<false>(bytes, &mut count)
        }
        #[cfg(not(all(test, debug_assertions)))]
        Self::read(bytes)
    }

    fn read_counted<const SCAN: bool>(
        bytes: &'a [u8],
        work: &mut impl FnMut(),
    ) -> Result<Parsed<'a>, LoadError> {
        let r = &mut Reader::new(bytes);
        let (saved, identity) = Self::head(r)?;
        let (hz, chance) = (r.u32()?, r.u64()?);
        if chance != CHANCE_ID {
            return Err(LoadError::Chance {
                saved: chance,
                current: CHANCE_ID,
            });
        }
        let args_shape = Shape::decode(r)?;
        let columns = Self::read_entries_counted::<SCAN>(r, false, work)?;
        let resources = Self::read_entries_counted::<SCAN>(r, true, work)?;
        let (tick, seed, args) = (r.u64()?, r.u64()?, r.bytes()?);
        let content_args = if resources.iter().any(|entry| entry.digest.is_some()) {
            r.bytes()?
        } else {
            args
        };
        let allocator = r.bytes()?;
        let column_rows = Self::read_sections(r, &columns)?;
        let resource_values = Self::read_sections(r, &resources)?;
        if let Some((entry, _)) = resources
            .iter()
            .zip(&resource_values)
            .find(|(entry, value)| entry.digest.is_some() && !value.is_empty())
        {
            return Err(LoadError::ContentSection { id: entry.id });
        }
        let (input, messages, cues, digest) = (r.bytes()?, r.bytes()?, r.bytes()?, r.u64()?);
        let mut capabilities = Vec::new();
        for _ in 0..r.count()? {
            let name = r.str()?;
            if capabilities.iter().any(|(previous, _)| *previous == name) {
                return Err(LoadError::DuplicateCapability {
                    name: name.to_string(),
                });
            }
            capabilities.push((name, r.bytes()?));
        }
        r.finish()?;
        Ok(Parsed {
            version: saved,
            identity,
            hz,
            args_shape,
            columns,
            resources,
            tick,
            seed,
            args,
            content_args,
            allocator,
            column_rows,
            resource_values,
            input,
            messages,
            cues,
            digest,
            capabilities,
        })
    }
}

fn digest(scratch: &mut Writer, write: impl FnOnce(&mut Writer)) -> u64 {
    scratch.clear();
    write(scratch);
    let mut hash = Hasher::new();
    hash.bytes(scratch.as_bytes());
    hash.finish()
}

fn settle_queued(
    calls: Calls,
    bytes: &mut Vec<u8>,
    wire: &Wire,
    evolved: bool,
) -> Result<Rc<dyn std::any::Any>, DecodeError> {
    // After the selected steps, equal layouts retain their bytes verbatim;
    // evolvable layouts pass through the arguments' codec. A reported load
    // carries that layout decision across its shape conversion to current bytes.
    let args = (calls.args)(bytes, wire)?;
    if evolved {
        let mut w = Writer::new();
        (calls.encode_args)(&*args, &mut w);
        *bytes = w.into_bytes();
    }
    Ok(args)
}

impl Sim {
    /// The identity of the game that wrote a save, read as `load` reads it and
    /// nothing past it, so a host refuses another game's save before a world is
    /// made. Refuses bytes that are not a save of a version this build reads.
    #[inline]
    pub fn identity_of(bytes: &[u8]) -> Result<Identity, LoadError> {
        Ok(Parsed::head(&mut Reader::new(bytes))?.1)
    }

    /// Reads a save's metadata, refusing malformed sections through the save reader.
    pub fn inspect(bytes: &[u8]) -> Result<SaveHeader, LoadError> {
        Self::inspect_input(bytes, false)
    }

    /// Inspects a capsule's save, refusing unmarked development input in every build.
    pub fn inspect_capsule(bytes: &[u8]) -> Result<SaveHeader, LoadError> {
        Self::inspect_input(bytes, true)
    }

    fn inspect_input(bytes: &[u8], capsule: bool) -> Result<SaveHeader, LoadError> {
        let p = Parsed::read(bytes)?;
        let (pending, moves, anchors) = Pending::read(p.input, p.version)?;
        pending.delivery_checked()?;
        if capsule && pending.development_pending() {
            return Err(LoadError::Content(crate::development::recording()));
        }
        pending.validate(crate::Tick(p.tick), &moves, &anchors.primary)?;
        Ok(SaveHeader {
            identity: p.identity,
            content: p
                .resources
                .iter()
                .filter_map(|e| e.digest.map(|digest| (e.id, digest)))
                .collect(),
            tick: crate::Tick(p.tick),
            seed: p.seed,
            arguments: p.args.to_vec(),
            description: crate::Description {
                arguments: p.args_shape,
                columns: p
                    .columns
                    .into_iter()
                    .map(|e| (e.id, e.shape.expect("a column is packed")))
                    .collect(),
                resources: p
                    .resources
                    .iter()
                    .filter_map(|e| e.shape.clone().map(|shape| (e.id, shape)))
                    .collect(),
                content: p
                    .resources
                    .iter()
                    .filter_map(|e| e.digest.map(|_| e.id))
                    .collect(),
                input_shapes: crate::InputEvent::shape(),
                chance: CHANCE_ID,
                tick_rate: p.hz,
            },
        })
    }

    /// The pending input as a save holds it.
    fn pending(&self) -> Pending {
        let mut input = self.input.clone();
        if self.world.store.work().fault(Fault::SaveDropsInput) {
            input.forget();
        }
        input.pending
    }

    fn digest(&self, cached: bool, at: At) -> u64 {
        self.whole();
        let (w, schema, scratch) = (&self.world, &self.world.schema, &mut Writer::new());
        let mut hash = Hasher::new();
        for word in [w.tick, schema.registration.hz as u64, w.seed, CHANCE_ID] {
            hash.u64(word);
        }
        scratch.clear();
        (self.calls.encode_args)(&*self.args, scratch);
        hash.bytes(scratch.as_bytes());
        hash.u64(w.store.allocator_root(scratch, cached, at));
        for slot in &schema.resources_by_id {
            hash.u64(schema.resources[*slot].id);
            hash.u64(w.resources.hash(*slot, scratch, cached, &w.store));
        }
        let outbox = w.outbox.borrow();
        hash.u64(digest(scratch, |s| self.pending().hash_encode(s)));
        self.input.hash_moves(&mut hash, scratch);
        if w.store.work().fault(Fault::HashCoversOutbox) {
            hash.u64(digest(scratch, |s| outbox.messages.encode(s)));
            hash.u64(digest(scratch, |s| outbox.cues.encode(s)));
        }
        hash.u64(outbox.digest);
        let columns = schema.saved.iter().map(|slot| &w.store.columns()[*slot]);
        for root in columns.map(|column| column.root(scratch, cached, at)) {
            if root != 0 {
                hash.u64(root);
            }
        }
        for &slot in &schema.capabilities_by_name {
            let capability = &w.capabilities[slot];
            let saved = digest(scratch, |s| capability.save(s));
            if !scratch.as_bytes().is_empty() {
                hash.str(capability.name());
                hash.u64(saved);
            }
        }
        hash.finish()
    }

    /// A digest of what determines the world's future, and of everything it has
    /// emitted: the tick, the rate, the seed, the chance mix, the arguments, the
    /// allocator, resources, pending input, the emitted digest, each saved column
    /// that holds a row, in id order, and each capability that saves something:
    /// its name and its saved state. A capability that saves nothing is in no hash
    /// and no save, so registering it changes neither.
    ///
    /// Derived state and looks are not in it. Neither is what was emitted and not
    /// yet handed over, which a save holds: the hash does not move when a host
    /// takes delivery. Nor is the page size: two worlds with the same rows hash
    /// alike in pages of 64 rows and of 512.
    ///
    /// It is computed when asked, never by a step, and costs the pages written
    /// since the last one: each page caches the sum of its rows' hashes. Held pointer
    /// moves additionally sort by player and view and encode once per hash; an empty
    /// held list adds no bytes or allocation.
    #[track_caller]
    pub fn hash(&self) -> u64 {
        self.digest(true, Location::caller())
    }

    /// The same digest with every page encoded again, for a check of the cache.
    #[track_caller]
    pub fn hash_uncached(&self) -> u64 {
        self.digest(false, Location::caller())
    }

    /// The world as bytes that another process, architecture or release can load.
    #[track_caller]
    pub fn save(&self) -> Vec<u8> {
        self.save_retained::<false, true>(&[])
    }

    /// The world as valid `EXACT3GS` v5 bytes with all ordinary columns and
    /// resources stored uncompressed (`PACKED`) so compression can run off the
    /// frame thread (LLP 1183.018 F1). Content resources remain `CONTENT`.
    #[track_caller]
    pub fn save_uncompressed(&self) -> Vec<u8> {
        self.save_retained::<false, false>(&[])
    }

    #[track_caller]
    pub(crate) fn save_retained<const OMIT: bool, const COMPRESS: bool>(
        &self,
        omit_paged: &[crate::paged::PagedOps],
    ) -> Vec<u8> {
        self.whole();
        let at = Location::caller();
        let (world, schema, w) = (&self.world, &self.world.schema, &mut Writer::new());
        let registration = &schema.registration;
        w.raw(MAGIC);
        w.u32(VERSION);
        self.identity.encode(w);
        w.u32(registration.hz);
        w.u64(CHANCE_ID);
        (self.calls.args_shape)().encode(w);
        let columns = world.store.columns();
        let mut col_sections: Vec<(u8, Vec<u8>)> = Vec::with_capacity(schema.saved.len());
        let mut scratch = Writer::new();
        for slot in &schema.saved {
            scratch.clear();
            columns[*slot].encode(&mut scratch, at);
            let raw = scratch.as_bytes();
            if COMPRESS {
                if let Some(packed) = lz::compress(raw) {
                    col_sections.push((COMPACT, packed));
                    continue;
                }
            }
            col_sections.push((PACKED, raw.to_vec()));
        }
        let mut res_sections: Vec<(u8, Vec<u8>)> = Vec::with_capacity(schema.resources.len());
        for &slot in &schema.resources_by_id {
            if schema.content.contains(&slot) && !world.resources.bytes_in_save() {
                res_sections.push((CONTENT, Vec::new()));
            } else {
                scratch.clear();
                if OMIT
                    && omit_paged
                        .iter()
                        .any(|(id, ..)| *id == schema.resources[slot].id)
                {
                    scratch.bool(false);
                } else {
                    world.resources.encode(slot, &mut scratch);
                }
                let raw = scratch.as_bytes();
                if COMPRESS {
                    if let Some(packed) = lz::compress(raw) {
                        res_sections.push((COMPACT, packed));
                        continue;
                    }
                }
                res_sections.push((PACKED, raw.to_vec()));
            }
        }
        w.len(schema.saved.len());
        for (slot, (storage, _)) in schema.saved.iter().zip(&col_sections) {
            let column = &columns[*slot];
            w.u64(column.kind().id());
            w.u8(*storage);
            column.kind().shape().expect("a saved column").encode(w);
        }
        w.len(schema.resources.len());
        for (resource, (storage, _)) in schema
            .resources_by_id
            .iter()
            .map(|slot| (*slot, schema.resources[*slot]))
            .zip(&res_sections)
        {
            w.u64(resource.1.id);
            if *storage == CONTENT {
                w.u8(CONTENT);
                let content = schema.registration.content_ops();
                w.u64((content.digest)(&world.resources, resource.0));
            } else {
                w.u8(*storage);
                (resource.1.shape)().encode(w);
            }
        }
        w.u64(world.tick);
        w.u64(world.seed);
        w.section(|w| (self.calls.encode_args)(&*self.args, w));
        if !schema.content.is_empty() {
            w.section(|w| (self.calls.encode_args)(&*self.content_args, w));
        }
        w.section(|w| world.store.encode_allocator(w, at));
        for (_, bytes) in &col_sections {
            w.bytes(bytes);
        }
        for (_, bytes) in &res_sections {
            w.bytes(bytes);
        }
        let outbox = world.outbox.borrow();
        w.section(|w| {
            self.pending()
                .write(&self.input.moves, &self.input.anchors, w);
        });
        w.section(|w| outbox.messages.encode(w));
        w.section(|w| outbox.cues.encode(w));
        w.u64(outbox.digest);
        let mut saved = Vec::new();
        for &slot in &schema.capabilities_by_name {
            let capability = &world.capabilities[slot];
            let mut bytes = Writer::new();
            capability.save(&mut bytes);
            if !bytes.as_bytes().is_empty() {
                saved.push((capability.name(), bytes));
            }
        }
        w.len(saved.len());
        for (name, bytes) in &saved {
            w.str(name);
            w.bytes(bytes.as_bytes());
        }
        std::mem::take(w).into_bytes()
    }

    /// A simulation that continues from a save, as a new history confirmed through
    /// the tick it starts at, in pages of the size the game registers. Derived
    /// state is rebuilt.
    ///
    /// A save from a schema that lacks a field marked `#[data(default)]` loads. An
    /// unknown component, an unknown storage form and another chance mix are
    /// refused by id; nothing is skipped.
    pub fn load<G: Game>(bytes: &[u8]) -> Result<Sim, LoadError> {
        Self::load_calls(bytes, Calls::of::<G>(), None, None, None)
    }

    /// As [`Sim::load`], with a behaviour broken on purpose from the start.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn load_seeded<G: Game>(bytes: &[u8], fault: Fault) -> Result<Sim, LoadError> {
        Self::load_calls(bytes, Calls::of::<G>(), Some(fault), None, None)
    }

    /// As [`Sim::load`], with a behaviour of the hierarchy broken on purpose from
    /// the start.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn load_hier_seeded<G: Game>(
        bytes: &[u8],
        fault: crate::HierFault,
    ) -> Result<Sim, LoadError> {
        Self::load_calls(bytes, Calls::of::<G>(), None, Some(fault), None)
    }

    /// Loads the save's content and pending edits from this session's source.
    /// Runs no setup and changes no starting digests.
    pub fn load_with<G: Game>(bytes: &[u8], content: &crate::Content) -> Result<Sim, LoadError> {
        Self::load_calls(bytes, Calls::of::<G>(), None, None, Some(content))
    }

    #[inline(never)]
    fn load_world(
        p: &Parsed<'_>,
        schema: &Rc<Schema>,
        _fault: Option<Fault>,
        _hier: Option<crate::HierFault>,
    ) -> Result<World, LoadError> {
        let registration = &schema.registration;
        if p.hz != registration.hz {
            return Err(LoadError::Mismatch {
                what: "tick rate",
                saved: p.hz,
                current: registration.hz,
            });
        }
        let store = Store::new(registration.page_rows, schema.kinds());
        let mut world = World::new(schema.clone(), store, p.seed);
        #[cfg(debug_assertions)]
        if let Some(f) = _fault {
            world.store.work().inject(f);
        }
        #[cfg(debug_assertions)]
        if let Some(f) = _hier {
            world.hier.inject(f);
        }
        world.tick = p.tick;
        // The allocator and every column are read and checked apart from the
        // store, and installed together once all of them are valid.
        let allocator = &mut Reader::new(p.allocator);
        let mut loaded = world.store.decode_allocator(allocator)?;
        allocator.finish()?;
        let mut relation = Vec::new();
        for (entry, rows) in p.columns.iter().zip(&p.column_rows) {
            let known = schema
                .saved
                .iter()
                .find(|slot| schema.columns[**slot].id == entry.id);
            let slot = *known.ok_or(LoadError::UnknownComponent { id: entry.id })?;
            let mut wire = Wire::default();
            let current = world.store.columns()[slot]
                .kind()
                .shape()
                .expect("a saved column");
            entry.shape().evolved(&current, entry.id, &mut wire)?;
            let r = &mut Reader::evolving(rows, &wire);
            world.store.decode_column(&mut loaded, slot, r)?;
            r.finish()?;
            if entry.id == <crate::hier::Links as Component>::ID {
                relation = crate::hier::relation(&world, &mut Reader::evolving(rows, &wire))?;
            }
        }
        world.store.restore(&loaded);
        drop(loaded);
        // Nothing walks the relation before it is checked.
        crate::hier::check(&world, &relation)
            .map_err(|(entity, rule)| LoadError::Links { entity, rule })?;
        for (entry, value) in p.resources.iter().zip(&p.resource_values) {
            let known = (0..schema.resources.len()).find(|s| schema.resources[*s].id == entry.id);
            let slot = known.ok_or(LoadError::UnknownResource { id: entry.id })?;
            if entry.digest.is_some() {
                continue;
            }
            if schema.content.contains(&slot) {
                return Err(LoadError::UnknownStorage {
                    id: entry.id,
                    storage: PACKED,
                });
            }
            let mut wire = Wire::default();
            entry
                .shape()
                .evolved(&(schema.resources[slot].shape)(), entry.id, &mut wire)?;
            let r = &mut Reader::evolving(value, &wire);
            if r.bool()? {
                let value = (schema.resources[slot].decode)(r)?;
                let revision = world.store.mark();
                world.resources.set(slot, value, revision);
            }
            r.finish()?;
        }
        {
            let outbox = world.outbox.get_mut();
            outbox.messages = crate::data::decode::<Vec<Message>>(p.messages)?;
            outbox.cues = crate::data::decode::<Vec<Cue>>(p.cues)?;
            outbox.digest = p.digest;
        }
        for (name, _) in &p.capabilities {
            if !world.capabilities.iter().any(|c| c.name() == *name) {
                return Err(LoadError::UnknownCapability {
                    name: (*name).to_string(),
                });
            }
        }
        // A capability the save does not name saved nothing: it loads from no bytes.
        for capability in world.capabilities.iter_mut() {
            let named = p.capabilities.iter().find(|c| c.0 == capability.name());
            let mut r = Reader::new(named.map_or(&[], |c| c.1));
            capability.load(&mut r)?;
            r.finish()?;
        }
        Ok(world)
    }

    #[inline(never)]
    pub(crate) fn load_calls(
        bytes: &[u8],
        calls: Calls,
        fault: Option<Fault>,
        hier: Option<crate::HierFault>,
        source: Option<&crate::Content>,
    ) -> Result<Sim, LoadError> {
        let schema = Rc::new(Schema::new((calls.registration)()).map_err(LoadError::Registration)?);
        #[cfg(debug_assertions)]
        schema
            .check_layouts((calls.args_shape)())
            .map_err(LoadError::Registration)?;
        if let Some(hook) = &schema.registration.load_hook {
            return (hook.load)(bytes, calls, schema.clone(), fault, hier, source);
        }
        Self::load_ready(bytes, calls, schema, fault, hier, source, false)
    }
    #[allow(clippy::too_many_arguments)]
    fn load_ready(
        bytes: &[u8],
        calls: Calls,
        schema: Rc<Schema>,
        fault: Option<Fault>,
        hier: Option<crate::HierFault>,
        source: Option<&crate::Content>,
        continued: bool,
    ) -> Result<Sim, LoadError> {
        let p = Parsed::read_registered(bytes, &schema)?;
        #[cfg(debug_assertions)]
        crate::content::observe_construction(&schema, source);
        for entry in &p.resources {
            let slot = (0..schema.resources.len())
                .find(|slot| schema.resources[*slot].id == entry.id)
                .ok_or(LoadError::UnknownResource { id: entry.id })?;
            let saved_content = entry.digest.is_some();
            let current_content = schema.content.contains(&slot);
            if saved_content != current_content {
                return Err(LoadError::ResourceClass {
                    id: entry.id,
                    name: schema.resources[slot].name,
                    saved_content,
                });
            }
        }
        let mut wire = Wire::default();
        p.args_shape.evolved(&(calls.args_shape)(), 0, &mut wire)?;
        let args = (calls.args)(p.args, &wire)?;
        let content_args = (calls.args)(p.content_args, &wire)?;
        #[cfg(debug_assertions)]
        let content_args =
            if schema.registration.content_fault == Some(crate::ContentFault::CurrentArgsOnLoad) {
                args.clone()
            } else {
                content_args
            };
        let (mut pending, moves, anchors) = Pending::read(p.input, p.version)?;
        pending.delivery_checked()?;
        pending.validate(crate::Tick(p.tick), &moves, &anchors.primary)?;
        let resources = match schema.registration.content_ops {
            Some(ops) => Some(
                (ops.load)(&schema, &*content_args, source, &p.resources, &pending)
                    .map_err(LoadError::Content)?,
            ),
            None => {
                crate::content::refuse_pending(&schema, &pending).map_err(LoadError::Content)?;
                None
            }
        };
        let world = Self::load_world(&p, &schema, fault, hier)?;
        let mut sim = Sim::over(calls, world, p.identity).map_err(LoadError::Registration)?;
        sim.args = args;
        sim.content_args = content_args;
        if let Some(install) = resources {
            install(&mut sim);
        }
        #[cfg(debug_assertions)]
        if sim
            .world
            .resources
            .fault(crate::ContentFault::RebuildOnOpen)
        {
            sim.world.resources.count(|w| w.setups += 1);
            (calls.setup)(&mut sim.world, &*sim.content_args);
        }
        for slot in &schema.content {
            let entry = p
                .resources
                .iter()
                .find(|e| e.id == schema.resources[*slot].id)
                .ok_or(LoadError::UnknownResource {
                    id: schema.resources[*slot].id,
                })?;
            let saved = entry.digest.ok_or(LoadError::UnknownStorage {
                id: entry.id,
                storage: PACKED,
            })?;
            let content = schema.registration.content_ops();
            let current = (content.digest)(&sim.world.resources, *slot);
            #[cfg(debug_assertions)]
            let skip = sim
                .world
                .resources
                .fault(crate::registry::ContentFault::SkipDigest);
            #[cfg(not(debug_assertions))]
            let skip = false;
            let continued_computed = continued
                && schema
                    .registration
                    .initialisers
                    .iter()
                    .any(|i| i.id == entry.id && !i.supplied);
            if saved != current && !skip && !continued_computed {
                return Err(LoadError::ContentMismatch {
                    id: entry.id,
                    name: schema.resources[*slot].name,
                    saved,
                    current,
                });
            }
        }
        let keep = sim.world.store.work().fault(Fault::KeepQueuedArguments);
        for queued in pending.arguments() {
            let args = settle_queued(calls, queued, &wire, !keep && !wire.is_empty())?;
            sim.queued
                .push((crate::Tick(0), args.clone(), sim.pause_value(&*args)));
        }
        for (args, tick) in sim.queued.iter_mut().zip(pending.argument_ticks()) {
            args.0 = tick;
        }
        sim.input.pending = pending;
        sim.input.moves = moves;
        sim.input.anchors = anchors;
        sim.args_paused = sim.pause_value(&*sim.args);
        sim.refresh_pause();
        sim.rebuild();
        let at = sim.world.store.revision();
        sim.epochs.start_over(at, &sim.world.hier);
        sim.world.boundary();
        Ok(sim)
    }
}

mod autosave;
pub use autosave::{AutosaveDelta, AutosaveError, AutosaveStats, AutosaveTracker};

/// Assembles the highest-generation valid committed root under `prefix` into
/// portable `EXACT3GS` v5 bytes identical to [`Sim::save`] (LLP 1183.019 A4).
pub fn assemble_autosave<S: exact_game_durable::Store>(
    store: &S,
    prefix: &str,
) -> Result<Vec<u8>, AutosaveError> {
    autosave::assemble_autosave(store, prefix)
}

mod frozen;
pub use frozen::FrozenSnapshot;
#[cfg(not(target_arch = "wasm32"))]
pub use frozen::{BackgroundSaver, SaverStatus};

/// Compresses every eligible `PACKED` column and resource section in a portable
/// `EXACT3GS` v5 save using the same codec and threshold as [`Sim::save`] (LLP 1183.018 F1).
pub fn compact_save(bytes: &[u8]) -> Result<Vec<u8>, LoadError> {
    frozen::compact_save(bytes)
}

mod migration;
pub(crate) use migration::LoadHook;

#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
mod adopt;
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
pub use adopt::{AdoptOutcome, AdoptRefusal};

#[cfg(all(test, debug_assertions))]
#[path = "../tests/save/resource_work.rs"]
mod resource_work;
#[cfg(all(test, debug_assertions))]
pub(crate) use resource_work::LoadWork;
