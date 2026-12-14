use crate::{cause, refusal, Error};
use exact_game_core::{InputEvent, InputKind, PointerPhase};
#[cfg(test)]
use exact_game_data::Data;
use exact_game_data::{fnv1a, shared_sort_by, Named, Printed, Reader, Shape, Writer};

/// A value of the text codec's bytes that does not decode.
fn malformed(e: exact_game_data::DecodeError) -> Error {
    refusal::text_cause(cause::decode(e))
}
fn int(e: std::num::ParseIntError) -> Error {
    refusal::text_cause(cause::int(e))
}
/// Whether a value of this shape is no bytes: a record of such values, or an array of them.
fn holds_nothing(s: &Shape) -> bool {
    match s {
        Shape::Record(r) => r.fields.iter().all(|f| holds_nothing(&f.shape)),
        Shape::Array(item, n) => *n == 0 || holds_nothing(item),
        _ => false,
    }
}
/// Each declared variant's name by enum id and tag, in key order.
type Names = Vec<((u64, u32), String)>;
fn named(names: &Names, key: (u64, u32)) -> Option<&String> {
    let at = names.binary_search_by_key(&key, |entry| entry.0).ok()?;
    Some(&names[at].1)
}
fn name(s: &str) -> &str {
    match s {
        "Pressed" => "press",
        "Released" => "release",
        "Arguments" => "args",
        "Message" => "messages",
        _ => s,
    }
}
/// The first byte of input metadata whose variants carry their fingerprints. Metadata
/// written before them begins with its shape's kind, which is under it.
const PRINTED: u8 = 0x80;
/// Each enum an input event holds, by id, with its variants' fingerprints by tag (the
/// derive's `Printed`). A test holds it to every enum `InputEvent::shape()` holds.
const PRINTS: &[(u64, &[(u32, u64)])] = &[
    (fnv1a(InputKind::NAME.as_bytes()), InputKind::PRINTS),
    (fnv1a(PointerPhase::NAME.as_bytes()), PointerPhase::PRINTS),
    #[cfg(exact_game_two_contacts)]
    (
        fnv1a(exact_game_core::ContactSlot::NAME.as_bytes()),
        exact_game_core::ContactSlot::PRINTS,
    ),
];
/// A variant's fingerprint, or zero where this build holds none for it.
pub(crate) fn print(id: u64, tag: u32) -> u64 {
    let prints = PRINTS.iter().find(|(enum_id, _)| *enum_id == id);
    let found = prints.and_then(|(_, prints)| prints.iter().find(|(t, _)| *t == tag));
    found.map_or(0, |(_, print)| *print)
}
/// One declared variant in a capsule's input metadata: its tag, its fingerprint (zero where
/// the metadata carries none) and its name (empty where the build that wrote it holds none).
#[derive(Clone)]
pub(crate) struct Declared {
    pub tag: u32,
    pub print: u64,
    pub name: String,
}
/// A capsule's input metadata: the input's shape, then each enum it holds, by id, with its
/// variants in declared order.
pub(crate) struct Inputs {
    pub shape: Shape,
    pub enums: Vec<(u64, Vec<Declared>)>,
}
/// This build's input metadata for a shape: what a capsule's header holds.
pub(crate) fn metadata(shape: &Shape) -> Vec<u8> {
    fn walk(shape: &Shape, out: &mut Vec<(u64, Vec<Declared>)>) {
        match shape {
            Shape::Enum(e) => {
                let declared = |v: &exact_game_data::Variant| Declared {
                    tag: v.tag,
                    print: print(e.id, v.tag),
                    name: name(v.name).to_owned(),
                };
                if out.iter().any(|(id, _)| *id == e.id) {
                    return;
                }
                out.push((e.id, e.variants.iter().map(declared).collect()));
                for v in &e.variants {
                    v.fields.iter().for_each(|f| walk(&f.shape, out));
                }
            }
            Shape::Record(r) => r.fields.iter().for_each(|f| walk(&f.shape, out)),
            Shape::Seq(s, _) | Shape::Array(s, _) | Shape::Option(s) => walk(s, out),
            _ => {}
        }
    }
    let mut enums = Vec::new();
    walk(shape, &mut enums);
    write(shape, &enums)
}
/// Input metadata's bytes: the marker, the shape, and each enum's variants.
fn write(shape: &Shape, enums: &[(u64, Vec<Declared>)]) -> Vec<u8> {
    let mut w = Writer::new();
    w.u8(PRINTED);
    shape.encode(&mut w);
    for (id, variants) in enums {
        w.u64(*id);
        w.len(variants.len());
        for v in variants {
            w.u32(v.tag);
            w.u64(v.print);
            w.str(&v.name);
        }
    }
    w.into_bytes()
}
impl Inputs {
    /// Reads input metadata, of this build or of one before fingerprints. `malformed` names
    /// what does not decode.
    pub(crate) fn read(
        bytes: &[u8],
        malformed: fn(exact_game_data::DecodeError) -> Error,
    ) -> Result<Self, Error> {
        let mut r = Reader::new(bytes);
        let printed = bytes.first() == Some(&PRINTED);
        if printed {
            r.u8().map_err(malformed)?;
        }
        let shape = Shape::decode(&mut r).map_err(malformed)?;
        let mut enums = Vec::new();
        while !r.is_empty() {
            let id = r.u64().map_err(malformed)?;
            // Each variant holds its tag, its fingerprint and its name's length at least.
            let least = if printed { 16 } else { 8 };
            let mut variants = Vec::new();
            for _ in 0..crate::codec::count(&mut r, least)? {
                variants.push(Declared {
                    tag: r.u32().map_err(malformed)?,
                    print: if printed {
                        r.u64().map_err(malformed)?
                    } else {
                        0
                    },
                    name: r.str().map_err(malformed)?.to_owned(),
                });
            }
            enums.push((id, variants));
        }
        Ok(Inputs { shape, enums })
    }
    /// The metadata's bytes, with every variant's fingerprint.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> Vec<u8> {
        write(&self.shape, &self.enums)
    }
}
/// The frame an event belongs to: arguments, messages, or its player's. A direct match: the
/// variants it names are those whose declared names `name` maps to `args` and `messages`,
/// which a test holds against the declaration. Admission is `Sim::input`.
pub(crate) fn category(e: &InputEvent) -> u16 {
    match e.kind {
        InputKind::Arguments(_) => 21,
        InputKind::Message(_) => 22,
        _ => 256 + u16::from(e.player.0),
    }
}
/// The frame an event belongs to, by its variant's declared name: the walk `category` is
/// held to.
#[cfg(test)]
pub(crate) fn declared_category(e: &InputEvent) -> u16 {
    let Shape::Enum(shape) = InputKind::shape() else {
        unreachable!("input enum")
    };
    let bytes = exact_game_data::encode(&e.kind);
    let tag = Reader::new(&bytes).u32().expect("event tag");
    match name(
        shape
            .variants
            .iter()
            .find(|v| v.tag == tag)
            .expect("declared variant")
            .name,
    ) {
        "args" => 21,
        "messages" => 22,
        _ => 256 + u16::from(e.player.0),
    }
}
fn contract(bytes: &[u8]) -> Result<(Shape, Names), Error> {
    let inputs = Inputs::read(bytes, malformed)?;
    let Shape::Record(root) = inputs.shape else {
        return Err(refusal::shape_record());
    };
    let kind = root
        .fields
        .into_iter()
        .find(|f| f.tag == 2)
        .ok_or_else(refusal::kind_shape)?
        .shape;
    let mut names = Names::new();
    for (id, variants) in inputs.enums {
        names.extend(variants.into_iter().map(|v| ((id, v.tag), v.name)));
    }
    if names.iter().any(|(_, name)| name.is_empty()) {
        return Err(refusal::text_names());
    }
    shared_sort_by(&mut names, |a, b| a.0.cmp(&b.0));
    if names
        .windows(2)
        .any(|p| p[0].0 == p[1].0 && p[0].1 != p[1].1)
    {
        return Err(refusal::name_conflict());
    }
    names.dedup();
    Ok((kind, names))
}
/// An event's words: those of its text, read in order without a copy, with how many are
/// left; or those written for it. `room` is the most bytes the event read from text may
/// take: what is left of the capsule's binary budget.
struct Words<'a> {
    text: std::str::SplitWhitespace<'a>,
    left: usize,
    out: Vec<String>,
    room: usize,
    used: usize,
}
impl<'a> Words<'a> {
    fn read(text: &'a str, used: usize) -> Self {
        Words {
            text: text.split_whitespace(),
            left: text.split_whitespace().count(),
            out: Vec::new(),
            room: crate::codec::MAX_CAPSULE_BYTES.saturating_sub(used),
            used,
        }
    }
    fn next(&mut self) -> Result<&'a str, Error> {
        let word = self.text.next().ok_or_else(refusal::event_field)?;
        self.left -= 1;
        Ok(word)
    }
    /// Refuses `more` bytes written after what `w` holds where they would carry the
    /// capsule over its limit: before they are decoded or allocated.
    fn fits(&self, w: &Writer, more: usize) -> Result<(), Error> {
        let len = w.as_bytes().len().saturating_add(more);
        match len > self.room {
            true => Err(refusal::capsule_size(
                self.used.saturating_add(len),
                crate::codec::MAX_CAPSULE_BYTES,
            )),
            false => Ok(()),
        }
    }
}
fn value(
    s: &Shape,
    names: &Names,
    r: &mut Reader<'_>,
    w: &mut Writer,
    words: &mut Words<'_>,
    from_text: bool,
) -> Result<(), Error> {
    macro_rules! atom {
        ($method:ident) => {
            if from_text {
                words.fits(w, 8)?;
                w.$method(words.next()?.parse().map_err(|_| refusal::event_number())?);
            } else {
                words.out.push(r.$method().map_err(malformed)?.to_string());
            }
        };
    }
    macro_rules! atoms {
        ($($variant:ident: $method:ident),*; $($rest:tt)*) => {
            match s { $(Shape::$variant => { atom!($method); },)* $($rest)* }
        };
    }
    atoms!(Bool: bool, U8: u8, U16: u16, U32: u32, U64: u64,
        I8: i8, I16: i16, I32: i32, I64: i64, F32: f32, F64: f64;
        Shape::Str(_) => {
            if from_text {
                // A name's escapes each write one byte in three characters.
                let word = words.next()?;
                words.fits(w, 4 + word.len() - 2 * word.matches('%').count().min(word.len() / 2))?;
                w.str(&super::text::unname(word)?);
            } else {
                words.out.push(super::text::name(r.str().map_err(malformed)?));
            }
        }
        Shape::Seq(item, _) if **item == Shape::U8 => {
            if from_text {
                let hex = words.next()?.strip_prefix("0x").ok_or_else(refusal::payload_prefix)?;
                words.fits(w, 4 + hex.len() / 2)?;
                w.bytes(&super::text::unhex(hex)?);
            } else {
                words.out.push(format!("0x{}", super::text::hex(r.bytes().map_err(malformed)?)));
            }
        }
        Shape::Array(item, _) | Shape::Seq(item, _) => {
            let least = usize::from(!holds_nothing(item));
            let n = if let Shape::Array(_, n) = s {
                *n as usize
            } else if from_text {
                // A count is 32 bits on every target. Each value that holds something takes
                // a word at least, so the words left bound it before it is written.
                let n = words
                    .next()?
                    .parse::<u32>()
                    .map_err(|_| refusal::event_count())? as usize;
                if n > 0 && least == 0 {
                    return Err(refusal::nothing_held(n, r.position()));
                }
                if n > words.left {
                    return Err(refusal::event_count());
                }
                words.fits(w, 4)?;
                w.len(n);
                n
            } else {
                let n = crate::codec::count(r, least)?;
                words.out.push(n.to_string());
                n
            };
            if n > 0 && least == 0 {
                return Err(refusal::nothing_held(n, r.position()));
            }
            for _ in 0..n {
                value(item, names, r, w, words, from_text)?;
            }
        }
        Shape::Option(item) => {
            let some = if from_text {
                let b = match words.next()? {
                    "some" => true,
                    "none" => false,
                    _ => return Err(refusal::option_word()),
                };
                words.fits(w, 1)?;
                w.bool(b);
                b
            } else {
                let b = r.bool().map_err(malformed)?;
                words.out.push(if b { "some" } else { "none" }.into());
                b
            };
            if some {
                value(item, names, r, w, words, from_text)?;
            }
        }
        Shape::Record(record) => {
            for f in &record.fields {
                value(&f.shape, names, r, w, words, from_text)?;
            }
        }
        Shape::Enum(e) => {
            let tag = if from_text {
                let text = words.next()?;
                let tag = e
                    .variants
                    .iter()
                    .find(|v| named(names, (e.id, v.tag)).map(String::as_str) == Some(text))
                    .ok_or_else(|| refusal::event_name(text.to_owned()))?
                    .tag;
                words.fits(w, 4)?;
                w.u32(tag);
                tag
            } else {
                let tag = r.u32().map_err(malformed)?;
                words.out.push(
                    named(names, (e.id, tag))
                        .ok_or_else(refusal::missing_event_name)?
                        .clone(),
                );
                tag
            };
            let variant = e
                .variants
                .iter()
                .find(|v| v.tag == tag)
                .ok_or_else(refusal::event_tag)?;
            for f in &variant.fields {
                value(&f.shape, names, r, w, words, from_text)?;
            }
        }
    );
    Ok(())
}
pub(crate) fn render(e: &InputEvent, shapes: &[u8]) -> Result<String, Error> {
    let (shape, names) = contract(shapes)?;
    let bytes = exact_game_data::encode(&e.kind);
    let mut words = Words::read("", 0);
    value(
        &shape,
        &names,
        &mut Reader::new(&bytes),
        &mut Writer::new(),
        &mut words,
        false,
    )?;
    Ok(format!(
        "@{}:{} {}",
        e.at.0,
        e.player.0,
        words.out.join(" ")
    ))
}
/// Whether each event renders under `shapes`: a capsule whose events its own contract
/// cannot write is refused before it is used.
pub(crate) fn validate<'a>(
    shapes: &[u8],
    events: impl IntoIterator<Item = &'a InputEvent>,
) -> Result<(), Error> {
    // A capsule a delivery build wrote holds no names and has no text form,
    // and a contract that cannot be read is refused by name where it is opened.
    let Ok(inputs) = Inputs::read(shapes, malformed) else {
        return Ok(());
    };
    let named = |(_, variants): &(u64, Vec<Declared>)| variants.iter().all(|v| !v.name.is_empty());
    if !inputs.enums.iter().all(named) {
        return Ok(());
    }
    let (shape, names) = contract(shapes)?;
    let mut w = Writer::new();
    for e in events {
        let bytes = exact_game_data::encode(&e.kind);
        let mut words = Words::read("", 0);
        value(
            &shape,
            &names,
            &mut Reader::new(&bytes),
            &mut w,
            &mut words,
            false,
        )?;
    }
    Ok(())
}
/// Reads an event of the text form into a capsule whose bytes, with this event's part so
/// far, are `used`: refused before any value is decoded that would carry it past the limit.
pub(crate) fn read(text: &str, shapes: &[u8], used: usize) -> Result<InputEvent, Error> {
    let (shape, names) = contract(shapes)?;
    let mut words = Words::read(text, used);
    let stamp = words.next()?;
    let (at, player) = stamp
        .strip_prefix('@')
        .and_then(|s| s.split_once(':'))
        .ok_or_else(refusal::event_stamp)?;
    let mut w = Writer::new();
    value(
        &shape,
        &names,
        &mut Reader::new(&[]),
        &mut w,
        &mut words,
        true,
    )?;
    if words.left != 0 {
        return Err(refusal::extra_fields());
    }
    Ok(InputEvent {
        at: exact_game_core::Tick(at.parse().map_err(int)?),
        player: exact_game_core::Player(player.parse().map_err(int)?),
        kind: exact_game_data::decode(w.as_bytes()).map_err(malformed)?,
    })
}
