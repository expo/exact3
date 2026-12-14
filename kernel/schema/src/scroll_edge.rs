use crate::{SafeAreaEdges as Edges, ScrollEdgeEffect};

impl ScrollEdgeEffect {
    /// A uniform effect or a comma-separated list of edge sets ending in a style.
    /// An automatic edge is absent from both sets. A logical automatic beside
    /// a styled physical side would lose its precedence, so refuse that pair.
    pub fn parse_style(text: &str) -> Option<u16> {
        if let Some(uniform) = Self::from_name(text.trim()) {
            return Some(uniform as u16);
        }
        let (mut soft, mut hard, mut automatic) = (0, 0, 0);
        for item in text.split(',') {
            let (names, word) = item.trim().rsplit_once(|c: char| c.is_ascii_whitespace())?;
            let bits = Edges::bits(names)?;
            if bits == 0 || (soft | hard | automatic) & bits != 0 {
                return None;
            }
            match Self::from_name(word)? {
                Self::Automatic => automatic |= bits,
                Self::Soft => soft |= bits,
                Self::Hard => hard |= bits,
                Self::None => return None,
            }
        }
        let logical = Edges::Start.keyword_bits() | Edges::End.keyword_bits();
        let sides = Edges::Left.keyword_bits() | Edges::Right.keyword_bits();
        if automatic & logical != 0 && (soft | hard) & sides != 0 {
            return None;
        }
        Some((u16::from(soft) << 2) | (u16::from(hard) << 8))
    }

    /// Unpack the validated uniform effect, soft edges and hard edges for the presenter.
    pub fn unpack_style(code: u16) -> (u32, u32, u32) {
        let code = u32::from(code);
        (code & 3, (code >> 2) & 63, (code >> 8) & 63)
    }
}
