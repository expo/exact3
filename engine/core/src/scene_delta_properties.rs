//! Authored fields retained with one node. A text-only node has no field allocation.
use super::{columns, CoreFault, Handle, Pool, Text};
use alloc::{rc::Rc, vec::Vec};
#[path = "scene_delta_styles.rs"]
mod styles;
use styles::Retained;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum StringProperty {
    TestId,
    SemanticTag,
    NavigationKey,
    NavigationBack,
    Label,
    Value,
    RoleTokens,
    NavigationBar,
    NavigationScroll,
    Id,
    ImageSource,
    Href,
    Placeholder,
}

/// A node's own fields: the record a node holds when its plan sets a property with a
/// field of its own. It has no member for carried columns.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Fields {
    role: Option<u32>,
    level: Option<u32>,
    strings: [Option<Text>; 13],
}

/// The record of a node that carries a column, erased: this module's paths for a node
/// without one ask it what they ask a pooled record and follow nothing of it. The record
/// itself, its set, its comparison and its drop are code only a product with the
/// columns' link holds.
trait Carried {
    fn role(&self) -> Option<u32>;
    fn level(&self) -> Option<u32>;
    fn string(&self, field: StringProperty) -> Option<Text>;
    fn bytes(&self) -> usize;
    fn encode(&self, bytes: &mut Vec<u8>);
    fn same(&self, other: &dyn Carried) -> bool;
    fn fields(&self) -> &Retained;
    /// The node's own fields, cloned.
    fn own(&self) -> Retained;
    fn set(&self) -> &Rc<dyn columns::Set>;
    /// The link that built the record, which builds the next one from it.
    fn link(&self) -> &'static columns::Link;
}

struct Wide {
    fields: Retained,
    carried: Rc<dyn columns::Set>,
    link: &'static columns::Link,
}
impl Carried for Wide {
    fn role(&self) -> Option<u32> {
        self.fields.role
    }
    fn level(&self) -> Option<u32> {
        self.fields.level
    }
    fn string(&self, field: StringProperty) -> Option<Text> {
        self.fields.strings[field as usize].clone()
    }
    fn bytes(&self) -> usize {
        record_bytes(&self.fields, true) + self.carried.bytes()
    }
    fn encode(&self, bytes: &mut Vec<u8>) {
        encode_record(&self.fields, true, bytes);
        self.carried.encode(bytes);
    }
    fn same(&self, other: &dyn Carried) -> bool {
        let set = other.set();
        self.fields == *other.fields()
            && (Rc::ptr_eq(&self.carried, set) || self.carried.same(&**set))
    }
    fn fields(&self) -> &Retained {
        &self.fields
    }
    fn own(&self) -> Retained {
        self.fields.clone()
    }
    fn set(&self) -> &Rc<dyn columns::Set> {
        &self.carried
    }
    fn link(&self) -> &'static columns::Link {
        self.link
    }
}

impl Fields {
    #[inline]
    fn bytes(&self) -> usize {
        2 + 4 * (usize::from(self.role.is_some()) + usize::from(self.level.is_some()))
            + self
                .strings
                .iter()
                .flatten()
                .map(|s| 4 + s.len())
                .sum::<usize>()
    }
    /// The mask, the role and level, then each string; `more` is the mask's other bits.
    #[inline]
    fn encode(&self, more: u16, bytes: &mut Vec<u8>) {
        let mask = more | u16::from(self.role.is_some()) | u16::from(self.level.is_some()) << 1;
        bytes.extend(
            self.strings
                .iter()
                .enumerate()
                .fold(mask, |bits, (i, s)| {
                    bits | u16::from(s.is_some()) << (i + 2)
                })
                .to_le_bytes(),
        );
        for value in [self.role, self.level].into_iter().flatten() {
            bytes.extend(value.to_le_bytes());
        }
        for text in self.strings.iter().flatten() {
            bytes.extend((text.len() as u32).to_le_bytes());
            text.0.read(|s| bytes.extend_from_slice(s.as_bytes()));
        }
    }
}

