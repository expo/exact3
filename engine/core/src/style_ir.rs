//! A plan supplies each subject's compiled rule set. One immutable program can
//! be shared by all instances of a row template.
mod wire;
use crate::CoreFault::{self, MalformedStyle};
use alloc::{rc::Rc, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StylePropId(pub u16);
impl StylePropId {
    pub const WIDTH: Self = Self(1);
    pub const HEIGHT: Self = Self(2);
    pub const COLOR: Self = Self(3);
    pub const FONT_SIZE: Self = Self(4);
    pub const DIRECTION: Self = Self(5);
    pub const DISPLAY: Self = Self(6);
    pub const FLEX_DIRECTION: Self = Self(7);
    pub const ALIGN: Self = Self(8);
    pub const PADDING: Self = Self(9);
    pub const GAP: Self = Self(10);
    pub const BORDER: Self = Self(11);
    pub fn custom(token: u16) -> Result<Self, CoreFault> {
        if token >= 0x8000 {
            return Err(MalformedStyle);
        }
        Ok(Self(token | 0x8000))
    }
    fn accepts(self, v: StyleValue) -> bool {
        use StyleValue::*;
        match self {
            Self::WIDTH | Self::HEIGHT => matches!(v, Length(_) | Percent(_) | Auto | Calc(_)),
            Self::GAP | Self::PADDING | Self::BORDER | Self::FONT_SIZE => {
                matches!(v, Length(_) | Percent(_) | Calc(_))
            }
            Self::COLOR => matches!(v, Color(_)),
            Self::DISPLAY => matches!(v, Display(_)),
            Self::FLEX_DIRECTION => matches!(v, FlexDirection(_)),
            Self::ALIGN => matches!(v, Align(_)),
            Self::DIRECTION => matches!(v, Direction(_)),
            Self(id) => id >= 0x8000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalcExpr {
    pub length: i32,
    pub basis_points: i32,
}
impl CalcExpr {
    /// Lengths use 1/64 px and 10,000 basis points equal 100%.
    pub fn evaluate(self, basis: i32) -> Result<i32, CoreFault> {
        let result =
            i64::from(self.length) + i64::from(basis) * i64::from(self.basis_points) / 10_000;
        i32::try_from(result).map_err(|_| CoreFault::IntegerOverflow)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Block,
    Flex,
    None,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    Column,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    Stretch,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Ltr,
    Rtl,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleValue {
    Length(i32),
    Percent(i32),
    Auto,
    Color(u32),
    Display(Display),
    FlexDirection(FlexDirection),
    Align(Align),
    Direction(Direction),
    Calc(CalcExpr),
}
impl StyleValue {
    pub fn length(self, basis: i32) -> Result<Option<i32>, CoreFault> {
        match self {
            Self::Auto => Ok(None),
            Self::Length(x) => Ok(Some(x)),
            Self::Percent(p) => CalcExpr {
                length: 0,
                basis_points: p,
            }
            .evaluate(basis)
            .map(Some),
            Self::Calc(c) => c.evaluate(basis).map(Some),
            _ => Err(MalformedStyle),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleOperand {
    Value(StyleValue),
    Var {
        token: u16,
        fallback: Option<StyleValue>,
    },
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selector {
    pub hover: bool,
    pub focus: bool,
    pub last_child: bool,
    pub attribute: Option<(u16, u16)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyleRule {
    pub selector: Selector,
    pub specificity: u16,
    pub order: u32,
    pub property: StylePropId,
    pub operand: StyleOperand,
}
impl StyleRule {
    fn validate(self) -> Result<(), CoreFault> {
        self.property.validate_operand(self.operand)
    }
}
impl StylePropId {
    fn validate_operand(self, operand: StyleOperand) -> Result<(), CoreFault> {
        if !(Self::WIDTH.0..=Self::BORDER.0).contains(&self.0) && self.0 < 0x8000 {
            return Err(MalformedStyle);
        }
        let value = match operand {
            StyleOperand::Value(v) => Some(v),
            StyleOperand::Var { token, fallback } => {
                StylePropId::custom(token)?;
                fallback
            }
        };
        if value.is_some_and(|v| !self.accepts(v)) {
            return Err(MalformedStyle);
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Input {
    Hover,
    Focus,
    Last,
    Attribute(u16),
}
impl Selector {
    fn inputs(self) -> impl Iterator<Item = Input> {
        [
            self.hover.then_some(Input::Hover),
            self.focus.then_some(Input::Focus),
            self.last_child.then_some(Input::Last),
            self.attribute.map(|a| Input::Attribute(a.0)),
        ]
        .into_iter()
        .flatten()
    }
}
#[derive(Clone, Copy, Debug)]
pub enum StateChange {
    Hover(bool),
    Focus(bool),
    Attribute(u16, Option<u16>),
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SelectorState {
    hover: bool,
    focus: bool,
    last: bool,
    attrs: Vec<(u16, u16)>,
}
fn copy_slice<T: Copy>(slice: &[T]) -> Result<Vec<T>, CoreFault> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(slice.len())?;
    copy.extend_from_slice(slice);
    Ok(copy)
}
impl SelectorState {
    pub(crate) fn try_copy(&self) -> Result<Self, CoreFault> {
        Ok(Self {
            attrs: copy_slice(&self.attrs)?,
            hover: self.hover,
            focus: self.focus,
            last: self.last,
        })
    }
    fn matches(&self, s: Selector) -> bool {
        (!s.hover || self.hover)
            && (!s.focus || self.focus)
            && (!s.last_child || self.last)
            && s.attribute.is_none_or(|pair| self.attrs.contains(&pair))
    }
    fn set(&mut self, input: Input, value: Option<u16>) -> Result<bool, CoreFault> {
        let flag = match input {
            Input::Hover => &mut self.hover,
            Input::Focus => &mut self.focus,
            Input::Last => &mut self.last,
            Input::Attribute(k) => {
                if let Some(i) = self.attrs.iter().position(|p| p.0 == k) {
                    if value == Some(self.attrs[i].1) {
                        return Ok(false);
                    }
                    if let Some(v) = value {
                        self.attrs[i].1 = v;
                    } else {
                        self.attrs.swap_remove(i);
                    }
                } else if let Some(v) = value {
                    self.attrs.try_reserve(1)?;
                    self.attrs.push((k, v));
                } else {
                    return Ok(false);
                }
                return Ok(true);
            }
        };
        Ok(core::mem::replace(flag, value.is_some()) != value.is_some())
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct StyleIr {
    rules: Vec<StyleRule>,
    // Inverse of rule -> inputs. A non-subscribed event never enters the cascade.
    subscriptions: Vec<(Input, usize)>,
}
impl StyleIr {
    pub fn compile(rules: &[StyleRule]) -> Result<Self, CoreFault> {
        for rule in rules {
            rule.validate()?;
        }
        let mut sorted = Vec::new();
        sorted.try_reserve_exact(rules.len())?;
        sorted.extend_from_slice(rules);
        // Stable declaration order, including ties in a single declaration block.
        sorted.sort_by_key(|r| (r.specificity, r.order));
        let mut subscriptions = Vec::new();
        for (i, rule) in sorted.iter().enumerate() {
            for input in rule.selector.inputs() {
                subscriptions.try_reserve(1)?;
                subscriptions.push((input, i));
            }
        }
        subscriptions.sort_unstable();
        Ok(Self {
            rules: sorted,
            subscriptions,
        })
    }
    fn subscribers(&self, input: Input) -> &[(Input, usize)] {
        let start = self.subscriptions.partition_point(|s| s.0 < input);
        let end = self.subscriptions.partition_point(|s| s.0 <= input);
        &self.subscriptions[start..end]
    }
}

/// Typed inline declarations supplied by live scalar bindings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InlineStyle(Vec<(u16, StyleOperand)>);
impl InlineStyle {
    pub(crate) fn try_copy(&self) -> Result<Self, CoreFault> {
        Ok(Self(copy_slice(&self.0)?))
    }
    pub(crate) fn set(
        &mut self,
        p: StylePropId,
        value: Option<StyleOperand>,
    ) -> Result<bool, CoreFault> {
        if let Some(v) = value {
            p.validate_operand(v)?;
        } else if !(StylePropId::WIDTH.0..=StylePropId::BORDER.0).contains(&p.0) && p.0 < 0x8000 {
            return Err(MalformedStyle);
        }
        match (self.0.binary_search_by_key(&p.0, |pair| pair.0), value) {
            (Ok(i), Some(v)) => Ok(core::mem::replace(&mut self.0[i].1, v) != v),
            (Ok(i), None) => {
                self.0.remove(i);
                Ok(true)
            }
            (Err(i), Some(v)) => {
                self.0.try_reserve(1)?;
                self.0.insert(i, (p.0, v));
                Ok(true)
            }
            (Err(_), None) => Ok(false),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyleSite(Option<Rc<StyleIr>>);
impl StyleSite {
    pub fn new(program: StyleIr) -> Self {
        if program.rules.is_empty() {
            Self::default()
        } else {
            Self(Some(Rc::new(program)))
        }
    }
    fn update(
        &self,
        state: &mut SelectorState,
        input: Input,
        value: Option<u16>,
    ) -> Result<bool, CoreFault> {
        let subscribers = self.0.as_ref().map_or(&[][..], |ir| ir.subscribers(input));
        if subscribers.is_empty() {
            state.set(input, value)?;
            return Ok(false);
        }
        let ir = self.0.as_ref().expect("subscribed program");
        // Only this input changes. A matching conjunction can therefore only
        // enter or leave when its own predicate changes.
        let mut next = state.try_copy()?;
        if !next.set(input, value)? {
            return Ok(false);
        }
        let changed = subscribers.iter().any(|&(_, i)| {
            let selector = ir.rules[i].selector;
            state.matches(selector) != next.matches(selector)
        });
        *state = next;
        Ok(changed)
    }
    pub(crate) fn event(
        &self,
        state: &mut SelectorState,
        change: StateChange,
    ) -> Result<bool, CoreFault> {
        let (input, value) = match change {
            StateChange::Hover(on) => (Input::Hover, on.then_some(1)),
            StateChange::Focus(on) => (Input::Focus, on.then_some(1)),
            StateChange::Attribute(k, v) => (Input::Attribute(k), v),
        };
        self.update(state, input, value)
    }
    pub(crate) fn last(&self, state: &mut SelectorState, last: bool) -> Result<bool, CoreFault> {
        self.update(state, Input::Last, last.then_some(1))
    }
    pub(crate) fn compute(
        &self,
        state: &SelectorState,
        inline: &InlineStyle,
        parent: Option<&ComputedStyle>,
    ) -> Result<ComputedStyle, CoreFault> {
        let mut style = ComputedStyle::default();
        if let Some(p) = parent {
            style.color = p.color;
            style.direction = p.direction;
            style.font_size = p.font_size;
            style.tokens.try_reserve_exact(p.tokens.len())?;
            style.tokens.extend_from_slice(&p.tokens);
        }
        let rules = self.0.as_ref().map_or(&[][..], |ir| ir.rules.as_slice());
        let mut winners = [None; StylePropId::BORDER.0 as usize];
        let mut custom = Vec::new();
        let cascade = rules
            .iter()
            .filter(|r| state.matches(r.selector))
            .map(|r| (r.property.0, r.operand))
            .chain(inline.0.iter().copied());
        for (property, operand) in cascade {
            if property < 0x8000 {
                winners[usize::from(property) - 1] = Some(operand);
            } else {
                set_token(&mut custom, property & 0x7fff, operand)?;
            }
        }
        // Resolve custom declarations against this element before inheritance.
        // A local invalid declaration masks an inherited value of the same name.
        for &(token, _) in &custom {
            let resolved = resolve(token, &custom, parent, &mut Vec::new())?;
            set_token(&mut style.tokens, token, resolved)?;
        }
        for (i, operand) in winners.into_iter().enumerate() {
            let Some(op) = operand else { continue };
            let prop = StylePropId(i as u16 + 1);
            let value = match op {
                StyleOperand::Value(v) => Some(v),
                StyleOperand::Var { token, fallback } => style.token(token).or(fallback),
            };
            if let Some(v) = value.filter(|&v| prop.accepts(v)) {
                style.apply(prop, v, parent.map_or(16 * 64, |p| p.font_size))?;
            }
        }
        Ok(style)
    }
}
fn set_token<T>(v: &mut Vec<(u16, T)>, k: u16, value: T) -> Result<(), CoreFault> {
    match v.binary_search_by_key(&k, |p| p.0) {
        Ok(i) => v[i].1 = value,
        Err(i) => {
            v.try_reserve(1)?;
            v.insert(i, (k, value));
        }
    }
    Ok(())
}
fn resolve(
    k: u16,
    local: &[(u16, StyleOperand)],
    parent: Option<&ComputedStyle>,
    path: &mut Vec<u16>,
) -> Result<Option<StyleValue>, CoreFault> {
    // Follow the single var edge iteratively. No author-controlled stack depth.
    let mut current = k;
    let mut fallback = None;
    loop {
        if let Some(i) = path.iter().position(|&n| n == current) {
            // Fallbacks on the cycle itself cannot make a cyclic variable valid.
            return Ok(path[..i].iter().rev().find_map(|id| {
                let i = local.binary_search_by_key(id, |p| p.0).ok()?;
                match local[i].1 {
                    StyleOperand::Var { fallback, .. } => fallback,
                    _ => None,
                }
            }));
        }
        let Ok(i) = local.binary_search_by_key(&current, |p| p.0) else {
            return Ok(parent.and_then(|p| p.token(current)).or(fallback));
        };
        match local[i].1 {
            StyleOperand::Value(v) => return Ok(Some(v)),
            StyleOperand::Var { token, fallback: f } => {
                path.try_reserve(1)?;
                path.push(current);
                current = token;
                fallback = f.or(fallback);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComputedStyle {
    pub width: StyleValue,
    pub height: StyleValue,
    pub padding: StyleValue,
    pub gap: StyleValue,
    pub border: StyleValue,
    pub color: u32,
    pub font_size: i32,
    pub direction: Direction,
    pub display: Display,
    pub flex_direction: FlexDirection,
    pub align: Align,
    pub(crate) inherits: u8,
    tokens: Vec<(u16, Option<StyleValue>)>,
}
impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            width: StyleValue::Auto,
            height: StyleValue::Auto,
            padding: StyleValue::Length(0),
            gap: StyleValue::Length(0),
            border: StyleValue::Length(0),
            color: 0x000000ff,
            font_size: 16 * 64,
            direction: Direction::Ltr,
            display: Display::Block,
            flex_direction: FlexDirection::Row,
            align: Align::Stretch,
            inherits: 15,
            tokens: Vec::new(),
        }
    }
}
impl ComputedStyle {
    pub(crate) fn try_copy(&self) -> Result<Self, CoreFault> {
        Ok(Self {
            tokens: copy_slice(&self.tokens)?,
            ..*self
        })
    }
    pub(crate) fn layout_equal(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.padding == other.padding
            && self.gap == other.gap
            && self.border == other.border
            && self.display == other.display
            && self.font_size == other.font_size
            && self.direction == other.direction
            && self.flex_direction == other.flex_direction
            && self.align == other.align
    }
    pub fn token(&self, k: u16) -> Option<StyleValue> {
        self.tokens
            .binary_search_by_key(&k, |p| p.0)
            .ok()
            .and_then(|i| self.tokens[i].1)
    }
    pub(crate) fn inherited_changes(&self, other: &Self) -> u8 {
        u8::from(self.color != other.color)
            | u8::from(self.font_size != other.font_size) << 1
            | u8::from(self.direction != other.direction) << 2
            | u8::from(self.tokens != other.tokens) << 3
    }
    fn apply(&mut self, p: StylePropId, v: StyleValue, parent_font: i32) -> Result<(), CoreFault> {
        use StylePropId as P;
        match (p, v) {
            (P::COLOR, _) => self.inherits &= !1,
            (P::FONT_SIZE, StyleValue::Length(_)) => self.inherits &= !2,
            (P::DIRECTION, _) => self.inherits &= !4,
            _ => {}
        }
        match (p, v) {
            (P::WIDTH, v) => self.width = v,
            (P::HEIGHT, v) => self.height = v,
            (P::PADDING, v) => self.padding = v,
            (P::GAP, v) => self.gap = v,
            (P::BORDER, v) => self.border = v,
            (P::COLOR, StyleValue::Color(c)) => self.color = c,
            (P::FONT_SIZE, v) => {
                self.font_size = v.length(parent_font)?.ok_or(MalformedStyle)?.max(0)
            }
            (P::DISPLAY, StyleValue::Display(d)) => self.display = d,
            (P::FLEX_DIRECTION, StyleValue::FlexDirection(d)) => self.flex_direction = d,
            (P::ALIGN, StyleValue::Align(a)) => self.align = a,
            (P::DIRECTION, StyleValue::Direction(d)) => self.direction = d,
            _ => return Err(MalformedStyle),
        }
        Ok(())
    }
}
