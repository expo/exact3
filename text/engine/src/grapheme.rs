use exact_text_tables::{
    grapheme_break_class, indic_conjunct_break, is_extended_pictographic, GraphemeBreakClass as G,
    IndicConjunctBreak as I,
};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct GraphemeState {
    previous: Option<G>,
    ri_odd: bool,
    linker: bool,
    pictographic: bool,
    pictographic_zwj: bool,
}
impl GraphemeState {
    /// Consumes one scalar and reports a boundary immediately before it.
    pub fn advance(&mut self, ch: char) -> bool {
        use G::*;
        let current = grapheme_break_class(ch);
        let indic = indic_conjunct_break(ch);
        let pict = is_extended_pictographic(ch);
        let split = match (self.previous, current) {
            (None, _) => true,
            (Some(CR), LF) => false,
            (Some(Control | CR | LF), _) | (_, Control | CR | LF) => true,
            (Some(L), L | V | LV | LVT) | (Some(LV | V), V | T) | (Some(LVT | T), T) => false,
            (_, Extend | ZWJ | SpacingMark) | (Some(Prepend), _) => false,
            _ if self.linker && indic == I::Consonant => false,
            _ if self.pictographic_zwj && pict => false,
            (Some(RegionalIndicator), RegionalIndicator) => !self.ri_odd,
            _ => true,
        };
        self.ri_odd = current == RegionalIndicator && !self.ri_odd;
        self.linker = indic == I::Linker || (indic == I::Extend && self.linker);
        self.pictographic_zwj = self.pictographic && current == ZWJ;
        self.pictographic = pict || (current == Extend && self.pictographic);
        self.previous = Some(current);
        split
    }
}
pub fn boundaries(text: &str) -> Vec<usize> {
    let mut state = GraphemeState::default();
    text.char_indices()
        .filter_map(|(i, c)| state.advance(c).then_some(i))
        .chain([text.len()])
        .collect()
}