/// The bytes of [`encode_record`].
fn record_bytes(f: &Retained, columns: bool) -> usize {
    let choices = f.choices().len();
    f.bytes()
        + usize::from(choices != 0 || columns)
        + if choices == 0 { 0 } else { 4 + 6 * choices }
}

/// A node's fields, then, where it holds style choices or carried columns, mask bit 15
/// and one byte naming which follow (1 the choices, 2 the columns): the choices as a
/// count and each field and choice in field order. The columns' link writes the columns.
fn encode_record(f: &Retained, columns: bool, bytes: &mut Vec<u8>) {
    let choices = f.choices();
    let which = u8::from(!choices.is_empty()) | u8::from(columns) << 1;
    f.encode(u16::from(which != 0) << 15, bytes);
    if which != 0 {
        bytes.push(which);
    }
    if !choices.is_empty() {
        bytes.extend((choices.len() as u32).to_le_bytes());
        for &(field, choice) in choices {
            bytes.extend(field.to_le_bytes());
            bytes.extend(choice.to_le_bytes());
        }
    }
}

/// What a node holds: its own fields in the session's pool, or otherwise nothing or, only
/// where its plan sets a carried property, the wide record. The two shapes share the
/// sixteen bytes of one pooled handle: a wide record's pointer lies beside the pool's.
#[derive(Clone)]
enum Held {
    Own(Handle<Retained>),
    Other(Option<Rc<alloc::boxed::Box<dyn Carried>>>),
}
impl Default for Held {
    fn default() -> Self {
        Self::Other(None)
    }
}

