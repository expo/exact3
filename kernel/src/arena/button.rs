//! Semantic button faces, shared by host queries and layout. LLP 1069.011.001 D1–D3.
use super::*;
use crate::text::WhiteSpaceExt;
use crate::{ButtonFaceStyle, ButtonImagePlacement, ControlKind, PressFace};

const TITLE_ROWS: &[StyleId] = &[
    StyleId::FontSize,
    StyleId::FontWeight,
    StyleId::TextColor,
    StyleId::WhiteSpace,
    StyleId::LineClamp,
    StyleId::TextAlign,
];

fn mask(rows: &[StyleId]) -> StyleMask {
    let mut mask = StyleMask::EMPTY;
    for &row in rows {
        mask.set(row);
    }
    mask
}

impl NodeArena {
    /// Whether a slot is a `<button>` element on the web: a Pressable,
    /// whatever its ARIA role, unless an `href` makes it an `<a>`.
    pub(crate) fn is_button(&self, slot: u32) -> bool {
        self.node_type(slot) == NodeType::Pressable
            && self.props(slot).str(crate::PropId::Href).is_none()
    }

    pub(crate) fn is_native_button(&self, slot: u32) -> bool {
        ControlKind::of(self.node_type(slot), self.props(slot)) == Some(ControlKind::Button)
    }

    fn neutral_bar_symbol(&self, slot: u32) -> Option<(f32, f32)> {
        self.children(slot)
            .iter()
            .find_map(|&child| self.bar_symbol_size(child))
            .map(|size| (self.root_font_size(), size))
    }

    pub(crate) fn neutral_tab_root(&self, slot: u32) -> Option<f32> {
        (self.is_neutral_tab(slot)
            && self.is_native_button(slot)
            && matches!(
                self.props(slot)
                    .str(PropId::ButtonStyle)
                    .unwrap_or("bordered"),
                "bordered" | "gray"
            ))
        .then(|| self.root_font_size())
    }

    pub(crate) fn neutral_tab_min_height(&self, slot: u32) -> Option<f32> {
        let root = self.neutral_tab_root(slot)?;
        let own = self.style(slot);
        if own.mask.union(own.written).has(StyleId::MinHeight) {
            return None;
        }
        // A known authored height bypasses the intrinsic measurement;
        // CSS's minimum must also constrain that engine size.
        crate::style::metrics::length_in(
            crate::generated::metric::TABBAR_HEIGHT,
            crate::style::metrics::Column::Neutral,
            self.computed_source(slot, StyleId::FontSize).font_size,
            root,
        )
    }

    fn neutral_role_floor(&self, slot: u32) -> bool {
        if matches!(
            self.props(slot).str(PropId::AccessibilityRole),
            Some("tab" | "radio")
        ) {
            return true;
        }
        self.neutral_menu_row(slot)
    }

    fn neutral_menu_row(&self, slot: u32) -> bool {
        let mut parent = self.parent(slot);
        while let Some(at) = parent {
            if self.props(at).str(PropId::AccessibilityRole) == Some("menu")
                || self.alert_state.choosers.contains(at)
            {
                return true;
            }
            parent = self.parent(at);
        }
        false
    }

    /// Whether a popover a shown source opens is a chooser, as the web's
    /// `beforetoggle` handler marks `data-exact-chooser`
    /// (navigation/popover.js): an `alertdialog` with no text of its own and
    /// no input anywhere in it.
    pub(crate) fn chooser_shape(&self, slot: u32) -> bool {
        let props = self.props(slot);
        props.str(PropId::AccessibilityRole) == Some("alertdialog")
            && props.get(PropId::Popover).is_some()
            && !self
                .children(slot)
                .iter()
                .any(|&c| self.node_type(c) == NodeType::Text)
            && !self
                .subtree(slot)
                .iter()
                .any(|&c| match self.props(c).str(PropId::SemanticTag) {
                    Some(tag) => tag == "input",
                    None => {
                        self.node_type(c) == NodeType::TextInput
                            || (self.node_type(c) == NodeType::Control
                                && !matches!(
                                    self.props(c).str(PropId::Type),
                                    Some("button" | "select" | "progress")
                                ))
                    }
                })
    }

