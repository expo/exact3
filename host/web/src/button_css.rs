/// Face layout metadata beside the authored CSS; reset on each native button so
/// a parent's gap/direction/alignment never configures its semantic children.
pub(super) fn rows(
    style: &exact_style_api::css::StyleProps,
    out: &mut String,
    authored: &dyn Fn(&mut String, exact_style_api::StyleId) -> bool,
) {
    use exact_style_api::WhiteSpace;
    use exact_style_api::{FlexDirection, StyleId, TextAlign};
    for (id, value, gap, space) in [
        (
            StyleId::ColumnGap,
            style.column_gap,
            "--exact-button-column-gap",
            "--exact-button-column-space",
        ),
        (
            StyleId::RowGap,
            style.row_gap,
            "--exact-button-row-gap",
            "--exact-button-row-space",
        ),
    ] {
        if style.mask.has(id) {
            out.push_str(gap);
            out.push(':');
            if !authored(out, id) {
                out.push_str(&format!("{value}px"));
            }
            out.push(';');
            out.push_str(space);
            out.push_str(":\"\";");
        }
    }
    if style.mask.has(StyleId::FlexDirection) {
        let column = matches!(
            style.flex_direction,
            FlexDirection::Column | FlexDirection::ColumnReverse
        );
        out.push_str(if column {
            "--exact-button-leading-subtitle-areas:\"image\" \"space\" \"title\" \"subtitle\";--exact-button-trailing-subtitle-areas:\"title\" \"subtitle\" \"space\" \"image\";--exact-button-space-width:0px;--exact-button-space-height:var(--exact-button-row-gap,1em);--exact-button-columns:minmax(var(--exact-button-title-min,min-content),auto);--exact-button-space:var(--exact-button-row-space);--exact-button-stacked:1;"
        } else {
            "--exact-button-leading-subtitle-areas:\"image space title\" \"image space subtitle\";--exact-button-trailing-subtitle-areas:\"title space image\" \"subtitle space image\";--exact-button-space-width:var(--exact-button-column-gap,auto);--exact-button-space-height:0px;--exact-button-columns:auto auto minmax(var(--exact-button-title-min,min-content),auto);--exact-button-space:var(--exact-button-column-space);"
        });
    }
    // @ref LLP 1116 D1 — the title column keeps its min-content floor
    // (index.html), so a narrow row never cuts a word; a title the author
    // keeps to one line may still truncate.
    if style.mask.has(StyleId::WhiteSpace)
        && matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre)
    {
        out.push_str("--exact-button-title-min:0px;");
    }
    if style.mask.has(StyleId::FlexDirection) {
        out.push_str(if matches!(style.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse) {
            "--exact-button-leading-areas:\"image\" \"space\" \"title\";--exact-button-trailing-areas:\"title\" \"space\" \"image\";"
        } else {
            "--exact-button-leading-areas:\"image space title\";--exact-button-trailing-areas:\"title space image\";"
        });
    }
    if style.mask.has(StyleId::TextAlign) {
        let align = match style.text_align {
            TextAlign::Left | TextAlign::Start => "start",
            TextAlign::Right | TextAlign::End => "end",
            _ => "center",
        };
        out.push_str("--exact-button-align:");
        out.push_str(align);
        out.push(';');
    }
}