#[derive(Clone, Default)]
pub struct Properties(Held);
impl Properties {
    /// The wide record, where the node holds one.
    fn wide(&self) -> Option<&dyn Carried> {
        match &self.0 {
            Held::Other(Some(wide)) => Some(&***wide),
            _ => None,
        }
    }
    pub(super) fn present(&self) -> bool {
        !matches!(self.0, Held::Other(None))
    }
    pub fn style_choice(&self, field: u16) -> Option<u32> {
        let find = |f: &Retained| {
            let values = f.choices();
            values
                .binary_search_by_key(&field, |p| p.0)
                .ok()
                .map(|i| values[i].1)
        };
        match &self.0 {
            Held::Own(fields) => fields.read(find),
            Held::Other(wide) => find(wide.as_ref()?.fields()),
        }
    }
    pub fn role(&self) -> Option<u32> {
        match &self.0 {
            Held::Own(fields) => fields.read(|f| f.role),
            Held::Other(wide) => wide.as_ref()?.role(),
        }
    }
    pub fn heading_level(&self) -> Option<u32> {
        match &self.0 {
            Held::Own(fields) => fields.read(|f| f.level),
            Held::Other(wide) => wide.as_ref()?.level(),
        }
    }
    pub fn navigation_mode(text: &str) -> Result<u32, CoreFault> {
        match text {
            "auto" => Ok(0),
            "none" => Ok(1),
            "transparent" => Ok(2),
            _ => Err(CoreFault::TypeMismatch),
        }
    }
    pub fn owned(&self, field: StringProperty) -> Result<Option<alloc::string::String>, CoreFault> {
        self.string(field).map(|t| t.try_string()).transpose()
    }
    pub fn string(&self, field: StringProperty) -> Option<Text> {
        match &self.0 {
            Held::Own(fields) => fields.read(|f| f.strings[field as usize].clone()),
            Held::Other(wide) => wide.as_ref()?.string(field),
        }
    }
    /// A carried boolean column, where the node holds it.
    pub fn flag(&self, column: u16) -> Option<bool> {
        match self.wide()?.set().get(column)? {
            columns::Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    /// The node's carried columns; a node whose plan sets none has no set.
    pub fn carried(&self) -> Option<Rc<dyn columns::Set>> {
        self.wide().map(|wide| wide.set().clone())
    }
    pub(super) fn bytes(&self) -> usize {
        match &self.0 {
            Held::Own(fields) => fields.read(|f| record_bytes(f, false)),
            Held::Other(wide) => wide.as_ref().map_or(0, |wide| wide.bytes()),
        }
    }
    pub(super) fn encode(&self, bytes: &mut Vec<u8>) {
        match &self.0 {
            Held::Own(fields) => fields.read(|f| encode_record(f, false, bytes)),
            Held::Other(Some(wide)) => wide.encode(bytes),
            Held::Other(None) => {}
        }
    }
}
impl PartialEq for Properties {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Held::Own(a), Held::Own(b)) => a.identical(b) || a.read(|x| b.read(|y| x == y)),
            (Held::Other(None), Held::Other(None)) => true,
            (Held::Other(Some(a)), Held::Other(Some(b))) => Rc::ptr_eq(a, b) || a.same(&***b),
            _ => false,
        }
    }
}
impl Eq for Properties {}
impl core::fmt::Debug for Properties {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match &self.0 {
            Held::Own(fields) => fields.read(|fields| core::fmt::Debug::fmt(fields, f)),
            Held::Other(None) => f.write_str("{}"),
            Held::Other(Some(wide)) => {
                core::fmt::Debug::fmt(wide.fields(), f)?;
                f.debug_list().entries(wide.set().rows()).finish()
            }
        }
    }
}
/// One staged write to a node's record. Opaque outside the crate: the columns' link is
/// handed it and passes it on.
pub enum PropertyWrite {
    Style(u16, u32),
    Role(Option<u32>),
    Heading(Option<u32>),
    String(StringProperty, Option<Text>),
    /// A carried column, set or cleared, with the link that wrote it.
    Column(alloc::boxed::Box<dyn columns::Staging>),
}
/// The session's pool of field records. It holds nothing of the carried columns: a
/// column's write names its link, and a record with a set holds the link that built it.
#[derive(Default)]
pub(crate) struct PropertyStorage {
    pool: Option<Pool<Retained>>,
}
impl PropertyStorage {
    pub(crate) fn update(
        &mut self,
        current: &Properties,
        write: &PropertyWrite,
    ) -> Result<Properties, CoreFault> {
        let mut fields = match &current.0 {
            Held::Own(fields) => fields.read(Clone::clone),
            Held::Other(None) => Retained::default(),
            Held::Other(Some(wide)) => wide.own(),
        };
        match write {
            PropertyWrite::Style(field, choice) => fields.choose(*field, *choice)?,
            PropertyWrite::String(kind, text) => fields.strings[*kind as usize] = text.clone(),
            PropertyWrite::Role(role) => fields.role = *role,
            PropertyWrite::Heading(level) => fields.level = *level,
            PropertyWrite::Column(_) => {}
        }
        // A column's write, and any write to a node that carries a set, is the link's:
        // it builds the record that holds the set, or hands the fields back where no
        // column is left.
        let link = match (write, current.wide()) {
            (PropertyWrite::Column(staged), _) => Some(staged.link()),
            (_, Some(wide)) => Some(wide.link()),
            _ => None,
        };
        if let Some(link) = link {
            match (link.carry)(link, current, Own(fields), write)? {
                Ok(wide) => return Ok(wide),
                Err(own) => fields = own.0,
            }
        }
        if fields == Retained::default() {
            return Ok(Properties::default());
        }
        let pool = self.pool.get_or_insert_with(Pool::default);
        Ok(Properties(Held::Own(pool.put(fields)?)))
    }
}

/// A node's own fields, opaque outside this module: what the link's entry is handed, and
/// hands back where the node is left no set.
pub struct Own(Retained);

