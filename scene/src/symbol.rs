use crate::ImageStyle;

impl ImageStyle {
    /// Shared by direct scene publication and the image host's snapshot bridge.
    pub fn for_image(
        node: u32,
        fit: u32,
        extend: u32,
        tint: Option<[u32; 2]>,
        symbol_ink: u32,
        rendering: u32,
        palette: &[[u32; 3]],
    ) -> Option<Self> {
        if fit == 0 && extend == 0 && tint.is_none() && symbol_ink == 0 && rendering == 0 {
            return None;
        }
        let [light, dark] = tint.unwrap_or_default();
        let mut row = Self {
            node,
            fit,
            extend,
            tint: tint.is_some().into(),
            light,
            dark,
            symbol_ink,
            symbol_rendering: rendering,
            palette_count: palette.len() as u32,
            ..Self::default()
        };
        if let [a, ..] = palette {
            [row.palette_1_light, row.palette_1_dark, row.palette_1_role] = *a;
        }
        if let [_, b, ..] = palette {
            [row.palette_2_light, row.palette_2_dark, row.palette_2_role] = *b;
        }
        if let [_, _, c] = palette {
            [row.palette_3_light, row.palette_3_dark, row.palette_3_role] = *c;
        }
        Some(row)
    }
}
