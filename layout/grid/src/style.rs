use exact_layout::*;

pub(crate) fn reads_basis(value: LengthValue, calc: &CalcTable) -> bool {
    match value {
        LengthValue::Percent(_) => true,
        LengthValue::Calc(id) => calc.get(id).fraction != 0.,
        _ => false,
    }
}

pub(crate) fn as_self(value: AlignItems) -> AlignSelf {
    match value {
        AlignItems::Normal => AlignSelf::Normal,
        AlignItems::Stretch => AlignSelf::Stretch,
        AlignItems::Start | AlignItems::FlexStart => AlignSelf::Start,
        AlignItems::End | AlignItems::FlexEnd => AlignSelf::End,
        AlignItems::Center => AlignSelf::Center,
        AlignItems::Baseline => AlignSelf::Baseline,
    }
}

pub(crate) fn resolve_alignment(
    value: GridAlignment,
    fallback: AlignSelf,
    axis: usize,
    parent: Writing,
    child: Writing,
) -> (AlignSelf, bool) {
    let reversed = if axis == 0 {
        parent.direction != child.direction
    } else {
        (parent.mode == WritingMode::VerticalRl) != (child.mode == WritingMode::VerticalRl)
    };
    let edges = if reversed {
        [AlignSelf::End, AlignSelf::Start]
    } else {
        [AlignSelf::Start, AlignSelf::End]
    };
    match value {
        GridAlignment::Standard(AlignSelf::Auto) => (fallback, false),
        GridAlignment::Standard(align) => (align, false),
        GridAlignment::Safe(align) => (align, true),
        GridAlignment::SelfStart { safe } => (edges[0], safe),
        GridAlignment::SelfEnd { safe } => (edges[1], safe),
        GridAlignment::Left { safe } | GridAlignment::Right { safe } => {
            let is_left = matches!(value, GridAlignment::Left { .. });
            let start = axis == 0
                && parent.mode == WritingMode::HorizontalTb
                && (parent.direction == Direction::Ltr) == is_left;
            let align = if start || axis != 0 || parent.mode != WritingMode::HorizontalTb {
                AlignSelf::Start
            } else {
                AlignSelf::End
            };
            (align, safe)
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum ContentAlign {
    Start,
    End,
    Center,
    Between,
    Around,
    Evenly,
    Stretch,
}

impl From<JustifyContent> for ContentAlign {
    fn from(v: JustifyContent) -> Self {
        match v {
            JustifyContent::Normal | JustifyContent::Stretch => Self::Stretch,
            JustifyContent::Start | JustifyContent::FlexStart => Self::Start,
            JustifyContent::End | JustifyContent::FlexEnd => Self::End,
            JustifyContent::Center => Self::Center,
            JustifyContent::SpaceBetween => Self::Between,
            JustifyContent::SpaceAround => Self::Around,
            JustifyContent::SpaceEvenly => Self::Evenly,
        }
    }
}

impl From<AlignContent> for ContentAlign {
    fn from(v: AlignContent) -> Self {
        match v {
            AlignContent::Normal | AlignContent::Stretch => Self::Stretch,
            AlignContent::Start | AlignContent::FlexStart | AlignContent::Baseline => Self::Start,
            AlignContent::End | AlignContent::FlexEnd => Self::End,
            AlignContent::Center => Self::Center,
            AlignContent::SpaceBetween => Self::Between,
            AlignContent::SpaceAround => Self::Around,
            AlignContent::SpaceEvenly => Self::Evenly,
        }
    }
}