    pub(crate) fn neutral_sheet_word(&self, slot: u32) -> bool {
        if crate::style::metrics::column() != crate::style::metrics::Column::Neutral {
            return false;
        }
        let Some(face) = self.press_face(slot) else {
            return false;
        };
        if face.label.is_none()
            || face.title.is_some()
            || face.subtitle.is_some()
            || face.symbol.is_none()
        {
            return false;
        }
        if face.symbol.as_deref() == Some("close")
            && self.parent(slot).is_some_and(|parent| {
                self.children(parent)
                    .iter()
                    .take_while(|&&c| c != slot)
                    .any(|&c| self.props(c).str(PropId::AccessibilityRole) == Some("heading"))
            })
        {
            return false;
        }
        let modal = |s| self.props(s).str(PropId::NavigationPresentation) == Some("modal");
        let mut parent = self.parent(slot);
        while let Some(header) = parent {
            parent = self.parent(header);
            if self.props(header).str(PropId::SemanticTag) != Some("header") {
                continue;
            }
            let Some(container) = parent else { continue };
            let in_sheet = modal(container)
                || self.parent(container).is_some_and(|sheet| {
                    modal(sheet)
                        && self.children(sheet).first() == Some(&container)
                        && self.children(container).first() == Some(&header)
                });
            // Only a written `appearance: none` takes the header out of the
            // sheet's rule (`data-exact-said~="appearance"`, element.rs).
            let style = self.style(header);
            let unsaid = !(style.written.has(StyleId::Appearance)
                && style.appearance == crate::Appearance::None);
            if in_sheet && unsaid && !crate::bars::site_header(&FaceTree(self), header) {
                return true;
            }
        }
        false
    }

    pub(crate) fn press_face(&self, slot: u32) -> Option<PressFace> {
        if !self.is_native_button(slot) && self.node_type(slot) != NodeType::Pressable {
            return None;
        }
        let mut face = PressFace {
            label: self
                .props(slot)
                .str(PropId::AccessibilityLabel)
                .map(str::to_owned),
            fits: true,
            ..PressFace::default()
        };
        let (mut texts, mut images, mut badges) = (0, 0, Vec::new());
        for &child in self.children(slot) {
            match self.node_type(child) {
                NodeType::Text => {
                    texts += 1;
                    if texts <= 2 {
                        let mut runs = Vec::new();
                        self.text_runs(child, &mut runs);
                        let text: String = runs.iter().map(|r| &*r.text).collect();
                        let white_space = self
                            .computed_source(child, StyleId::WhiteSpace)
                            .white_space
                            .model();
                        let text = exact_textflow::collapse(&[text.as_str()], white_space)
                            .map_or(text, |collapsed| collapsed.runs.concat());
                        let text = (!text.is_empty()).then_some(text);
                        if texts == 1 {
                            face.title = text;
                        } else {
                            face.subtitle = text;
                        }
                    }
                }
                NodeType::Image => {
                    images += 1;
                    if images == 1 {
                        let source = self.props(child).str(PropId::ImageSource);
                        match source.and_then(|s| s.strip_prefix("symbol:")) {
                            Some(symbol) => face.symbol = Some(symbol.to_owned()),
                            None => {
                                face.raster = source.is_some_and(|s| !s.is_empty());
                                face.fits &= self
                                    .computed_source(child, StyleId::ImageRendering)
                                    .image_rendering
                                    == crate::ImageRendering::Auto;
                                face.image = source.filter(|s| !s.is_empty()).map(|s| {
                                    crate::control::ButtonRasterImage {
                                        view: self.local_id(child),
                                        source: s.to_owned(),
                                        size: self.intrinsic(child),
                                    }
                                });
                            }
                        }
                        face.leading = face.title.is_none() && face.subtitle.is_none();
                    }
                }
                _ if self.is_tab_badge(slot, child) => {
                    if let Some(text) = self.badge_text(child) {
                        badges.push(text);
                    }
                }
                _ => face.fits = false,
            }
        }
        face.fits &= texts <= 1 && images <= 1;
        // One badge box, or none: two are not a badge.
        if let [only] = badges.as_mut_slice() {
            face.badge = Some(std::mem::take(only));
        }
        face.placement = match (self.style(slot).flex_direction, face.leading) {
            (crate::FlexDirection::Column | crate::FlexDirection::ColumnReverse, true) => {
                ButtonImagePlacement::Top
            }
            (crate::FlexDirection::Column | crate::FlexDirection::ColumnReverse, false) => {
                ButtonImagePlacement::Bottom
            }
            (_, true) => ButtonImagePlacement::Leading,
            (_, false) => ButtonImagePlacement::Trailing,
        };
        Some(face)
    }

