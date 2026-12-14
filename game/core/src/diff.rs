//! First differences in saved or retained state (LLP 1183.001 A18).

use crate::data::{Data, DecodeError, Reader, Shape};
use crate::input::Pending;
use crate::outbox::{Cue, Message};
use crate::registry::Registration;
use crate::save::{LoadError, Parsed};
use exact_game_store::Entity;

/// The part of a save a difference is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Section {
    /// The digests of the logic and the content.
    Identity,
    /// The tick rate, or the components, fields and variants the header lists.
    Schema,
    /// The tick or the seed.
    Clock,
    Arguments,
    /// The sealed arguments used to reconstruct content, apart from live arguments.
    ContentArguments,
    Allocator,
    /// A component, by id.
    Component(u64),
    /// A resource, by id.
    Resource(u64),
    Input,
    Messages,
    Cues,
    /// The digest of everything emitted.
    Emitted,
    /// A capability's own state, by name.
    Capability(String),
}

/// The first place two saves differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    pub section: Section,
    /// The entity whose row differs, in a component or the allocator.
    pub entity: Option<Entity>,
    /// The field tags leading to the value that differs, outermost first.
    pub field: Vec<u32>,
    /// The value in the first save and in the second, as text.
    pub a: String,
    pub b: String,
}

impl Difference {
    /// Describe a pair of values in a section. Keep the first change visible
    /// and leave room for field names and JSON escaping within 4 KiB (LLP 1183.001 A18).
    pub fn at(section: Section, a: impl Into<String>, b: impl Into<String>) -> Difference {
        const SIDE: usize = 768;
        let (a, b) = (a.into(), b.into());
        let start = if a.len().max(b.len()) > SIDE {
            let common = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
            a.floor_char_boundary(common.saturating_sub(64))
        } else {
            0
        };
        let clip = |value: String| {
            if start == 0 && value.len() <= SIDE {
                return value;
            }
            let end = value.floor_char_boundary(start + SIDE);
            let prefix = if start > 0 { "…" } else { "" };
            let suffix = if end < value.len() { "…" } else { "" };
            format!("{prefix}{}{suffix}", &value[start..end])
        };
        Difference {
            section,
            entity: None,
            field: Vec::new(),
            a: clip(a),
            b: clip(b),
        }
    }

    /// The difference in words, with the names a game's lists give ids and tags.
    pub fn describe(&self, registration: &Registration) -> String {
        let lists = registration.lists().iter();
        let (mut what, mut shape) = (format!("{:?}", self.section), None);
        match &self.section {
            Section::Component(id) => {
                let found = lists.flat_map(|l| l.columns).find(|c| c.id == *id);
                if let Some(column) = found {
                    what = format!("component `{}`", column.name);
                    shape = (column.kind)(64).shape();
                }
            }
            Section::Resource(id) => {
                if let Some(resource) = lists.flat_map(|l| l.resources).find(|r| r.id == *id) {
                    what = format!("resource `{}`", resource.name);
                    shape = Some((resource.shape)());
                }
            }
            _ => {}
        }
        if let Some(entity) = self.entity {
            what += &format!(" of entity {entity}");
        }
        if !self.field.is_empty() {
            let tags = || {
                self.field
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(".")
            };
            what += &format!(
                ", field `{}`",
                shape.map_or_else(tags, |s| s.path_names(&self.field))
            );
        }
        format!("{what}: {} against {}", self.a, self.b)
    }
}

/// A differing row: index, field path and both values.
type Row = (u32, Vec<u32>, String, String);

/// A column's encoded runs and a reader at its first row.
fn runs(bytes: &[u8]) -> Result<(Vec<(u32, u32)>, Reader<'_>), DecodeError> {
    let mut r = Reader::new(bytes);
    let mut runs = Vec::new();
    for _ in 0..r.count()? {
        runs.push((r.u32()?, r.u32()?));
    }
    Ok((runs, r))
}

/// The indexes a column's runs name, in order.
fn indexes(runs: Vec<(u32, u32)>) -> impl Iterator<Item = u32> {
    runs.into_iter()
        .flat_map(|(start, len)| start..start.saturating_add(len))
}