/// The record of a node with the set `held` carries, a column of it written where the
/// write is one, beside the fields given; the fields again where no column is left.
/// Reached through the columns' link alone, so a product without it builds no record
/// with a set.
pub(super) fn carry(
    link: &'static columns::Link,
    held: &Properties,
    fields: Own,
    write: &PropertyWrite,
) -> Result<Result<Properties, Own>, CoreFault> {
    let mut set = held.carried();
    if let PropertyWrite::Column(staged) = write {
        (link.write)(&mut set, staged.column(), staged.value())?;
    }
    let Some(carried) = set else {
        return Ok(Err(fields));
    };
    let wide = Wide {
        fields: fields.0,
        carried,
        link,
    };
    let wide: alloc::boxed::Box<dyn Carried> = alloc::boxed::Box::new(wide);
    Ok(Ok(Properties(Held::Other(Some(Rc::new(wide))))))
}

/// A property binding lowered by the plan, with its committed scene representation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    HostStyle(u16),
    /// One bound border on a repeated node. The high bit carries its written bit.
    Border {
        ordinal: u16,
        property: u8,
    },
    Text,
    Role,
    Heading,
    Style(crate::style_ir::StylePropId, bool),
    String(StringProperty),
    /// A carried column: its property ordinal in the kernel schema and its kind.
    Column(u16, columns::Kind),
}

const _: () = assert!(core::mem::size_of::<Field>() == 4);

impl Field {
    pub fn border(ordinal: u16, p: crate::style_ir::StylePropId, written: bool) -> Option<Self> {
        if p.border_width_side().is_none() && p.border_style_side().is_none() {
            return None;
        }
        Some(Self::Border {
            ordinal,
            property: u8::try_from(p.0).ok()? | u8::from(written) << 7,
        })
    }

    /// A refused text or lookup-name binding clears the value. Any other
    /// binding refusal must abort the transaction.
    pub fn unsets_on_refusal(self) -> bool {
        matches!(self, Self::Text | Self::String(StringProperty::TestId))
    }

    pub fn set_string(
        self,
        turn: &mut crate::Turn<'_>,
        id: crate::SlotId,
        text: &str,
        roles: &[(&str, u32)],
    ) -> Result<(), CoreFault> {
        match self {
            Self::Text => turn.set_text(id, text),
            Self::String(kind) => {
                if kind == StringProperty::NavigationBar {
                    Properties::navigation_mode(text)?;
                }
                turn.set_string_property(id, kind, text)
            }
            Self::Role if text.trim().is_empty() => {
                turn.clear_string_property(id, StringProperty::RoleTokens)?;
                turn.set_role(id, None)
            }
            // Tokens none of which names a role leave the node's kind role in force.
            Self::Role => {
                let role = text.split_ascii_whitespace().find_map(|word| {
                    roles
                        .iter()
                        .find(|(token, _)| token.eq_ignore_ascii_case(word))
                });
                turn.set_string_property(id, StringProperty::RoleTokens, text)?;
                turn.set_role(id, role.map(|r| r.1))
            }
            // A column is written through its link, never here.
            Self::HostStyle(_)
            | Self::Border { .. }
            | Self::Style(..)
            | Self::Heading
            | Self::Column(..) => Err(CoreFault::TypeMismatch),
        }
    }
}