    /// Whether `child` is the badge of tab `slot` (LLP 1075.003 §9.9), which
    /// lowering admits beside a tab's face when the tab names its panel: a
    /// box whose only child is a text. It is no part of the face.
    pub(crate) fn is_tab_badge(&self, slot: u32, child: u32) -> bool {
        self.props(slot).str(PropId::AccessibilityRole) == Some("tab")
            && self
                .props(slot)
                .get(PropId::AccessibilityControls)
                .is_some()
            && self.node_type(child) == NodeType::View
            && matches!(self.children(child), [only] if self.node_type(*only) == NodeType::Text)
    }

    /// A tab's badge box's text, when the box shows: neither it nor its text
    /// is `display: none` or fully transparent, its fill is visible, and its
    /// text is not empty, as the Apple hosts' scan of the views had it.
    fn badge_text(&self, badge: u32) -> Option<String> {
        let text = *self.children(badge).first()?;
        let shown = |s: u32| {
            let style = self.style(s);
            style.display != crate::Display::None && style.opacity > 0.0
        };
        let fill = self.style(badge).background_color?;
        if !shown(badge)
            || !shown(text)
            || (fill.resolve(false).a() == 0 && fill.resolve(true).a() == 0)
        {
            return None;
        }
        let mut runs = Vec::new();
        self.text_runs(text, &mut runs);
        let words: String = runs.iter().map(|r| &*r.text).collect();
        let words = words.trim();
        (!words.is_empty()).then(|| words.to_owned())
    }

    pub(crate) fn button_face_style(&self, slot: u32) -> Option<ButtonFaceStyle> {
        let mut face = self.button_face_style_unresolved(slot)?;
        face.resolve_geometry(
            &self.env_of(slot),
            self.button_bases.get(&slot).copied().flatten(),
            self.frame(slot),
        );
        Some(face)
    }