/// Walks two saved columns row by row.
fn rows(a: &[u8], b: &[u8], shape: &Shape) -> Result<Option<Row>, DecodeError> {
    let ((runs_a, mut ra), (runs_b, mut rb)) = (runs(a)?, runs(b)?);
    let only = |index: u32, in_a: bool| {
        let (here, there) = ("present".to_string(), "absent".to_string());
        match in_a {
            true => Ok(Some((index, Vec::new(), here, there))),
            false => Ok(Some((index, Vec::new(), there, here))),
        }
    };
    if shape.least() == 0 {
        let spans = |runs: Vec<(u32, u32)>| {
            runs.into_iter()
                .filter(|&(_, len)| len > 0)
                .map(|(start, len)| (start, start.saturating_add(len)))
        };
        let (mut ia, mut ib) = (spans(runs_a), spans(runs_b));
        let (mut cur_a, mut cur_b) = (ia.next(), ib.next());
        loop {
            match (cur_a, cur_b) {
                (None, None) => return Ok(None),
                (Some((sa, _)), None) => return only(sa, true),
                (None, Some((sb, _))) => return only(sb, false),
                (Some((sa, ea)), Some((sb, eb))) if sa == sb => {
                    let end = ea.min(eb);
                    cur_a = if end < ea { Some((end, ea)) } else { ia.next() };
                    cur_b = if end < eb { Some((end, eb)) } else { ib.next() };
                }
                (Some((sa, _)), Some((sb, _))) => return only(sa.min(sb), sa < sb),
            }
        }
    }
    let (mut ia, mut ib) = (indexes(runs_a).peekable(), indexes(runs_b).peekable());
    loop {
        match (ia.peek().copied(), ib.peek().copied()) {
            (None, None) => return Ok(None),
            (Some(x), Some(y)) if x == y => {
                let mut path = Vec::new();
                if let Some((x_is, y_is)) = shape.first_difference(&mut ra, &mut rb, &mut path)? {
                    return Ok(Some((x, path, x_is, y_is)));
                }
                ia.next();
                ib.next();
            }
            (Some(x), Some(y)) => return only(x.min(y), x < y),
            (Some(x), None) => return only(x, true),
            (None, Some(y)) => return only(y, false),
        }
    }
}

/// An allocator after its length: its generations, and its rows that are alive.
fn allocator<'a>(r: &mut Reader<'a>) -> Result<(&'a [u8], &'a [u8]), DecodeError> {
    let (runs, rows) = runs(r.rest())?;
    let head = r.rest().len() - rows.rest().len();
    let total = runs.iter().try_fold(head, |acc, &(_, len)| {
        usize::try_from(len)
            .ok()
            .and_then(|n| n.checked_mul(4))
            .and_then(|bytes| acc.checked_add(bytes))
            .ok_or(DecodeError::End { at: r.position() })
    })?;
    Ok((r.take(total)?, r.rest()))
}

/// The generation of an index, read from a save's allocator.
fn generation(bytes: &[u8], index: u32) -> Result<u32, DecodeError> {
    let r = &mut Reader::new(bytes);
    r.u32()?;
    let (runs, mut rows) = runs(allocator(r)?.0)?;
    for found in indexes(runs) {
        let generation = rows.u32()?;
        if found == index {
            return Ok(generation);
        }
    }
    Ok(0)
}

// Held moves and contact anchors follow Pending's shaped fields when present.
fn pointer_difference(
    a: &Parsed<'_>,
    b: &Parsed<'_>,
) -> Result<Option<(String, String)>, DecodeError> {
    fn first<T: PartialEq + std::fmt::Debug>(a: &[T], b: &[T]) -> Option<(String, String)> {
        let index = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let value = |items: &[T]| {
            items
                .get(index)
                .map_or_else(|| "absent".into(), |v| format!("{v:?}"))
        };
        (index < a.len().max(b.len())).then(|| (value(a), value(b)))
    }
    let (_, moves_a, anchors_a) = Pending::read(a.input, a.version)?;
    let (_, moves_b, anchors_b) = Pending::read(b.input, b.version)?;
    let difference =
        first(&moves_a, &moves_b).or_else(|| first(&anchors_a.primary, &anchors_b.primary));
    #[cfg(exact_game_two_contacts)]
    let difference = difference.or_else(|| first(&anchors_a.slots, &anchors_b.slots));
    Ok(difference)
}