/// Project a native button and its semantic face rows before browser layout.
pub(super) fn face(node: &exact_style_api::css::NodeFacts<'_>, mut css: String) -> String {
    use exact_scene_schema::{NodeType, PropId};
    use exact_style_api::StyleId;
    if node.node_type == NodeType::Control && node.props.str(PropId::Type) == Some("button") {
        let authored_css = css.clone();
        rows(node.style, &mut css, &|out, id| {
            let property = match id {
                StyleId::RowGap => "row-gap:",
                StyleId::ColumnGap => "column-gap:",
                _ => return false,
            };
            if let Some(value) = authored_css
                .split(';')
                .find_map(|row| row.strip_prefix(property))
            {
                out.push_str(value);
                true
            } else {
                false
            }
        });
        // Children are semantic face fields, arranged by the browser before paint.
        if node.style.display != exact_style_api::Display::None {
            css.push_str("display:grid;");
        }
        if node.style.mask.has(StyleId::LineClamp) {
            css = css.replace("display:-webkit-box;", "");
            if node.style.line_clamp > 0 {
                css.push_str(&format!(
                    "--exact-button-clamp:{};--exact-button-title-display:-webkit-box;--exact-button-title-overflow:hidden;",
                    node.style.line_clamp
                ));
            }
        }
    }
    // A bare button's inline padding, which the neutral sheet adds a checked menu's mark column to
    // (neutral.css): the inline style outranks the sheet, which cannot read it.
    if node.node_type == NodeType::Pressable {
        let mut mirrors = String::new();
        for row in css.split(';') {
            for side in ["padding-left:", "padding-right:", "padding-inline-start:"] {
                if let Some(value) = row.strip_prefix(side) {
                    mirrors.push_str("--exact-");
                    mirrors.push_str(side);
                    mirrors.push_str(value);
                    mirrors.push(';');
                }
            }
        }
        css.push_str(&mirrors);
    }
    // A face text's own clamp overrides the button's inherited clamp.
    if node.node_type == NodeType::Text && node.style.mask.has(StyleId::LineClamp) {
        css.push_str(&format!(
            "--exact-button-clamp:{};--exact-button-title-display:{};--exact-button-title-overflow:{};",
            node.style.line_clamp,
            if node.style.line_clamp > 0 {
                "-webkit-box"
            } else {
                "block"
            },
            if node.style.line_clamp > 0 {
                "hidden"
            } else {
                "clip"
            }
        ));
    }
    if node.node_type == NodeType::Image {
        for (id, name) in [(StyleId::FontSize, "size"), (StyleId::FontWeight, "weight")] {
            if node.style.mask.has(id) {
                css.push_str(&format!("--exact-symbol-{name}-authored:1;"));
            }
        }
    }
    css
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_column_without_authored_gap_uses_a_font_line_box() {
        use exact_style_api::css::{StyleProps, StyleValue};
        use exact_style_api::StyleId;
        let mut style = StyleProps::default();
        style
            .set_dynamic(StyleId::FlexDirection, &StyleValue::Text("column".into()))
            .unwrap();
        let mut css = String::new();
        super::rows(&style, &mut css, &|_, _| false);
        assert!(
            css.contains("--exact-button-space-height:var(--exact-button-row-gap,1em);"),
            "{css}"
        );
        // A column says so, for its symbol's overhang (neutral.css).
        assert!(css.contains("--exact-button-stacked:1;"), "{css}");
        style
            .set_dynamic(StyleId::RowGap, &StyleValue::Number(0.0))
            .unwrap();
        css.clear();
        super::rows(&style, &mut css, &|_, _| false);
        assert!(css.contains("--exact-button-row-gap:0px;"), "{css}");
    }

    #[test]
    fn a_bare_button_copies_its_inline_padding_for_the_menu_mark() {
        use exact_scene_schema::dom::PropList;
        use exact_scene_schema::NodeType;
        use exact_style_api::css::{NodeFacts, StyleProps};
        let style = StyleProps::default();
        let props = PropList::new();
        let node = |node_type| NodeFacts {
            id: 1,
            node_type,
            style: &style,
            props: &props,
            is_root: false,
            inline_run: false,
            symbol_color: false,
            has_looks: false,
        };
        let written = "padding-top:4px;padding-right:calc(2px + 1em);padding-left:4px;";
        assert_eq!(
            super::face(&node(NodeType::Pressable), written.into()),
            format!("{written}--exact-padding-right:calc(2px + 1em);--exact-padding-left:4px;")
        );
        // The sheet's mirrored side, the end of an unsaid pair, is not the mark's.
        let unsaid = "padding-inline-start:8px;padding-inline-end:8px;";
        assert_eq!(
            super::face(&node(NodeType::Pressable), unsaid.into()),
            format!("{unsaid}--exact-padding-inline-start:8px;")
        );
        assert_eq!(super::face(&node(NodeType::View), written.into()), written);
    }
}