/// The evaluated operand of a published field. An absent operand clears it.
#[derive(Clone, Copy)]
pub enum Operand<'a> {
    Text(&'a str),
    Bool(bool),
    Level(u32),
    Number(f64),
    /// A value that is no boolean, number or string: of no property's kind.
    Other,
}
impl Field {
    pub fn publish(
        self,
        turn: &mut crate::Turn<'_>,
        names: &mut crate::scene_names::Names,
        id: crate::SlotId,
        value: Option<Operand<'_>>,
        roles: &[(&str, u32)],
    ) -> Result<(), CoreFault> {
        // The name index changes only after the property write has accepted the node.
        let (field, edge) = match self {
            Self::Border { ordinal, property } => (
                Self::Style(
                    crate::style_ir::StylePropId(u16::from(property & 127)),
                    property & 128 != 0,
                ),
                Some(ordinal),
            ),
            field => (field, None),
        };
        match (field, value) {
            (Self::Border { .. } | Self::HostStyle(_), _) => Err(CoreFault::TypeMismatch),
            (Self::Heading, Some(Operand::Level(n))) => turn.set_heading_level(id, n),
            (Self::Style(property, written), Some(operand)) => {
                use crate::style_ir::{
                    literal::{self, Literal},
                    StyleOperand,
                };
                let value = match operand {
                    Operand::Number(n) => Literal::Number(n),
                    Operand::Bool(b) => Literal::Bool(b),
                    Operand::Text(s) => Literal::Str(s),
                    _ => return Err(CoreFault::TypeMismatch),
                };
                let typed = literal::value(property, value)
                    .or_else(|| turn.baked?.get(property, written, value))
                    .ok_or(CoreFault::MalformedStyle)?;
                if let Some(ordinal) = edge {
                    turn.set_style_choice(
                        id,
                        ordinal,
                        typed.edge_scalar().ok_or(CoreFault::TypeMismatch)?,
                    )?;
                }
                turn.set_style_value(id, property, Some(StyleOperand::binding(typed, written)))
            }
            (Self::Style(..) | Self::Column(..), None)
            | (
                _,
                Some(Operand::Number(_) | Operand::Level(_) | Operand::Bool(_) | Operand::Other),
            ) => Err(CoreFault::TypeMismatch),
            (_, Some(Operand::Text(text))) => self.set_string(turn, id, text, roles),
            (Self::Heading, None) => turn.clear_heading_level(id),
            (Self::String(k), None) => turn.clear_string_property(id, k),
            (Self::Text | Self::Role, None) => self.set_string(turn, id, "", roles),
        }?;
        match (field, value) {
            (Self::Border { .. } | Self::HostStyle(_), _) => Err(CoreFault::TypeMismatch),
            (Self::Text, text) => {
                turn.text_present(id, text.is_some())?;
                names.show(id, text.is_some())
            }
            (Self::String(StringProperty::TestId), Some(Operand::Text(name))) => {
                names.rename(id, Some(name.into()))
            }
            (Self::String(StringProperty::TestId), None) => names.rename(id, None),
            _ => Ok(()),
        }
    }
}

/// Authored fields interpreted on a displayed text or input node.
pub struct DisplayFields {
    pub typography: Option<Typography>,
    pub role: Option<u32>,
    pub heading: Option<(u32, f32, u32)>,
    pub label: Option<alloc::string::String>,
    pub text: Option<alloc::string::String>,
}
impl super::TextNode {
    pub fn display_fields(&self, text: bool, input: bool) -> Result<DisplayFields, CoreFault> {
        let props = &self.properties;
        let heading = props
            .string(StringProperty::RoleTokens)
            .filter(|s| *s == "heading")
            .map(|_| {
                (
                    props.heading_level().unwrap_or(2),
                    self.layout.map_or(16., |l| l.text.size(l.font_size)),
                    self.layout
                        .filter(|l| l.text.start.weight != 0)
                        .map_or(400, |l| u32::from(l.text.start.weight)),
                )
            });
        let value = if text {
            Some(self.text.clone())
        } else if input {
            props.string(StringProperty::Value)
        } else {
            None
        };
        Ok(DisplayFields {
            typography: if text || input {
                self.typography(heading.is_some())
            } else {
                None
            },
            role: props.role(),
            heading,
            label: props.owned(StringProperty::Label)?,
            text: value
                .filter(|s| *s != "")
                .map(|s| s.try_string())
                .transpose()?,
        })
    }
    pub fn frame(&self) -> [f32; 4] {
        let [x, y, w, h, _] = self.layout.map_or([0.; 5], |l| l.points());
        [x, y, w, h]
    }
}

