//! Authored fields retained with one node. A text-only node has no field allocation.
use super::{CoreFault, Handle, Pool, Text};
use alloc::vec::Vec;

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
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct Fields {
    role: Option<u32>,
    level: Option<u32>,
    strings: [Option<Text>; 11],
}

#[derive(Clone, Default)]
pub struct Properties(Option<Handle<Fields>>);
impl Properties {
    pub(super) fn present(&self) -> bool {
        self.0.is_some()
    }
    pub fn role(&self) -> Option<u32> {
        self.0.as_ref()?.read(|f| f.role)
    }
    pub fn heading_level(&self) -> Option<u32> {
        self.0.as_ref()?.read(|f| f.level)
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
        self.0.as_ref()?.read(|f| f.strings[field as usize].clone())
    }
    pub(super) fn bytes(&self) -> usize {
        self.0.as_ref().map_or(0, |h| {
            h.read(|f| {
                2 + 4 * (usize::from(f.role.is_some()) + usize::from(f.level.is_some()))
                    + f.strings
                        .iter()
                        .flatten()
                        .map(|s| 4 + s.len())
                        .sum::<usize>()
            })
        })
    }
    pub(super) fn encode(&self, bytes: &mut Vec<u8>) {
        if let Some(h) = &self.0 {
            h.read(|f| {
                let mask = u16::from(f.role.is_some()) | u16::from(f.level.is_some()) << 1;
                bytes.extend(
                    f.strings
                        .iter()
                        .enumerate()
                        .fold(mask, |bits, (i, s)| {
                            bits | u16::from(s.is_some()) << (i + 2)
                        })
                        .to_le_bytes(),
                );
                for value in [f.role, f.level].into_iter().flatten() {
                    bytes.extend(value.to_le_bytes());
                }
                for text in f.strings.iter().flatten() {
                    bytes.extend((text.len() as u32).to_le_bytes());
                    text.0.read(|s| bytes.extend_from_slice(s.as_bytes()));
                }
            });
        }
    }
}
impl PartialEq for Properties {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.identical(b) || a.read(|x| b.read(|y| x == y)),
            (None, None) => true,
            _ => false,
        }
    }
}
impl Eq for Properties {}
impl core::fmt::Debug for Properties {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match &self.0 {
            Some(h) => h.read(|fields| core::fmt::Debug::fmt(fields, f)),
            None => f.write_str("{}"),
        }
    }
}
pub(crate) enum PropertyWrite {
    Role(Option<u32>),
    Heading(Option<u32>),
    String(StringProperty, Option<Text>),
}
#[derive(Default)]
pub(crate) struct PropertyStorage(Option<Pool<Fields>>);
impl PropertyStorage {
    pub(crate) fn update(
        &mut self,
        current: &Properties,
        write: &PropertyWrite,
    ) -> Result<Properties, CoreFault> {
        let mut fields = current
            .0
            .as_ref()
            .map(|h| h.read(Clone::clone))
            .unwrap_or_default();
        match write {
            PropertyWrite::String(kind, text) => fields.strings[*kind as usize] = text.clone(),
            PropertyWrite::Role(role) => fields.role = *role,
            PropertyWrite::Heading(level) => fields.level = *level,
        }
        if fields == Fields::default() {
            return Ok(Properties::default());
        }
        Ok(Properties(Some(
            self.0.get_or_insert_with(Pool::default).put(fields)?,
        )))
    }
}

/// A property binding lowered by the plan, with its committed scene representation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Text,
    Role,
    Heading,
    Style(crate::style_ir::StylePropId, bool),
    String(StringProperty),
}

impl Field {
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
            Self::Style(..) | Self::Heading => Err(CoreFault::TypeMismatch),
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
        match (self, value) {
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
                let typed = literal::value(property, value).ok_or(CoreFault::MalformedStyle)?;
                turn.set_style_value(id, property, Some(StyleOperand::binding(typed, written)))
            }
            (Self::Style(..), None)
            | (_, Some(Operand::Number(_) | Operand::Level(_) | Operand::Bool(_))) => {
                Err(CoreFault::TypeMismatch)
            }
            (_, Some(Operand::Text(text))) => self.set_string(turn, id, text, roles),
            (Self::Heading, None) => turn.clear_heading_level(id),
            (Self::String(k), None) => turn.clear_string_property(id, k),
            (Self::Text | Self::Role, None) => self.set_string(turn, id, "", roles),
        }?;
        match (self, value) {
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
    pub tint: Option<u32>,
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
            .filter(|l| l.text.colour)
            .map(|l| l.color);
        let source = symbol
            .map(resolve)
            .map(alloc::string::String::from)
            .unwrap_or(source);
        Ok(Some(ImageFields { kind, source, tint }))
    }
    fn typography(&self, heading: bool) -> Option<Typography> {
        let layout = self.layout?;
        let font = layout.text.size(layout.font_size);
        let leading = f32::from_bits(layout.text.start.leading);
        Some(Typography {
            font: (layout.text.font && !heading).then_some(font),
            color: layout.text.colour.then_some(layout.color),
            weight: layout.text.scene_weight(heading).into(),
            own_weight: layout.text.own_weight.into(),
            alignment: layout.text.alignment(layout.direction),
            direction: if layout.text.directed {
                layout.direction as u32 + 1
            } else {
                0
            },
            baseline: layout.points()[4],
            line_height: font * leading,
            has_line_height: leading != 0.,
        })
    }
    pub fn paint_position(&self) -> Option<(bool, bool)> {
        let l = self.layout?;
        l.parent?;
        let policy = self
            .properties
            .string(StringProperty::ImageSource)
            .is_some_and(|s| s.starts_with("symbol:"));
        (l.relative || policy).then_some((l.relative, policy))
    }
}

/// The resolved typography of one text row in point units.
pub struct Typography {
    pub font: Option<f32>,
    pub color: Option<u32>,
    pub weight: u32,
    pub own_weight: u32,
    pub alignment: u32,
    pub direction: u32,
    pub baseline: f32,
    pub line_height: f32,
    pub has_line_height: bool,
}
