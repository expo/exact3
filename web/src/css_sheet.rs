//! Build-time CSS normalization, shorthand collapsing, JS style literal folding,
//! and publication-wide static CSS class deduplication.
use crate::{plan::Plan, projection::styles, viewport_pointer};
use exact_kernel_style::StyleId;
use exact_plan::{BindingKind, NodesId};
use std::collections::{BTreeMap, BTreeSet};

/// Format a CSS numeric value without `f32 -> f64` widening noise or `-0`.
pub(crate) fn fmt_css_num(n: impl Into<f64>) -> String {
    let n = n.into();
    if n == 0.0 {
        return "0".into();
    }
    let f = n as f32;
    if f64::from(f) == n {
        format!("{f}")
    } else {
        format!("{n}")
    }
}

/// Fold consecutive JSON-quoted string literals in a JS style expression vector.
pub(crate) fn fold_js_style_parts(parts: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(parts.len());
    let mut pending = String::new();
    let mut has_pending = false;
    for part in parts {
        if let Ok(lit) = serde_json::from_str::<String>(&part) {
            pending.push_str(&lit);
            has_pending = true;
        } else {
            if has_pending {
                out.push(serde_json::to_string(&pending).unwrap());
                pending.clear();
                has_pending = false;
            }
            out.push(part);
        }
    }
    if has_pending {
        out.push(serde_json::to_string(&pending).unwrap());
    }
    out
}

/// Whether all style bindings on `site` are compile-time static literals (safe for
/// 1:1 SSR HTML and JS `row.attrs` class hoisting without dynamic style mismatch).
pub(crate) fn can_hoist_site(
    plan: &Plan,
    site: usize,
    tag: &str,
    pointer: &viewport_pointer::Sheet,
) -> bool {
    let node = plan.node(NodesId(site as u32));
    for id in node.bindings.iter() {
        let b = plan.binding(id);
        if b.kind != BindingKind::Style {
            continue;
        }
        if crate::mode::pin(&b) {
            continue;
        }
        if !crate::projection::nodes::keep_style(tag, b.id, b.written) {
            continue;
        }
        if pointer.binding(id.0) || crate::resource::link_color(plan, &b, tag) {
            return false;
        }
        if !exact_plan::bytecode::is_literal(plan, plan.code(b.expr)) {
            return false;
        }
    }
    true
}

/// Whether `site`'s static CSS prefix can be hoisted to a `.e<id>` class while keeping
/// its dynamic style declarations in inline `style="..."`.
pub(crate) fn can_hoist_prefix(
    plan: &Plan,
    site: usize,
    tag: &str,
    pointer: &viewport_pointer::Sheet,
) -> bool {
    if crate::mode::retained(plan) || exact_plan_kernel_helpers::bridge::tuples(plan) > 1 {
        return false;
    }
    let mut has_dynamic = false;
    let node = plan.node(NodesId(site as u32));
    for id in node.bindings.iter() {
        let b = plan.binding(id);
        if b.kind != BindingKind::Style || crate::mode::pin(&b) {
            continue;
        }
        if !crate::projection::nodes::keep_style(tag, b.id, b.written) {
            continue;
        }
        if pointer.binding(id.0) || crate::resource::link_color(plan, &b, tag) {
            return false;
        }
        if !exact_plan::bytecode::is_literal(plan, plan.code(b.expr)) {
            has_dynamic = true;
        }
    }
    has_dynamic
}

/// Return the set of `StyleId`s that are dynamic or pointer-owned on `site` and
/// must never be folded into a 4-edge shorthand.
pub(crate) fn dynamic_style_ids(
    plan: &Plan,
    site: usize,
    tag: &str,
    pointer: &viewport_pointer::Sheet,
) -> BTreeSet<StyleId> {
    let mut out = BTreeSet::new();
    let node = plan.node(NodesId(site as u32));
    for id in node.bindings.iter() {
        let b = plan.binding(id);
        if b.kind != BindingKind::Style || crate::mode::pin(&b) {
            continue;
        }
        let Some(sid) = StyleId::from_bit(b.id as u32) else {
            continue;
        };
        if pointer.binding(id.0)
            || crate::resource::link_color(plan, &b, tag)
            || !exact_plan::bytecode::is_literal(plan, plan.code(b.expr))
        {
            out.insert(sid);
        }
    }
    out
}

