//! The word fit at a discretionary break and the glyph of the chosen break.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

/// What follows a soft hyphen and the spaces after it, which decides
/// whether a line wrapped after those spaces shows the hyphen.
#[derive(Clone, Copy, Debug)]
pub enum Following {
    WithinText,
    HangingItem,
    TrailingItem,
    Hidden,
}

#[derive(Clone, Debug)]
pub(super) struct SpacedHyphen {
    pub(super) cell: usize,
    pub(super) end: usize,
    pub(super) width: f64,
    pub(super) glyphs: ShapedRun,
    pub(super) following: Following,
}

/// The cell after the spaces that follow the soft hyphen at `cell`, and
/// what follows it there, or `None` where no wrap after it could show one.
pub fn following(
    flow: &Flow,
    styles: &[TextStyle],
    levels: &[Option<u8>],
    cell: usize,
) -> Option<(usize, Following)> {
    let style = flow.cells[cell].style;
    if flow.cells.get(cell + 1).is_some_and(|next| {
        next.ch == ' ' && styles[next.style].white_space == WhiteSpace::BreakSpaces
    }) {
        // A kept space fits separately. Its preceding word is still
        // offered with the discretionary glyph when deciding its bidi run.
        return Some((cell + 1, Following::Hidden));
    }
    let mut space = None;
    let mut end = cell + 1;
    while let Some(c) = flow.cells.get(end) {
        if c.ch == ' '
            && whitespace::phase_two(styles[c.style].white_space) != whitespace::Trailing::Keep
        {
            space.get_or_insert(end);
        } else if !c.kind.outside_line_breaking() {
            break;
        }
        end += 1;
    }
    let Some(space) = space else {
        return (end == flow.cells.len()).then_some((end, Following::Hidden));
    };
    let same_start =
        space == cell + 1 && flow.cells[space].style == style && flow.same_text_item(cell, space);
    let same_text = same_start
        && flow
            .cells
            .get(end)
            .is_some_and(|next| next.kind == ItemKind::Text && next.style == style)
        && flow.cells[space..end]
            .iter()
            .all(|c| c.ch == ' ' && c.style == style)
        && flow.same_text_item(space, end)
        && levels[space] == levels[end];
    let hanging = whitespace::phase_two(styles[flow.cells[space].style].white_space)
        == whitespace::Trailing::Hang;
    let trailing_item = same_start
        && hanging
        && end < flow.cells.len()
        && flow.same_text_item(cell, end - 1)
        && flow.cells[space..end].iter().all(|c| c.ch == ' ')
        && flow.opens_inline_at(flow.byte(end));
    let following = if same_text {
        Following::WithinText
    } else if trailing_item {
        Following::TrailingItem
    } else if !same_start && hanging {
        Following::HangingItem
    } else {
        Following::Hidden
    };
    Some((end, following))
}

/// A soft wrap trims the separator after an untaken discretionary. It can
/// leave a distinct zero-width bidi fragment where that separator changes
/// level. A hanging separator already has a fragment of its own.
pub(super) fn hidden_piece(p: &Prepared, cell: usize, start: usize, end: usize) -> bool {
    p.spaced_hyphen(start, end).is_some_and(|h| {
        h.cell == cell
            && (whitespace::phase_two(p.styles[p.flow.cells[cell].style].white_space)
                == whitespace::Trailing::Hang
                || cell > 0 && p.bidi.levels.get(cell - 1) == p.bidi.levels.get(cell + 1))
    })
}

impl Following {
    /// Whether a line wrapped after the spaces shows the hyphen, given the
    /// line's advance through them.
    pub fn shows(self, through_spaces: f64, available: f64) -> bool {
        match self {
            Self::WithinText => true,
            Self::HangingItem => !fits(through_spaces, available),
            Self::Hidden | Self::TrailingItem => false,
        }
    }
}

impl SpacedHyphen {
    pub(super) fn selection_extension(
        &self,
        p: &Prepared,
        first: usize,
        before: f64,
        available: f64,
    ) -> Option<(LineSelectionExtension, LayoutUnit)> {
        let space = self.cell + 1;
        if !matches!(self.following, Following::TrailingItem)
            || !fits(before, available)
            || fits(before + p.prefix[space + 1] - p.prefix[space], available)
        {
            return None;
        }
        let width = unit(self.width, Rounding::NearestAway);
        let signed = |rtl| if rtl { LayoutUnit::ZERO - width } else { width };
        Some((
            LineSelectionExtension {
                source: p.flow.cells[first].source.start..p.flow.cells[self.end - 1].source.end,
                advance: signed(p.bases[self.cell] == 1),
            },
            signed(p.bidi.levels[space].is_some_and(|level| level % 2 != 0)),
        ))
    }

    pub(super) fn shows(&self, through_spaces: f64, available: f64) -> bool {
        self.following.shows(through_spaces, available)
    }
}

/// Empty decorations that push a fitting hyphenated word past the offer
/// follow the unhyphenated word. An opening inline starts a fresh item.
pub(super) fn decoration_displaces(
    p: &Prepared,
    cell: usize,
    end: usize,
    word: f64,
    available: f64,
) -> bool {
    cell + 1 < end
        && fits(word, available)
        && !fits(word + (p.prefix[end] - p.prefix[cell + 1]), available)
        && !p.flow.opens_inline_at(p.flow.byte(end))
}