impl DisplayFields {
    pub fn authored_role(&self, default: u32, decorative: bool, none: u32) -> Option<u32> {
        if decorative
            && self.role.is_none_or(|r| r == default)
            && self.label.as_deref().is_none_or(str::is_empty)
        {
            Some(none)
        } else {
            self.role.filter(|r| *r != default)
        }
    }
}
pub struct ImageFields {
    pub kind: u32,
    pub source: alloc::string::String,
    pub tint: Option<[u32; 2]>,
}
impl super::TextNode {
    pub fn image(&self, resolve: fn(&str) -> &str) -> Result<Option<ImageFields>, CoreFault> {
        let Some(source) = self.properties.owned(StringProperty::ImageSource)? else {
            return Ok(None);
        };
        let symbol = source.strip_prefix("symbol:");
        let kind = if symbol.is_some() {
            2
        } else if source.starts_with("https://") || source.starts_with("http://") {
            0
        } else {
            1
        };
        let tint = symbol
            .and(self.layout)
            .filter(|l| l.text.colour())
            .map(|l| l.text.ink(l.color, l.dark));
        let source = symbol
            .map(resolve)
            .map(alloc::string::String::from)
            .unwrap_or(source);
        Ok(Some(ImageFields { kind, source, tint }))
    }
    fn typography(&self, heading: bool) -> Option<Typography> {
        let layout = self.layout?;
        let font = layout.text.size(layout.font_size);
        let leading = layout.text.start.line_height(font);
        Some(Typography {
            font: (layout.text.font() && !heading).then_some(font),
            color: layout
                .text
                .colour()
                .then(|| layout.text.ink(layout.color, layout.dark)),
            weight: layout.text.scene_weight(heading).into(),
            own_weight: layout.text.own_weight().into(),
            alignment: layout.text.alignment(layout.direction),
            direction: if layout.text.directed() {
                layout.direction as u32 + 1
            } else {
                0
            },
            #[cfg(exact_typography)]
            baseline: f32::from_bits(layout.content_baseline),
            #[cfg(not(exact_typography))]
            baseline: layout.points()[4],
            line_height: leading.unwrap_or_default(),
            has_line_height: leading.is_some(),
            #[cfg(exact_typography)]
            face: layout.text.face,
        })
    }
    pub fn paint_position(&self) -> Option<(bool, bool)> {
        self.paint_position_with_tint(false)
    }
    pub fn paint_position_with_tint(&self, tinted_image: bool) -> Option<(bool, bool)> {
        let l = self.layout?;
        l.parent?;
        let policy = tinted_image
            || self
                .properties
                .string(StringProperty::ImageSource)
                .is_some_and(|s| s.starts_with("symbol:"));
        (l.relative || policy).then_some((l.relative, policy))
    }
}

/// The resolved typography of one text row in point units.
pub struct Typography {
    pub font: Option<f32>,
    pub color: Option<[u32; 2]>,
    pub weight: u32,
    pub own_weight: u32,
    pub alignment: u32,
    pub direction: u32,
    pub baseline: f32,
    pub line_height: f32,
    pub has_line_height: bool,
    #[cfg(exact_typography)]
    pub face: crate::style_ir::TextFace,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node that sets only a property with a field of its own holds no word for carried
    /// columns: its record is its role, its level and its strings, and what the node
    /// holds of a record is one pooled handle, as before a node could carry a column.
    #[test]
    fn a_field_record_holds_no_word_for_columns() {
        use core::mem::size_of;
        let own = size_of::<(Option<u32>, Option<u32>, [Option<Text>; 13])>();
        assert_eq!(size_of::<Fields>(), own);
        assert_eq!(size_of::<Retained>(), own);
        assert_eq!(
            size_of::<Properties>(),
            size_of::<Option<Handle<Retained>>>()
        );
        // The record of a node with a column is the wider one, and only that node's.
        let set = size_of::<Rc<dyn columns::Set>>() + size_of::<&columns::Link>();
        assert_eq!(size_of::<Wide>(), own + set);
        // A session's storage is its pool alone, as before a node could carry a column,
        // and a staged write is no larger for the column it may be.
        assert_eq!(
            size_of::<PropertyStorage>(),
            size_of::<Option<Pool<Retained>>>()
        );
        let string = size_of::<(StringProperty, Option<Text>)>();
        assert!(size_of::<PropertyWrite>() <= string + size_of::<u64>());
    }
}