fn compare(
    a: &[u8],
    b: &[u8],
    deep: bool,
    retained: Option<&dyn Fn(u64) -> Option<Difference>>,
    skipped: &[u64],
) -> Result<Option<Difference>, LoadError> {
    let (pa, pb) = (Parsed::read(a)?, Parsed::read(b)?);
    let differ = |section: Section, x: &dyn std::fmt::Debug, y: &dyn std::fmt::Debug| {
        Ok(Some(Difference::at(
            section,
            format!("{x:?}"),
            format!("{y:?}"),
        )))
    };
    if pa.identity != pb.identity {
        return differ(Section::Identity, &pa.identity, &pb.identity);
    }
    let header = |p: &Parsed| {
        let ids = |entries: &[crate::save::Entry]| {
            entries
                .iter()
                .map(|e| (e.id, e.shape.clone()))
                .collect::<Vec<_>>()
        };
        (
            p.hz,
            p.args_shape.clone(),
            ids(&p.columns),
            ids(&p.resources),
        )
    };
    if header(&pa) != header(&pb) {
        return differ(Section::Schema, &"one schema", &"another schema");
    }
    if (pa.tick, pa.seed) != (pb.tick, pb.seed) {
        return differ(Section::Clock, &(pa.tick, pa.seed), &(pb.tick, pb.seed));
    }
    // A section whose shape is known is compared value by value.
    let shaped = |section: Section, shape: &Shape, x: &[u8], y: &[u8]| {
        if x == y {
            return Ok(None);
        }
        if !deep {
            return Ok(Some(Difference::at(section, "differs", "differs")));
        }
        let mut path = Vec::new();
        let mut found =
            resource_difference(shape, &mut Reader::new(x), &mut Reader::new(y), &mut path)?;
        if found.is_none() && section == Section::Input {
            found = pointer_difference(&pa, &pb)?;
        }
        let (x, y) = found.unwrap_or(("these bytes".into(), "other bytes".into()));
        Ok::<_, LoadError>(Some(Difference {
            field: path,
            ..Difference::at(section, x, y)
        }))
    };
    // A column is compared row by row, and names the entity.
    let column = |section: Section, shape: &Shape, x: &[u8], y: &[u8]| {
        if x == y {
            return Ok(None);
        }
        let found = if deep { rows(x, y, shape)? } else { None };
        let mut difference = Difference::at(section, "differs", "differs");
        if let Some((index, path, x, y)) = found {
            let generation = generation(pa.allocator, index)?;
            difference = Difference {
                entity: Some(Entity { index, generation }),
                field: path,
                ..Difference::at(difference.section, x, y)
            };
        }
        Ok::<_, LoadError>(Some(difference))
    };
    if let Some(found) = shaped(Section::Arguments, &pa.args_shape, pa.args, pb.args)? {
        return Ok(Some(found));
    }
    if let Some(found) = shaped(
        Section::ContentArguments,
        &pa.args_shape,
        pa.content_args,
        pb.content_args,
    )? {
        return Ok(Some(found));
    }
    if pa.allocator != pb.allocator {
        let (ra, rb) = (
            &mut Reader::new(pa.allocator),
            &mut Reader::new(pb.allocator),
        );
        let (len_a, len_b) = (ra.u32()?, rb.u32()?);
        if len_a != len_b || !deep {
            return differ(Section::Allocator, &len_a, &len_b);
        }
        // The generations, then the rows that are alive.
        let ((gens_a, alive_a), (gens_b, alive_b)) = (allocator(ra)?, allocator(rb)?);
        let generations = column(Section::Allocator, &Shape::U32, gens_a, gens_b)?;
        let alive = || column(Section::Allocator, &<()>::shape(), alive_a, alive_b);
        return generations.map_or_else(alive, |found| Ok(Some(found)));
    }
    for (entry, (x, y)) in pa
        .columns
        .iter()
        .zip(pa.column_rows.iter().zip(&pb.column_rows))
    {
        if skipped.contains(&entry.id) {
            continue;
        }
        if let Some(found) = column(Section::Component(entry.id), entry.shape(), x, y)? {
            return Ok(Some(found));
        }
    }
    let entries = pa.resources.iter().zip(&pb.resources);
    let values = pa.resource_values.iter().zip(&pb.resource_values);
    for ((entry, other), (x, y)) in entries.zip(values) {
        if let (Some(a), Some(b)) = (entry.digest, other.digest) {
            if a != b {
                return differ(Section::Resource(entry.id), &a, &b);
            }
            continue;
        }
        if let Some(found) = retained.and_then(|diff| diff(entry.id)) {
            return Ok(Some(found));
        }
        let shape = Shape::Option(Box::new(entry.shape().clone()));
        if let Some(found) = shaped(Section::Resource(entry.id), &shape, x, y)? {
            return Ok(Some(found));
        }
    }
    let sections = [
        (Section::Input, Pending::shape(), pa.input, pb.input),
        (
            Section::Messages,
            Vec::<Message>::shape(),
            pa.messages,
            pb.messages,
        ),
        (Section::Cues, Vec::<Cue>::shape(), pa.cues, pb.cues),
    ];
    for (section, shape, x, y) in sections {
        if let Some(found) = shaped(section, &shape, x, y)? {
            return Ok(Some(found));
        }
    }
    if pa.digest != pb.digest {
        return differ(Section::Emitted, &pa.digest, &pb.digest);
    }
    // Saves list capabilities by name and omit those with empty state.
    let (a, b) = (&pa.capabilities, &pb.capabilities);
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (left, right) = (a.get(i), b.get(i));
    if let Some(name) = left.into_iter().chain(right).map(|c| c.0).min() {
        let (a, b) = match (left, right) {
            (Some((nx, x)), Some((ny, y))) if nx == ny => {
                let index = x.iter().zip(*y).take_while(|(a, b)| a == b).count();
                let byte = |bytes: &[u8]| match bytes.get(index) {
                    Some(value) => format!("byte {index} = {value:#04x}"),
                    None => format!("end at byte {index}"),
                };
                (byte(x), byte(y))
            }
            (Some(x), _) if x.0 == name => ("present".into(), "absent".into()),
            _ => ("absent".into(), "present".into()),
        };
        return Ok(Some(Difference::at(Section::Capability(name.into()), a, b)));
    }
    Ok(None)
}