    pub(crate) fn button_face_style_unresolved(&self, slot: u32) -> Option<ButtonFaceStyle> {
        if !self.is_native_button(slot) {
            return None;
        }
        let own = self.style(slot);
        let neutral_tab_root = self.neutral_tab_root(slot);
        let mut title_mask = mask(TITLE_ROWS);
        if crate::style::metrics::column() == crate::style::metrics::Column::Neutral {
            title_mask = title_mask.union(mask(&crate::TextStyle::ROWS));
        }
        let text_style = |child: Option<u32>| {
            let at = child.unwrap_or(slot);
            let mut style = self.computed_rows(at, title_mask);
            // Non-inheriting rows (line-clamp) also map from button to title.
            for &row in TITLE_ROWS {
                // A text style the title names gives its own (LLP 1115.000
                // D12.2).
                if !self.style(at).mask.has(row)
                    && own.mask.has(row)
                    && self.text_style_source(at, row).is_none()
                {
                    let mut one = StyleMask::EMPTY;
                    one.set(row);
                    style.copy_rows(own, one);
                }
            }
            style.mask = own.mask.union(self.style(at).mask).intersect(title_mask);
            // A text style's weight and leading (LLP 1115.000 D12.2) are the
            // title's as much as its own rows are.
            for row in [StyleId::FontWeight, StyleId::LineHeight] {
                if title_mask.has(row) && self.text_style_source(at, row).is_some() {
                    style.mask.set(row);
                }
            }
            // Bold Text's step (LLP 1115.000 D12.3) on the weight the title
            // has, the button's included, said so the host paints it.
            if self.bold_text {
                let family = self.computed_source(at, StyleId::FontFamily).font_family;
                let weight = self.emboldened(at, style.font_weight, family);
                if weight != style.font_weight {
                    style.font_weight = weight;
                    style.mask.set(StyleId::FontWeight);
                }
            }
            style
        };
        let texts: Vec<_> = self
            .children(slot)
            .iter()
            .copied()
            .filter(|&c| self.node_type(c) == NodeType::Text)
            .collect();
        let title = text_style(texts.first().copied());
        let image = self
            .children(slot)
            .iter()
            .copied()
            .find(|&c| self.node_type(c) == NodeType::Image);
        let mut symbol = image.map_or_else(StyleProps::default, |c| {
            self.computed_style(c, StyleMask::INHERITED)
        });
        symbol.mask = image
            .map_or(StyleMask::EMPTY, |c| self.style(c).mask)
            .intersect(mask(&[
                StyleId::TintColor,
                StyleId::SymbolRendering,
                StyleId::FontSize,
                StyleId::FontWeight,
            ]));
        if !symbol.mask.has(StyleId::FontSize)
            && !(neutral_tab_root.is_some() && symbol.written.has(StyleId::FontSize))
        {
            symbol.font_size = title.font_size;
        }
        if !symbol.mask.has(StyleId::FontWeight) {
            symbol.font_weight = title.font_weight;
        }
        let mut button = self.computed_style(slot, StyleMask::INHERITED);
        button.mask = own.mask.intersect(mask(&[
            StyleId::PaddingTop,
            StyleId::PaddingRight,
            StyleId::PaddingBottom,
            StyleId::PaddingLeft,
            StyleId::BorderRadiusTopLeft,
            StyleId::BorderRadiusTopRight,
            StyleId::BorderRadiusBottomRight,
            StyleId::BorderRadiusBottomLeft,
            StyleId::ControlSize,
            StyleId::ControlCornerStyle,
            StyleId::RowGap,
            StyleId::ColumnGap,
            StyleId::FlexDirection,
        ]));
        // A list's row inset (LLP 1138) is the padding the host measures and
        // places the title by, at an end its author wrote none of.
        if let Some([left, right]) = crate::rows::row_inset(self, slot) {
            for (id, length) in [(StyleId::PaddingLeft, left), (StyleId::PaddingRight, right)] {
                if !own.written.has(id) {
                    let side = match id {
                        StyleId::PaddingLeft => &mut button.padding_left,
                        _ => &mut button.padding_right,
                    };
                    *side = crate::style::Dimension::Points(length);
                    button.mask.set(id);
                }
            }
        }
        // The Neutral tab's floor is below an own minimum, including a clear.
        // Keep this provenance when narrowing the host's configuration rows.
        if neutral_tab_root.is_some() && own.mask.has(StyleId::MinHeight) {
            button.mask.set(StyleId::MinHeight);
        }
        let column = matches!(
            own.flex_direction,
            crate::FlexDirection::Column | crate::FlexDirection::ColumnReverse
        );
        let (gap_row, gap) = if column {
            (StyleId::RowGap, own.row_gap)
        } else {
            (StyleId::ColumnGap, own.column_gap)
        };
        Some(ButtonFaceStyle {
            root_font_size: self.root_font_size(),
            neutral_bar_symbol: self.neutral_bar_symbol(slot),
            neutral_tab_root,
            neutral_role_floor: self.neutral_role_floor(slot),
            neutral_menu_row: self.neutral_menu_row(slot),
            title,
            subtitle: texts.get(1).map(|&c| text_style(Some(c))),
            symbol,
            button,
            image_gap: own.mask.has(gap_row).then_some(gap),
            segment: self.segment_place(slot),
        })
    }
}

/// The arena as the shared header rules read it (`bars::site_header`).
struct FaceTree<'a>(&'a NodeArena);

impl crate::bars::Tree for FaceTree<'_> {
    type Node = u32;

    fn facts(&self, slot: u32) -> u32 {
        let arena = self.0;
        let node = crate::NodeFacts {
            id: arena.local_id(slot),
            node_type: arena.node_type(slot),
            style: arena.style(slot),
            props: arena.props(slot),
            has_looks: false,
            is_root: arena.parent(slot).is_none(),
            inline_run: false,
            symbol_color: false,
        };
        let press = arena.is_native_button(slot) || node.node_type == NodeType::Pressable;
        crate::bars::fact::of(&node, press, false, None)
    }

    fn children(&self, slot: u32) -> Vec<u32> {
        self.0.children(slot).to_vec()
    }
}