fn split_declarations(css: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let bytes = css.as_bytes();
    let mut start = 0;
    let mut depth = 0u32;
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b';' if depth == 0 => {
                    let decl = &css[start..i];
                    if let Some((k, v)) = decl.split_once(':') {
                        out.push((k.trim(), v.trim()));
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if start < css.len() {
        let decl = css[start..].trim();
        if let Some((k, v)) = decl.split_once(':') {
            out.push((k.trim(), v.trim()));
        }
    }
    out
}

fn four_edge_short(t: &str, r: &str, b: &str, l: &str) -> String {
    if t == r && r == b && b == l {
        t.into()
    } else if t == b && r == l {
        format!("{t} {r}")
    } else if r == l {
        format!("{t} {r} {b}")
    } else {
        format!("{t} {r} {b} {l}")
    }
}

fn prop_order(prop: &str) -> usize {
    let lookup = match prop {
        "padding" => "padding-top",
        "margin" => "margin-top",
        "border-radius" => "border-top-left-radius",
        "gap" => "row-gap",
        other => other,
    };
    styles::STYLES
        .iter()
        .position(|(_, css_name, _)| *css_name == lookup)
        .unwrap_or(usize::MAX)
}

/// Normalize static CSS declarations: keep `prefix` (RESET / default_css) verbatim
/// in front, collapse complete static 4-edge shorthands and equal `row-gap`+`column-gap`
/// in `body` (skipping any `excluded` dynamic/pointer-owned properties), and order
/// authored declarations canonically by `StyleId` bit order so SSR HTML and live JS
/// always emit byte-identical CSS strings.
pub(crate) fn normalize_css(prefix: &str, body: &str, excluded: &BTreeSet<StyleId>) -> String {
    if body.is_empty() {
        return prefix.into();
    }
    let decls = split_declarations(body);
    let mut map: BTreeMap<&str, &str> = BTreeMap::new();
    for &(k, v) in &decls {
        map.insert(k, v);
    }

    let mut collapsed: Vec<(usize, String, String)> = Vec::with_capacity(decls.len());
    let mut consumed: BTreeSet<&str> = BTreeSet::new();

    // 1. Padding 4-edge shorthand
    let pad_ok = ![
        StyleId::PaddingTop,
        StyleId::PaddingRight,
        StyleId::PaddingBottom,
        StyleId::PaddingLeft,
    ]
    .iter()
    .any(|s| excluded.contains(s));
    if pad_ok {
        if let (Some(&t), Some(&r), Some(&b), Some(&l)) = (
            map.get("padding-top"),
            map.get("padding-right"),
            map.get("padding-bottom"),
            map.get("padding-left"),
        ) {
            consumed.extend([
                "padding-top",
                "padding-right",
                "padding-bottom",
                "padding-left",
            ]);
            collapsed.push((
                prop_order("padding"),
                "padding".into(),
                four_edge_short(t, r, b, l),
            ));
        }
    }

    // 2. Margin 4-edge shorthand
    let mar_ok = ![
        StyleId::MarginTop,
        StyleId::MarginRight,
        StyleId::MarginBottom,
        StyleId::MarginLeft,
    ]
    .iter()
    .any(|s| excluded.contains(s));
    if mar_ok {
        if let (Some(&t), Some(&r), Some(&b), Some(&l)) = (
            map.get("margin-top"),
            map.get("margin-right"),
            map.get("margin-bottom"),
            map.get("margin-left"),
        ) {
            consumed.extend(["margin-top", "margin-right", "margin-bottom", "margin-left"]);
            collapsed.push((
                prop_order("margin"),
                "margin".into(),
                four_edge_short(t, r, b, l),
            ));
        }
    }

    // 3. Border-radius 4-corner shorthand (only simple non-slash radii)
    let rad_ok = ![
        StyleId::BorderRadiusTopLeft,
        StyleId::BorderRadiusTopRight,
        StyleId::BorderRadiusBottomRight,
        StyleId::BorderRadiusBottomLeft,
    ]
    .iter()
    .any(|s| excluded.contains(s));
    if rad_ok {
        if let (Some(&tl), Some(&tr), Some(&br), Some(&bl)) = (
            map.get("border-top-left-radius"),
            map.get("border-top-right-radius"),
            map.get("border-bottom-right-radius"),
            map.get("border-bottom-left-radius"),
        ) {
            if ![tl, tr, br, bl].iter().any(|v| v.contains('/')) {
                consumed.extend([
                    "border-top-left-radius",
                    "border-top-right-radius",
                    "border-bottom-right-radius",
                    "border-bottom-left-radius",
                ]);
                collapsed.push((
                    prop_order("border-radius"),
                    "border-radius".into(),
                    four_edge_short(tl, tr, br, bl),
                ));
            }
        }
    }

    // 4. Equal row-gap + column-gap -> gap
    let gap_ok = !excluded.contains(&StyleId::RowGap) && !excluded.contains(&StyleId::ColumnGap);
    if gap_ok {
        if let (Some(&rg), Some(&cg)) = (map.get("row-gap"), map.get("column-gap")) {
            if rg == cg {
                consumed.extend(["row-gap", "column-gap"]);
                collapsed.push((prop_order("gap"), "gap".into(), rg.into()));
            }
        }
    }

    for (k, v) in decls {
        if !consumed.contains(k) {
            collapsed.push((prop_order(k), k.into(), v.into()));
        }
    }
    collapsed.sort_by_key(|(ord, _, _)| *ord);

    let mut out = String::with_capacity(prefix.len() + body.len());
    out.push_str(prefix);
    for (_, k, v) in collapsed {
        out.push_str(&k);
        out.push(':');
        out.push_str(&v);
        out.push(';');
    }
    out
}

fn base36_class(mut n: usize) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut rev = Vec::new();
    loop {
        rev.push(DIGITS[n % 36] as char);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    let mut out = String::with_capacity(1 + rev.len());
    out.push('e');
    for ch in rev.into_iter().rev() {
        out.push(ch);
    }
    out
}

struct Entry {
    css: String,
    uses: usize,
    docs: BTreeSet<usize>,
    class_name: Option<String>,
}

/// Publication-wide static CSS class table.
#[derive(Default)]
pub(crate) struct Sheet {
    pub(crate) enabled: bool,
    finalized: bool,
    current_doc: usize,
    index: BTreeMap<String, usize>,
    entries: Vec<Entry>,
}

impl Sheet {
    pub(crate) const MARK: char = '\x1d';
    pub(crate) const SHEET_SLOT: &'static str = "\x1dS\x1d";

    pub(crate) fn init_for_build(
        &mut self,
        plan: &Plan,
        options: &crate::Build,
        embed: bool,
        edit_only: bool,
        has_paint: bool,
    ) {
        let eligible = !options.development
            && options.fragment.is_none()
            && !embed
            && !crate::grouped::selected(plan)
            && !crate::routes::split::selected(plan)
            && !edit_only
            && !has_paint;
        self.init(plan, eligible);
    }

    pub(crate) fn init(&mut self, plan: &Plan, eligible: bool) {
        self.enabled = eligible && !plan.strings.iter().any(|s| s.contains(Self::MARK));
        self.finalized = false;
        self.current_doc = 0;
        self.index.clear();
        self.entries.clear();
    }

    pub(crate) fn apply_doc(
        &mut self,
        layout_css: &mut String,
        covered: bool,
        has_drag_style: bool,
        has_sites: bool,
        has_paint: bool,
    ) {
        if covered || has_drag_style || has_sites || has_paint {
            self.enabled = false;
        }
        if self.enabled {
            layout_css.push_str(Self::SHEET_SLOT);
        }
    }

    pub(crate) fn next_doc(&mut self) {
        self.current_doc += 1;
    }

    fn intern(&mut self, css: &str) -> Option<usize> {
        if !self.enabled
            || css.is_empty()
            || css.contains("revert-layer")
            || css.contains(Self::MARK)
        {
            return None;
        }
        if let Some(&id) = self.index.get(css) {
            if !self.finalized {
                self.entries[id].uses += 1;
                self.entries[id].docs.insert(self.current_doc);
            }
            return Some(id);
        }
        if self.finalized {
            return None;
        }
        let id = self.entries.len();
        let mut docs = BTreeSet::new();
        docs.insert(self.current_doc);
        self.entries.push(Entry {
            css: css.to_owned(),
            uses: 1,
            docs,
            class_name: None,
        });
        self.index.insert(css.to_owned(), id);
        Some(id)
    }

    pub(crate) fn html_attr(&mut self, css: &str) -> String {
        if css.is_empty() {
            return String::new();
        }
        if self.finalized {
            if let Some(&id) = self.index.get(css) {
                if let Some(name) = &self.entries[id].class_name {
                    return format!(" class=\"{name}\"");
                }
            }
            let escaped = styles::html_css(css, styles::HtmlCss::Attribute);
            return format!(" style=\"{escaped}\"");
        }
        if let Some(id) = self.intern(css) {
            format!("{}H{}{}", Self::MARK, id, Self::MARK)
        } else {
            let escaped = styles::html_css(css, styles::HtmlCss::Attribute);
            format!(" style=\"{escaped}\"")
        }
    }

    pub(crate) fn js_attr(&mut self, css: &str, used: Option<&mut BTreeSet<usize>>) -> String {
        if self.finalized {
            if let Some(&id) = self.index.get(css) {
                if let Some(name) = &self.entries[id].class_name {
                    if let Some(used) = used {
                        used.insert(id);
                    }
                    return format!("class:'{name}'");
                }
            }
            return format!("style:{}", crate::resource::quote(css));
        }
        if let Some(id) = self.intern(css) {
            format!("{}J{}{}", Self::MARK, id, Self::MARK)
        } else {
            format!("style:{}", crate::resource::quote(css))
        }
    }

    pub(crate) fn html_prefix_attr(&mut self, static_css: &str) -> String {
        if static_css.is_empty() {
            return " style=\"".into();
        }
        if self.finalized {
            if let Some(&id) = self.index.get(static_css) {
                if let Some(name) = &self.entries[id].class_name {
                    return format!(" class=\"{name}\" style=\"");
                }
            }
            let escaped = styles::html_css(static_css, styles::HtmlCss::Attribute);
            return format!(" style=\"{escaped}");
        }
        if let Some(id) = self.intern(static_css) {
            format!("{}P{}{}", Self::MARK, id, Self::MARK)
        } else {
            let escaped = styles::html_css(static_css, styles::HtmlCss::Attribute);
            format!(" style=\"{escaped}")
        }
    }

    pub(crate) fn js_prefix_attr(
        &mut self,
        static_css: &str,
        used: Option<&mut BTreeSet<usize>>,
    ) -> String {
        if static_css.is_empty() {
            return "style:".into();
        }
        if self.finalized {
            if let Some(&id) = self.index.get(static_css) {
                if let Some(name) = &self.entries[id].class_name {
                    if let Some(used) = used {
                        used.insert(id);
                    }
                    return format!("class:'{name}',style:");
                }
            }
            return format!("style:{}+", crate::resource::quote(static_css));
        }
        if let Some(id) = self.intern(static_css) {
            format!("{}Q{}{}", Self::MARK, id, Self::MARK)
        } else {
            format!("style:{}+", crate::resource::quote(static_css))
        }
    }

    pub(crate) fn emit_js_style_attrs(
        plan: &Plan,
        id: usize,
        tag: &str,
        census: &mut crate::census::Census,
        mut styles: Vec<String>,
        style_prefix_len: usize,
        live_styles: Vec<String>,
        has_link_ink: bool,
        attrs: &mut Vec<String>,
    ) {
        let mut prefix_str = String::new();
        let mut prefix_all_lit = true;
        for part in styles.iter().take(style_prefix_len) {
            if let Ok(lit) = serde_json::from_str::<String>(part) {
                prefix_str.push_str(&lit);
            } else {
                prefix_all_lit = false;
            }
        }
        let body_parts = fold_js_style_parts(styles.split_off(style_prefix_len));
        if !census.development
            && prefix_all_lit
            && !has_link_ink
            && body_parts.len() <= 1
            && body_parts
                .first()
                .is_none_or(|p| serde_json::from_str::<String>(p).is_ok())
        {
            let body_str = body_parts
                .first()
                .and_then(|p| serde_json::from_str::<String>(p).ok())
                .unwrap_or_default();
            let excluded = dynamic_style_ids(plan, id, tag, &census.pointer);
            let normalized = normalize_css(&prefix_str, &body_str, &excluded);
            if live_styles.is_empty()
                && census.css_sheet.enabled
                && can_hoist_site(plan, id, tag, &census.pointer)
            {
                if !normalized.is_empty() {
                    attrs.push(
                        census
                            .css_sheet
                            .js_attr(&normalized, census.css_sheet_used.as_mut()),
                    );
                }
            } else if !live_styles.is_empty()
                && !normalized.is_empty()
                && census.css_sheet.enabled
                && can_hoist_prefix(plan, id, tag, &census.pointer)
            {
                let live = fold_js_style_parts(live_styles);
                let prefix_tok = census
                    .css_sheet
                    .js_prefix_attr(&normalized, census.css_sheet_used.as_mut());
                attrs.push(format!("{prefix_tok}{}", live.join("+")));
            } else {
                let mut combined = Vec::new();
                if !normalized.is_empty() {
                    combined.push(crate::resource::quote(&normalized));
                }
                combined.extend(live_styles);
                let combined = fold_js_style_parts(combined);
                if !combined.is_empty() {
                    attrs.push(format!("style:{}", combined.join("+")));
                }
            }
        } else {
            styles.extend(body_parts);
            styles.extend(live_styles);
            let styles = fold_js_style_parts(styles);
            if !styles.is_empty() {
                attrs.push(format!("style:{}", styles.join("+")));
            }
        }
    }

    pub(crate) fn finalize(&mut self) {
        self.finalized = true;
        if !self.enabled {
            return;
        }
        let mut candidates: Vec<(usize, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.uses > e.docs.len())
            .map(|(id, e)| (id, (e.uses - e.docs.len()) * e.css.len()))
            .collect();
        candidates.sort_by(|(a_id, a_save), (b_id, b_save)| {
            b_save
                .cmp(a_save)
                .then_with(|| self.entries[*a_id].css.cmp(&self.entries[*b_id].css))
        });
        let mut rank = 0usize;
        for (id, _) in candidates {
            let name = base36_class(rank);
            let e = &self.entries[id];
            let docs = e.docs.len().max(1);
            let inline_cost = e.uses * (e.css.len() + 9);
            let hoisted_cost = docs * (e.css.len() + 4 + name.len()) + e.uses * (9 + name.len());
            if hoisted_cost < inline_cost {
                self.entries[id].class_name = Some(name);
                rank += 1;
            }
        }
    }

    fn count_tokens(&self, text: &str, counts: &mut BTreeMap<usize, usize>) {
        let mut pos = 0usize;
        while let Some(rel) = text[pos..].find(Self::MARK) {
            let after_start = pos + rel + 1;
            let Some(end_rel) = text[after_start..].find(Self::MARK) else {
                break;
            };
            let token = &text[after_start..after_start + end_rel];
            if matches!(token.as_bytes().first(), Some(b'H' | b'J' | b'P' | b'Q')) {
                if let Some(id) = token.get(1..).and_then(|s| s.parse::<usize>().ok()) {
                    *counts.entry(id).or_default() += 1;
                }
            }
            pos = after_start + end_rel + 1;
        }
    }

    pub(crate) fn snapshot_uses(&self) -> Vec<usize> {
        if !self.enabled || self.finalized {
            return Vec::new();
        }
        self.entries.iter().map(|e| e.uses).collect()
    }

    pub(crate) fn diff_uses(&self, prev: &[usize]) -> Vec<(usize, usize)> {
        if !self.enabled || self.finalized {
            return Vec::new();
        }
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(id, e)| {
                let before = prev.get(id).copied().unwrap_or(0);
                (e.uses > before).then_some((id, e.uses - before))
            })
            .collect()
    }

    pub(crate) fn replay_uses(&mut self, deltas: &[(usize, usize)]) {
        if !self.enabled || self.finalized {
            return;
        }
        for &(id, count) in deltas {
            if let Some(entry) = self.entries.get_mut(id) {
                entry.uses += count;
                entry.docs.insert(self.current_doc);
            }
        }
    }

    fn doc_allowed(&self, html: &str) -> BTreeSet<usize> {
        let mut counts = BTreeMap::new();
        self.count_tokens(html, &mut counts);
        let mut allowed = BTreeSet::new();
        if !self.enabled {
            return allowed;
        }
        for (id, uses) in counts {
            if uses < 2 {
                continue;
            }
            let Some(entry) = self.entries.get(id) else {
                continue;
            };
            let Some(name) = &entry.class_name else {
                continue;
            };
            let inline_cost = uses * (entry.css.len() + 9);
            let hoisted_cost = (entry.css.len() + 4 + name.len()) + uses * (9 + name.len());
            if hoisted_cost + 32 < inline_cost {
                allowed.insert(id);
            }
        }
        allowed
    }

    /// Resolve all placeholder tokens in `text`, recording any hoisted class IDs used
    /// and returning exact `(old_end, new_end)` breakpoints for remapping byte offsets.
    fn resolve_mapped(
        &self,
        text: &str,
        allowed: &BTreeSet<usize>,
        used: &mut BTreeSet<usize>,
    ) -> (String, Vec<(usize, usize)>) {
        if !text.contains(Self::MARK) {
            return (text.to_owned(), Vec::new());
        }
        let mut out = String::with_capacity(text.len());
        let mut map = Vec::new();
        let mut pos = 0usize;
        while let Some(rel) = text[pos..].find(Self::MARK) {
            let start = pos + rel;
            out.push_str(&text[pos..start]);
            let after_start = start + 1;
            let Some(end_rel) = text[after_start..].find(Self::MARK) else {
                out.push(Self::MARK);
                pos = after_start;
                break;
            };
            let token = &text[after_start..after_start + end_rel];
            let next_pos = after_start + end_rel + 1;
            let kind = token.as_bytes().first().copied();
            let id = token.get(1..).and_then(|s| s.parse::<usize>().ok());
            match (kind, id.and_then(|i| self.entries.get(i).map(|e| (i, e)))) {
                (Some(b'H'), Some((id, entry))) => {
                    if self.enabled && allowed.contains(&id) {
                        if let Some(name) = &entry.class_name {
                            used.insert(id);
                            out.push_str(" class=\"");
                            out.push_str(name);
                            out.push('"');
                        } else {
                            let escaped = styles::html_css(&entry.css, styles::HtmlCss::Attribute);
                            out.push_str(" style=\"");
                            out.push_str(&escaped);
                            out.push('"');
                        }
                    } else {
                        let escaped = styles::html_css(&entry.css, styles::HtmlCss::Attribute);
                        out.push_str(" style=\"");
                        out.push_str(&escaped);
                        out.push('"');
                    }
                }
                (Some(b'J'), Some((id, entry))) => {
                    if self.enabled && allowed.contains(&id) {
                        if let Some(name) = &entry.class_name {
                            used.insert(id);
                            out.push_str("class:'");
                            out.push_str(name);
                            out.push('\'');
                        } else {
                            out.push_str("style:");
                            out.push_str(&crate::resource::quote(&entry.css));
                        }
                    } else {
                        out.push_str("style:");
                        out.push_str(&crate::resource::quote(&entry.css));
                    }
                }
                (Some(b'P'), Some((id, entry))) => {
                    if self.enabled && allowed.contains(&id) {
                        if let Some(name) = &entry.class_name {
                            used.insert(id);
                            out.push_str(" class=\"");
                            out.push_str(name);
                            out.push_str("\" style=\"");
                        } else {
                            let escaped = styles::html_css(&entry.css, styles::HtmlCss::Attribute);
                            out.push_str(" style=\"");
                            out.push_str(&escaped);
                        }
                    } else {
                        let escaped = styles::html_css(&entry.css, styles::HtmlCss::Attribute);
                        out.push_str(" style=\"");
                        out.push_str(&escaped);
                    }
                }
                (Some(b'Q'), Some((id, entry))) => {
                    if self.enabled && allowed.contains(&id) {
                        if let Some(name) = &entry.class_name {
                            used.insert(id);
                            out.push_str("class:'");
                            out.push_str(name);
                            out.push_str("',style:");
                        } else {
                            out.push_str("style:");
                            out.push_str(&crate::resource::quote(&entry.css));
                            out.push('+');
                        }
                    } else {
                        out.push_str("style:");
                        out.push_str(&crate::resource::quote(&entry.css));
                        out.push('+');
                    }
                }
                _ => {
                    out.push(Self::MARK);
                    out.push_str(token);
                    out.push(Self::MARK);
                }
            }
            map.push((next_pos, out.len()));
            pos = next_pos;
        }
        out.push_str(&text[pos..]);
        (out, map)
    }

    /// Resolve all placeholder tokens in `text`, recording any hoisted class IDs used.
    pub(crate) fn resolve(
        &self,
        text: &str,
        allowed: &BTreeSet<usize>,
        used: &mut BTreeSet<usize>,
    ) -> String {
        self.resolve_mapped(text, allowed, used).0
    }

    /// Emit `.e<id>{...}` CSS rules for the given hoisted IDs (sorted deterministically).
    pub(crate) fn rules_css(&self, used: &BTreeSet<usize>) -> String {
        if !self.enabled || used.is_empty() {
            return String::new();
        }
        let mut rows: Vec<(&str, &str)> = used
            .iter()
            .filter_map(|&id| {
                let e = self.entries.get(id)?;
                Some((e.class_name.as_deref()?, e.css.as_str()))
            })
            .collect();
        rows.sort_by_key(|(name, _)| (name.len(), *name));
        let mut css = String::new();
        for (name, body) in rows {
            css.push('.');
            css.push_str(name);
            css.push('{');
            css.push_str(styles::html_css(body, styles::HtmlCss::StyleElement).as_ref());
            css.push('}');
        }
        css
    }

    /// Return `(class_name, css_body)` pairs for lazy route template installation.
    pub(crate) fn rules_pairs(&self, used: &BTreeSet<usize>) -> Vec<(String, String)> {
        if !self.enabled || used.is_empty() {
            return Vec::new();
        }
        let mut rows: Vec<(String, String)> = used
            .iter()
            .filter_map(|&id| {
                let e = self.entries.get(id)?;
                Some((e.class_name.clone()?, e.css.clone()))
            })
            .collect();
        rows.sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
        rows
    }

    /// Finalize the publication CSS table and resolve every document's tokens and
    /// inline `<style>` sheet slot while keeping `region_scripts` byte ranges exact.
    pub(crate) fn finalize_files(
        &mut self,
        files: &mut BTreeMap<String, Vec<u8>>,
        region_scripts: &mut BTreeMap<String, crate::regions::Document>,
        data_activations: &mut BTreeMap<String, std::ops::Range<usize>>,
    ) {
        self.finalize();
        if self.entries.is_empty() && !files.values().any(|b| b.contains(&(Self::MARK as u8))) {
            return;
        }
        for (file, bytes) in files.iter_mut() {
            if !bytes.contains(&(Self::MARK as u8)) {
                continue;
            }
            let Ok(html) = std::str::from_utf8(bytes) else {
                continue;
            };
            let allowed = self.doc_allowed(html);
            let mut used = BTreeSet::new();
            let resolved = if let Some(doc) = region_scripts.get_mut(file) {
                let act_start = doc.activation.start.min(html.len());
                let act_end = doc.activation.end.min(html.len());
                let shape_start = act_start.saturating_sub(doc.shape_bytes);
                let head_and_markup = self.resolve(&html[..shape_start], &allowed, &mut used);
                let shape = self.resolve(&html[shape_start..act_start], &allowed, &mut used);
                let (act, act_map) =
                    self.resolve_mapped(&html[act_start..act_end], &allowed, &mut used);
                let tail = self.resolve(&html[act_end..], &allowed, &mut used);
                let rules = crate::sanitize::escape_inline_style(&self.rules_css(&used));
                let head_and_markup = head_and_markup.replacen(Self::SHEET_SLOT, &rules, 1);
                let new_act_start = head_and_markup.len() + shape.len();
                let new_act_end = new_act_start + act.len();
                doc.shape_bytes = shape.len();
                doc.activation = new_act_start..new_act_end;
                if !act_map.is_empty() {
                    let remap = |old: usize| -> usize {
                        let mut prev_old = 0usize;
                        let mut prev_new = 0usize;
                        for &(old_end, new_end) in &act_map {
                            if old < old_end {
                                return prev_new + (old - prev_old);
                            }
                            prev_old = old_end;
                            prev_new = new_end;
                        }
                        prev_new + (old - prev_old)
                    };
                    doc.remap_ranges(&remap);
                }
                format!("{head_and_markup}{shape}{act}{tail}")
            } else if let Some(range) = data_activations.get_mut(file) {
                let act_start = range.start.min(html.len());
                let act_end = range.end.min(html.len());
                let head_and_markup = self.resolve(&html[..act_start], &allowed, &mut used);
                let act = self.resolve(&html[act_start..act_end], &allowed, &mut used);
                let tail = self.resolve(&html[act_end..], &allowed, &mut used);
                let rules = crate::sanitize::escape_inline_style(&self.rules_css(&used));
                let head_and_markup = head_and_markup.replacen(Self::SHEET_SLOT, &rules, 1);
                let new_act_start = head_and_markup.len();
                *range = new_act_start..new_act_start + act.len();
                format!("{head_and_markup}{act}{tail}")
            } else {
                let resolved = self.resolve(html, &allowed, &mut used);
                let rules = crate::sanitize::escape_inline_style(&self.rules_css(&used));
                resolved.replacen(Self::SHEET_SLOT, &rules, 1)
            };
            *bytes = resolved.into_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_tx_css_dedup_shorthands_clean_floats_and_compact_rows() {
        // 1. Clean f32->f64 float formatting & -0 normalization.
        assert_eq!(fmt_css_num(-0.0_f64), "0");
        assert_eq!(fmt_css_num(f64::from(-0.3_f32)), "-0.3");
        assert_eq!(fmt_css_num(f64::from(0.1_f32)), "0.1");

        // 2. Dynamic longhand blocks 4-edge shorthand collapse.
        let mut excluded = BTreeSet::new();
        excluded.insert(StyleId::PaddingTop);
        let body = "padding-top:8px;padding-right:8px;padding-bottom:8px;padding-left:8px;";
        let kept = normalize_css("", body, &excluded);
        assert!(kept.contains("padding-top:8px;"), "{kept}");
        assert!(!kept.contains("padding:8px;"), "{kept}");

        let collapsed = normalize_css("", body, &BTreeSet::new());
        assert_eq!(collapsed, "padding:8px;");

        // 3. Repeated 20-card list hoists `.e0{...}` and shrinks raw HTML by >= 40%,
        // while fragment builds keep static styles inline (0 `.e` classes).
        let mut cards = String::from(
            "component App\n  view\n    column padding=24 gap=16\n      text \"Catalog\" letter-spacing=-0.3\n",
        );
        for i in 0..20 {
            cards.push_str(&format!(
                "      column padding=20 gap=8 background-color=\"#ffffff\" border-radius=12 border-width=1 border-color=\"#e7e5e4\"\n        text \"Card {i}\" font-size=16 font-weight=700 color=\"#1c1917\"\n"
            ));
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"name":"Catalog","app":{"id":"test.catalog","name":"Catalog"}}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("app.contract"), &cards).unwrap();

        let standalone_out = dir.path().join("standalone");
        let res = crate::build(&crate::Build {
            app: dir.path().into(),
            out: standalone_out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(res.exit_code, 0, "{:?}", res.findings);
        let html = std::fs::read_to_string(standalone_out.join("index.html")).unwrap();
        assert!(html.contains(".e0{"), "hoisted class emitted: {html}");
        assert!(
            html.contains("letter-spacing:-0.3px;"),
            "clean f32 float emitted: {html}"
        );
        assert!(!html.contains("-0.300000"), "no f32 widening noise: {html}");
        assert!(
            html.contains("padding:20px;") && html.contains("border-radius:12px;"),
            "4-edge shorthands collapsed: {html}"
        );

        let frag_out = dir.path().join("frag");
        let res_frag = crate::build(&crate::Build {
            app: dir.path().into(),
            out: frag_out.clone(),
            development: false,
            fragment: Some("mount".into()),
        });
        assert_eq!(res_frag.exit_code, 0, "{:?}", res_frag.findings);
        let frag = std::fs::read_to_string(frag_out.join("index.html")).unwrap();
        assert!(
            !frag.contains(".e0{"),
            "fragment builds must not hoist .e<id> classes: {frag}"
        );
        assert!(
            html.len() * 100 <= frag.len() * 65,
            "hoisted HTML ({}) must shrink significantly vs inline ({})",
            html.len(),
            frag.len()
        );

        // 4. Live transactional page folds adjacent static JS CSS literals and omits ,press:null.
        let live_src = "routes nav\n  home \"/\" render=build\n  notfound render=build\ncomponent App\n  state items = [\"A\", \"B\"]\n  action follow(url: string)\n    nav = go(nav, url)\n  action add\n    items = items.concat([\"C\"])\n  view\n    column navigationKey=`${top(nav).id}` navigate=follow padding=16 gap=8\n      for it in items key=it\n        column padding=12 background-color=\"#fafaf9\" border-radius=8\n          text it color=\"#1c1917\" font-size=15\n      button press=add\n        text \"Add\"\n";
        let dir2 = tempfile::tempdir().unwrap();
        std::fs::write(
            dir2.path().join("app.json"),
            r#"{"name":"Live","app":{"id":"test.live","name":"Live"}}"#,
        )
        .unwrap();
        std::fs::write(dir2.path().join("app.contract"), live_src).unwrap();
        let out2 = dir2.path().join("out");
        let res2 = crate::build(&crate::Build {
            app: dir2.path().into(),
            out: out2.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(res2.exit_code, 0, "{:?}", res2.findings);
        let live_html = std::fs::read_to_string(out2.join("index.html")).unwrap();
        assert!(
            !live_html.contains(",press:null"),
            "non-interactive rows must omit ,press:null"
        );
        assert!(
            !live_html.contains(";\"+\""),
            "adjacent static JS style literals must be folded"
        );
    }
}