/// Where two saves first differ, or `None` when they hold the same state.
///
/// Compares identity, schema, clock, live and sealed content arguments, allocator,
/// components and resources in id order, then inputs, messages, cues, emitted
/// digest and capabilities. Sealed arguments can differ while world hashes agree.
pub fn first_difference(a: &[u8], b: &[u8]) -> Result<Option<Difference>, LoadError> {
    compare(a, b, true, None, &[])
}

/// As [`first_difference`], stopping at the section (a seeded fault).
#[doc(hidden)]
pub fn first_difference_shallow(a: &[u8], b: &[u8]) -> Result<Option<Difference>, LoadError> {
    compare(a, b, false, None, &[])
}

impl crate::Sim {
    /// Compares retained paged resources without serializing them; external saves use `first_difference`.
    pub fn first_difference(&self, other: &Self) -> Result<Option<Difference>, LoadError> {
        self.first_difference_except(other, &[])
    }

    /// As [`Sim::first_difference`], with the components of the ids `skipped`
    /// left out of the comparison.
    pub fn first_difference_except(
        &self,
        other: &Self,
        skipped: &[u64],
    ) -> Result<Option<Difference>, LoadError> {
        self.whole();
        other.whole();
        let paged = &self.world.schema.registration.paged;
        let retained = |id| {
            let (_, _, diff, _) = paged.iter().find(|(key, ..)| *key == id)?;
            let slot = self
                .world
                .schema
                .resources
                .iter()
                .position(|r| r.id == id)?;
            let other_slot = other
                .world
                .schema
                .resources
                .iter()
                .position(|r| r.id == id)?;
            let found = self.world.resources.retained_difference(
                &other.world.resources,
                slot,
                other_slot,
                *diff,
            )?;
            Some(Difference {
                section: Section::Resource(id),
                entity: None,
                field: found.field,
                a: found.a,
                b: found.b,
            })
        };
        compare(
            &self.save_retained::<true, true>(paged),
            &other.save_retained::<true, true>(paged),
            true,
            Some(&retained),
            skipped,
        )
    }
}

fn charge(hollow: &mut u64, n: u64, at: usize) -> Result<(), DecodeError> {
    *hollow = hollow.checked_sub(n).ok_or(DecodeError::Invalid {
        at,
        what: "a count the bytes that remain can hold",
    })?;
    Ok(())
}

