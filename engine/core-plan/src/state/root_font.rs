use super::{ActionError, CoreFault, CoreVerdict, MountedState, Plan, SlotId, State, Turn, Value};
#[cfg(exact_core_no_std)]
use crate::vocab::no_std_prelude::*;
use exact_core::style_ir::BodyFont;

pub(super) fn readers<const SELECT: u32>(
    links: crate::Links,
    used: &crate::Counts,
) -> Option<exact_core::style_ir::named::NamedStyles> {
    links.styles?.named.or_else(|| {
        (SELECT & crate::ROOT_FONT != 0 && crate::sets_root_font(used))
            .then_some(exact_core::style_ir::named::BODY_READERS)
    })
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Size {
    Host,
    Fixed(BodyFont),
    Share(f64),
}

impl Size {
    fn parse(value: &Value) -> Option<Self> {
        if let Some(px) = value.as_number() {
            return BodyFont::from_points(px as f32).map(Self::Fixed);
        }
        match value.as_str()? {
            "medium" => Some(Self::Host),
            s => exact_num::css_percent(s).map(Self::Share),
        }
    }

    fn resolve(self, host: BodyFont) -> Result<BodyFont, CoreFault> {
        match self {
            Self::Host => Ok(host),
            Self::Fixed(size) => Ok(size),
            Self::Share(ratio) => BodyFont::at((f64::from(host.points()) * ratio) as f32)?
                .ok_or(CoreFault::InvalidPlan),
        }
    }
}

pub(super) struct RootFont {
    host: BodyFont,
    pub(super) size: Size,
    roots: Vec<SlotId>,
    forward: bool,
}

impl RootFont {
    pub(super) fn new(
        plan: &Plan,
        order: &[exact_plan::NodesId],
        host: BodyFont,
        forward: bool,
    ) -> Self {
        let roots = order
            .iter()
            .enumerate()
            .filter(|(_, id)| plan.node(**id).parent.is_none())
            .map(|(index, _)| SlotId::initial(index as u32))
            .collect();
        Self {
            host,
            size: Size::Host,
            roots,
            forward,
        }
    }

    pub(super) fn stage(
        &self,
        turn: &mut Turn<'_>,
        commands: &mut Vec<(String, Vec<Value>)>,
        journal: &mut Vec<String>,
    ) -> Result<Option<Size>, CoreFault> {
        let mut next = None;
        commands.retain(|(name, args)| {
            if name != crate::support::ROOT_FONT_COMMAND {
                return true;
            }
            let size = match args.as_slice() {
                [value] => Size::parse(value),
                _ => None,
            };
            if let Some(pair) = size.and_then(|s| s.resolve(self.host).ok().map(|body| (s, body))) {
                next = Some(pair);
                self.forward
            } else {
                let mut shown = String::new();
                if let [value] = args.as_slice() {
                    crate::untyped(value, &mut shown);
                }
                journal.push(format!(
                    "{name}({shown}) refused. Use a positive size or percentage, or medium."
                ));
                false
            }
        });
        if let Some((_, body)) = next {
            turn.set_body_font(&self.roots, body)?;
        }
        Ok(next.map(|(size, _)| size))
    }
}

// Only a product that selects the command extends its boxed state.
pub(super) type WithFont = (State, Option<RootFont>);

impl<const DATA: bool, const SELECT: u32> super::Session<DATA, SELECT> {
    /// A key can pin the current size without changing the rendered body.
    pub fn root_font_preference(&self) -> Option<impl Copy + PartialEq> {
        if SELECT & crate::ROOT_FONT == 0 {
            return None;
        }
        let (_, font) = self.state.0.as_deref()?.downcast_ref::<WithFont>()?;
        Some(font.as_ref()?.size)
    }
}

impl<const SELECT: u32> MountedState<SELECT> {
    pub(super) fn parts_mut(&mut self) -> Option<(&mut State, Option<&mut RootFont>)> {
        if SELECT & crate::STATEFUL == 0 {
            return None;
        }
        let state = self.0.as_deref_mut()?;
        if const { SELECT & crate::ROOT_FONT != 0 } {
            let (state, font) = state.downcast_mut::<WithFont>()?;
            Some((state, font.as_mut()))
        } else {
            Some((state.downcast_mut()?, None))
        }
    }

    pub(super) fn effective(&mut self, host: BodyFont) -> Result<BodyFont, ActionError> {
        if SELECT & crate::ROOT_FONT == 0 {
            return Ok(host);
        }
        match self.parts_mut() {
            Some((_, Some(font))) => font.size.resolve(host).map_err(|fault| {
                ActionError::Core(CoreVerdict::Refused(exact_core::RefusalCause::Fault(fault)))
            }),
            _ => Ok(host),
        }
    }

    pub(super) fn resized(
        &mut self,
        host: BodyFont,
        result: Result<(), ActionError>,
    ) -> Result<(), ActionError> {
        if SELECT & crate::ROOT_FONT == 0 {
            return result;
        }
        result?;
        if let Some((_, Some(font))) = self.parts_mut() {
            font.host = host;
        }
        Ok(())
    }
}