fn resource_difference(
    shape: &Shape,
    a: &mut Reader,
    b: &mut Reader,
    path: &mut Vec<u32>,
) -> Result<Option<(String, String)>, DecodeError> {
    let (mut hollow_a, mut hollow_b) = (a.rest().len() as u64, b.rest().len() as u64);
    resource_difference_with(shape, a, b, path, &mut hollow_a, &mut hollow_b)
}

fn resource_difference_with(
    shape: &Shape,
    a: &mut Reader,
    b: &mut Reader,
    path: &mut Vec<u32>,
    hollow_a: &mut u64,
    hollow_b: &mut u64,
) -> Result<Option<(String, String)>, DecodeError> {
    match shape {
        Shape::Option(item) => match (a.bool()?, b.bool()?) {
            (true, true) => resource_difference_with(item, a, b, path, hollow_a, hollow_b),
            (false, false) => Ok(None),
            (x, y) => Ok(Some((
                if x { "some" } else { "none" }.into(),
                if y { "some" } else { "none" }.into(),
            ))),
        },
        Shape::Record(record) if record.id == crate::paged::MAP_ID => {
            let Some(Shape::Seq(item, _)) = record.fields.first().map(|f| &f.shape) else {
                return shape.first_difference(a, b, path);
            };
            let Shape::Record(entry) = &**item else {
                return shape.first_difference(a, b, path);
            };
            if entry.fields.len() < 2 {
                return shape.first_difference(a, b, path);
            }
            let (at_a, at_b) = (a.position(), b.position());
            let (n, m) = (a.count()?, b.count()?);
            if item.least() == 0 {
                if n > 0 {
                    charge(hollow_a, n as u64, at_a)?;
                }
                if m > 0 {
                    charge(hollow_b, m as u64, at_b)?;
                }
            }
            for i in 0..n.max(m) {
                let key = |r: &mut Reader| -> Result<String, DecodeError> {
                    let mut text = String::new();
                    entry.fields[0].shape.render(r, &mut text)?;
                    Ok(text)
                };
                let x = (i < n).then(|| key(a)).transpose()?;
                let y = (i < m).then(|| key(b)).transpose()?;
                if x != y {
                    return Ok(Some((
                        format!("key {}", x.as_deref().unwrap_or("absent")),
                        format!("key {}", y.as_deref().unwrap_or("absent")),
                    )));
                }
                path.extend([0, i as u32, 1]);
                if let Some((left, right)) = resource_difference_with(
                    &entry.fields[1].shape,
                    a,
                    b,
                    path,
                    hollow_a,
                    hollow_b,
                )? {
                    return Ok(Some((
                        format!("key {}: {left}", x.unwrap()),
                        format!("key {}: {right}", y.unwrap()),
                    )));
                }
                path.truncate(path.len() - 3);
            }
            Ok(None)
        }
        Shape::Seq(item, _) => {
            let (at_a, at_b) = (a.position(), b.position());
            let (n, m) = (a.count()?, b.count()?);
            if item.least() == 0 {
                if n > 0 {
                    charge(hollow_a, n as u64, at_a)?;
                }
                if m > 0 {
                    charge(hollow_b, m as u64, at_b)?;
                }
            }
            for i in 0..n.max(m) {
                path.push(i as u32);
                if i >= n || i >= m {
                    return Ok(Some((
                        if i < n { "present" } else { "absent" }.into(),
                        if i < m { "present" } else { "absent" }.into(),
                    )));
                }
                if let Some(found) = resource_difference_with(item, a, b, path, hollow_a, hollow_b)?
                {
                    return Ok(Some(found));
                }
                path.pop();
            }
            Ok(None)
        }
        Shape::Array(item, n) => {
            if *n > 0 && item.least() == 0 {
                charge(hollow_a, u64::from(*n), a.position())?;
                charge(hollow_b, u64::from(*n), b.position())?;
            }
            for i in 0..*n {
                path.push(i);
                if let Some(found) = resource_difference_with(item, a, b, path, hollow_a, hollow_b)?
                {
                    return Ok(Some(found));
                }
                path.pop();
            }
            Ok(None)
        }
        Shape::Record(record) => {
            for field in &record.fields {
                path.push(field.tag);
                if let Some(found) =
                    resource_difference_with(&field.shape, a, b, path, hollow_a, hollow_b)?
                {
                    return Ok(Some(found));
                }
                path.pop();
            }
            Ok(None)
        }
        _ => shape.first_difference(a, b, path),
    }
}
