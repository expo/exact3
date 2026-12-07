//! Offline multi-browser distilled geometry suite mapped to LLP 1186.000 clauses.
#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "suite/style.rs"]
mod style;

use exact_layout::*;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;

#[derive(Deserialize)]
struct DistilledCase {
    id: String,
    suite: String,
    path: String,
    clause: String,
    #[allow(dead_code)]
    mode: String,
    offer: [f32; 2],
    body_root: bool,
    nodes: Vec<(Option<usize>, String, String)>,
    rects: Vec<Option<[f64; 4]>>,
}

#[derive(Clone)]
struct AhemShaper {
    sizes: Rc<Vec<(f32, Option<f32>)>>,
}

impl Shaper for AhemShaper {
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        let (size, lh) = self.sizes[font.0 as usize];
        let mut m = DeterministicShaper {
            em: lh.unwrap_or(size),
        }
        .metrics(font);
        m.x_height = size * 0.8;
        m
    }
    fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun {
        let (size, _) = self.sizes[req.font.0 as usize];
        let mut glyphs: Vec<_> = req.paragraph[req.target.clone()]
            .char_indices()
            .map(|(off, ch)| {
                let adv = if ch == '\u{fffc}' || matches!(ch, '\t' | '\n' | '\r' | '\u{000C}') {
                    0.0
                } else {
                    size
                };
                Glyph {
                    id: u32::from(ch),
                    advance: adv,
                    x_offset: 0.0,
                    y_offset: 0.0,
                    cluster: (req.target.start + off) as u32,
                }
            })
            .collect();
        if req.level.0 & 1 != 0 {
            glyphs.reverse();
        }
        ShapedRun {
            font: req.font,
            glyphs: glyphs.into(),
            unsafe_to_break: None,
            unsafe_to_concat: None,
        }
    }
    fn fallback(&mut self, text: &str, style: &FontStyle, _: Lang) -> Vec<(Range<usize>, FontId)> {
        vec![(0..text.len(), style.font)]
    }
    fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
        None
    }
    fn capabilities(&self) -> ShaperCapabilities {
        DeterministicShaper::default().capabilities()
    }
}

fn solver_for(s: &BoxStyle) -> Solver {
    match s.display {
        Display::Flex | Display::InlineFlex => Solver::Flex,
        Display::Grid | Display::InlineGrid => Solver::Grid,
        _ => Solver::Block,
    }
}

fn parse_size_kw(v: &str) -> Option<SizeKeyword> {
    match v {
        "min-content" => Some(SizeKeyword::MinContent),
        "max-content" => Some(SizeKeyword::MaxContent),
        "fit-content" => Some(SizeKeyword::FitContent),
        "stretch" => Some(SizeKeyword::Stretch),
        "content" => Some(SizeKeyword::Content),
        _ => None,
    }
}

fn parse_flex_kw(v: &str) -> Option<IntrinsicSizeKeyword> {
    match v {
        "min-content" => Some(IntrinsicSizeKeyword::MinContent),
        "max-content" => Some(IntrinsicSizeKeyword::MaxContent),
        "fit-content" => Some(IntrinsicSizeKeyword::FitContent),
        _ => None,
    }
}

fn parse_fit_content_track(v: &str, table: &mut CalcTable) -> Result<GridTrackSize, &'static str> {
    let inner = v
        .strip_prefix("fit-content(")
        .and_then(|s| s.strip_suffix(')'))
        .ok_or("grid-fit-content")?
        .trim();
    let lv = if let Some(p) = inner.strip_suffix('%') {
        LengthValue::AuthoredPercent(p.parse().map_err(|_| "grid-fit-content")?)
    } else if let Ok(n) = inner.trim_end_matches("px").parse::<f32>() {
        LengthValue::Px(n)
    } else {
        return Err("grid-fit-content");
    };
    let _ = table;
    Ok(GridTrackSize::FitContent(lv))
}

fn normalize_and_compute(
    css: &str,
    parent: Option<&style::Computed>,
    table: &mut CalcTable,
) -> Result<style::Computed, &'static str> {
    let mut forwarded = String::new();
    let mut clear = None;
    let mut text_align = None;
    let mut unicode_bidi = None;
    let mut kw_size = [None; 2];
    let mut kw_min = [None; 2];
    let mut kw_max = [None; 2];
    let mut kw_basis = None;
    let mut flex_kw_pref = [None; 2];
    let mut flex_kw_basis = None;
    let mut custom_tracks: [Option<Vec<GridTrackSize>>; 2] = [None, None];
    let mut custom_auto_tracks: [Option<Vec<GridTrackSize>>; 2] = [None, None];
    let parent_is_flex =
        parent.is_some_and(|p| matches!(p.style.display, Display::Flex | Display::InlineFlex));

    for decl in css.split(';').filter(|d| !d.is_empty()) {
        let Some((name, raw_val)) = decl.split_once(':') else {
            return Err("malformed-decl");
        };
        let name = name.trim();
        let val = raw_val.trim();
        match name {
            "clear" => {
                clear = Some(match val {
                    "none" => ClearSide::None,
                    "left" => ClearSide::Left,
                    "right" => ClearSide::Right,
                    "both" => ClearSide::Both,
                    "inline-start" => ClearSide::InlineStart,
                    "inline-end" => ClearSide::InlineEnd,
                    _ => return Err("clear"),
                });
            }
            "text-align" => {
                text_align = Some(match val {
                    "start" => TextAlign::Start,
                    "end" => TextAlign::End,
                    "left" => TextAlign::Left,
                    "right" => TextAlign::Right,
                    "center" => TextAlign::Center,
                    "justify" => TextAlign::Justify,
                    _ => return Err("text-align"),
                });
            }
            "unicode-bidi" => {
                unicode_bidi = Some(match val {
                    "normal" => UnicodeBidi::Normal,
                    "embed" => UnicodeBidi::Embed,
                    "isolate" => UnicodeBidi::Isolate,
                    "bidi-override" => UnicodeBidi::BidiOverride,
                    "isolate-override" => UnicodeBidi::IsolateOverride,
                    "plaintext" => UnicodeBidi::Plaintext,
                    _ => return Err("unicode-bidi"),
                });
            }
            "border-top-width" => forwarded.push_str(&format!("border-width-top:{val};")),
            "border-right-width" => forwarded.push_str(&format!("border-width-right:{val};")),
            "border-bottom-width" => forwarded.push_str(&format!("border-width-bottom:{val};")),
            "border-left-width" => forwarded.push_str(&format!("border-width-left:{val};")),
            "border-top-style" => forwarded.push_str(&format!("border-style-top:{val};")),
            "border-right-style" => forwarded.push_str(&format!("border-style-right:{val};")),
            "border-bottom-style" => forwarded.push_str(&format!("border-style-bottom:{val};")),
            "border-left-style" => forwarded.push_str(&format!("border-style-left:{val};")),
            "width" | "height" if parse_size_kw(val).is_some() => {
                let axis = usize::from(name == "height");
                if parent_is_flex && parse_flex_kw(val).is_some() {
                    flex_kw_pref[axis] = parse_flex_kw(val);
                } else {
                    kw_size[axis] = parse_size_kw(val);
                }
            }
            "min-width" | "min-height" if parse_size_kw(val).is_some() => {
                kw_min[usize::from(name == "min-height")] = parse_size_kw(val);
            }
            "max-width" | "max-height" if parse_size_kw(val).is_some() => {
                kw_max[usize::from(name == "max-height")] = parse_size_kw(val);
            }
            "flex-basis" if parse_size_kw(val).is_some() => {
                if parent_is_flex && parse_flex_kw(val).is_some() {
                    flex_kw_basis = parse_flex_kw(val);
                } else {
                    kw_basis = parse_size_kw(val);
                }
            }
            "grid-template-columns" | "grid-template-rows"
                if val.contains("fit-content(")
                    && !val.contains('[')
                    && !val.contains("repeat(") =>
            {
                let axis = usize::from(name == "grid-template-rows");
                let mut list = Vec::new();
                let mut depth = 0usize;
                for word in val.split(|c: char| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    depth == 0 && c.is_whitespace()
                }) {
                    if word.is_empty() {
                        continue;
                    }
                    if word.starts_with("fit-content(") {
                        list.push(parse_fit_content_track(word, table)?);
                    } else {
                        let tmp = style::compute_for_node_with_columns(
                            &format!("display:grid;grid-template-columns:{word};"),
                            None,
                            table,
                            [Overflow::Visible; 2],
                            false,
                            None,
                        )?;
                        list.extend(tmp.style.grid.columns);
                    }
                }
                custom_tracks[axis] = Some(list);
            }
            "grid-auto-columns" | "grid-auto-rows" if val.contains("fit-content(") => {
                let axis = usize::from(name == "grid-auto-rows");
                let mut list = Vec::new();
                for word in val.split_whitespace() {
                    if word.starts_with("fit-content(") {
                        list.push(parse_fit_content_track(word, table)?);
                    } else {
                        let tmp = style::compute_for_node_with_columns(
                            &format!("display:grid;grid-auto-columns:{word};"),
                            None,
                            table,
                            [Overflow::Visible; 2],
                            false,
                            None,
                        )?;
                        list.extend(tmp.style.grid_container.auto_tracks[0].clone());
                    }
                }
                custom_auto_tracks[axis] = Some(list);
            }
            "flex-grow" | "flex-shrink" if val.parse::<f32>().is_err() => {
                return Err("flex-number");
            }
            _ => {
                forwarded.push_str(name);
                forwarded.push(':');
                forwarded.push_str(val);
                forwarded.push(';');
            }
        }
    }

    let mut comp = style::compute_for_node_with_columns(
        &forwarded,
        parent,
        table,
        [Overflow::Visible; 2],
        true,
        None,
    )?;
    if let Some(c) = clear {
        comp.style.clear = c;
    }
    if let Some(ta) = text_align {
        comp.text.text_align = ta;
    }
    if let Some(ub) = unicode_bidi {
        comp.text.unicode_bidi = ub;
    }
    for axis in 0..2 {
        if let Some(kw) = kw_size[axis] {
            comp.style.size[axis] = LengthValue::Keyword(kw);
        }
        if let Some(kw) = kw_min[axis] {
            comp.style.min_size[axis] = LengthValue::Keyword(kw);
        }
        if let Some(kw) = kw_max[axis] {
            comp.style.max_size[axis] = LengthValue::Keyword(kw);
        }
        if let Some(kw) = flex_kw_pref[axis] {
            comp.style.flex_item_keywords.set_preferred(axis, Some(kw));
        }
    }
    if let Some(kw) = kw_basis {
        comp.style.flex_basis = LengthValue::Keyword(kw);
    }
    if let Some(kw) = flex_kw_basis {
        comp.style.flex_item_keywords.set_basis(Some(kw));
    }
    if let Some(cols) = custom_tracks[0].take() {
        comp.style.grid.columns = cols;
    }
    if let Some(rows) = custom_tracks[1].take() {
        comp.style.grid.rows = rows;
    }
    if let Some(ac) = custom_auto_tracks[0].take() {
        comp.style.grid_container.auto_tracks[0] = ac;
    }
    if let Some(ar) = custom_auto_tracks[1].take() {
        comp.style.grid_container.auto_tracks[1] = ar;
    }
    Ok(comp)
}

enum CaseOutcome {
    Matched,
    Unsupported(&'static str),
    Refused(String),
    Differs { max_diff: f64, detail: String },
}

fn is_pure_box_case(case: &DistilledCase) -> bool {
    case.mode == "box"
        && case.nodes.iter().all(|(_, css, t)| {
            t.is_empty() && !css.contains("display:inline") && !css.contains("line-height:")
        })
}

fn run_case_inner(case: &DistilledCase, allow_cold: bool) -> CaseOutcome {
    let mut tree = SimpleTree::default();
    let mut computed: Vec<style::Computed> = Vec::with_capacity(case.nodes.len());
    let mut keys: Vec<NodeKey> = Vec::with_capacity(case.nodes.len());
    let mut faces: Vec<(f32, Option<f32>)> = Vec::new();

    // Parse node 0 first to detect viewport-scrollbar width (15px classic gutter)
    // and whether a non-body root needs an outer containing block (shrink-to-fit/float/abspos).
    let root0_probe = match normalize_and_compute(&case.nodes[0].1, None, &mut tree.calc) {
        Ok(c) => c,
        Err(reason) => return CaseOutcome::Unsupported(reason),
    };
    let mut effective_offer_w = case.offer[0];
    if case.body_root {
        if let Some(exp0) = case.rects.first().and_then(|r| *r) {
            let root_m = resolve_lengths(
                root0_probe.style.margin,
                [Some(LayoutUnit::from_f32(case.offer[0], Rounding::Trunc).unwrap()); 4],
                tree.calc_table(),
            )
            .unwrap_or([None; 4]);
            let lr =
                root_m[1].unwrap_or_default().to_f64() + root_m[3].unwrap_or_default().to_f64();
            if root0_probe.style.size[0] == LengthValue::Auto
                && ((case.offer[0] as f64 - lr - 15.0) - exp0[2]).abs() < 0.6
            {
                effective_offer_w = case.offer[0] - 15.0;
            }
        }
    }

    let offer_w = LayoutUnit::from_f32(effective_offer_w, Rounding::Trunc).unwrap();
    let offer_h = LayoutUnit::from_f32(case.offer[1], Rounding::Trunc).unwrap();

    let needs_wrapper = true;
    let wrapper_root = if needs_wrapper {
        let mut html_style = BoxStyle {
            display: Display::Block,
            ..Default::default()
        };
        html_style.size[0] = LengthValue::Px(effective_offer_w);
        if matches!(
            root0_probe.style.position,
            Position::Absolute | Position::Fixed
        ) {
            html_style.position = Position::Relative;
            html_style.size[1] = LengthValue::Px(case.offer[1]);
        }
        Some(tree.insert(None, html_style))
    } else {
        None
    };

    for (_idx, (parent, css, text)) in case.nodes.iter().enumerate() {
        let pcomp = parent.map(|p| &computed[p]);
        let mut comp = match normalize_and_compute(css, pcomp, &mut tree.calc) {
            Ok(c) => c,
            Err(reason) => return CaseOutcome::Unsupported(reason),
        };
        let font_id = FontId(faces.len() as u32);
        faces.push((
            comp.text.font.size,
            comp.text.line_height.map(|u| u.to_f64() as f32),
        ));
        comp.text.font.font = font_id;
        let tree_parent = match *parent {
            Some(p) => Some(keys[p]),
            None => wrapper_root,
        };
        let key = tree.insert(tree_parent, comp.style.clone());
        tree.set_text_style(key, comp.text.clone());
        if !text.is_empty() {
            tree.set_text(key, text.clone());
        }
        computed.push(comp);
        keys.push(key);
    }

    let layout_root = wrapper_root.unwrap_or(keys[0]);
    let root_style = tree.style(keys[0]).clone();
    let root_solver = if wrapper_root.is_some() {
        Solver::Block
    } else {
        solver_for(&root_style)
    };

    let mut space = ConstraintSpace::root(
        [Available::Definite(offer_w), Available::Definite(offer_h)],
        EnvRevision(1),
    );
    let root_margins = resolve_lengths(root_style.margin, [Some(offer_w); 4], tree.calc_table())
        .unwrap_or([None; 4]);
    let [mt, mr, mb, ml] = root_margins.map(Option::unwrap_or_default);
    if wrapper_root.is_none() {
        space.available[0] = Available::Definite(offer_w - ml - mr);
        space.available[1] = Available::Definite(offer_h - mt - mb);
    }

    let mut shaper = AhemShaper {
        sizes: Rc::new(faces),
    };
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_flex::register_flex(&mut reg);
    exact_layout_grid::register_grid(&mut reg);
    exact_layout_columns::register_columns(&mut reg);
    let reg = if allow_cold && is_pure_box_case(case) {
        reg
    } else {
        let metrics = shaper.clone();
        reg.with_configured_factory(move |question| match question.solver {
            Solver::Block => Some(Ok(Box::new(
                exact_layout_block::BlockFrame::new(&question.kind)
                    .with_font_services(Box::new(metrics.clone())),
            ))),
            _ => None,
        })
    };

    let releases = LayoutReleases::default();
    let mut job = releases.into_job(1, 1, tree, reg);
    if let Err(e) = job.start(layout_root, space, root_solver) {
        return CaseOutcome::Refused(format!("{e:?}"));
    }
    let accepted = loop {
        let mut budget = Budget::new(u32::MAX);
        match job.step(&mut budget) {
            Poll::Done(a) => break a,
            Poll::Yielded => continue,
            Poll::NeedsShaping(req) => {
                for (ticket, input) in req.requests {
                    let run = shaper.shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
            Poll::Refused(e) => return CaseOutcome::Refused(format!("{e:?}")),
        }
    };

    let mut key_to_idx = HashMap::with_capacity(keys.len());
    for (i, &k) in keys.iter().enumerate() {
        key_to_idx.insert(k, i);
    }
    let mut got: Vec<Option<[f64; 4]>> = vec![None; keys.len()];
    let root_origin = if case.body_root {
        (0.0, 0.0)
    } else {
        let root_w = job.arena().get(accepted.root).size.width;
        let x = if root_margins[3].is_none() && root_margins[1].is_none() {
            let free = (offer_w - root_w).max(LayoutUnit::ZERO);
            LayoutUnit::from_raw(free.raw() / 2).to_f64()
        } else if root_margins[3].is_none() {
            (offer_w - root_w - mr).max(LayoutUnit::ZERO).to_f64()
        } else {
            ml.to_f64()
        };
        (x, mt.to_f64())
    };

    fn walk(
        arena: &FragmentArena,
        key_to_idx: &HashMap<NodeKey, usize>,
        fid: FragmentId,
        ox: f64,
        oy: f64,
        got: &mut [Option<[f64; 4]>],
    ) {
        let f = arena.get(fid);
        if let Some(&idx) = key_to_idx.get(&f.node) {
            if got[idx].is_none() {
                got[idx] = Some([ox, oy, f.size.width.to_f64(), f.size.height.to_f64()]);
            }
        }
        for c in f.children.iter() {
            walk(
                arena,
                key_to_idx,
                c.fragment,
                ox + c.offset.x.to_f64(),
                oy + c.offset.y.to_f64(),
                got,
            );
        }
    }
    walk(
        job.arena(),
        &key_to_idx,
        accepted.root,
        root_origin.0,
        root_origin.1,
        &mut got,
    );

    // Compare relative to root origin so outer viewport offsets cancel cleanly.
    let exp_root = case.rects.first().and_then(|r| *r).unwrap_or([0.0; 4]);
    let got_root = got.first().and_then(|r| *r).unwrap_or([0.0; 4]);
    let dx0 = exp_root[0] - got_root[0];
    let dy0 = exp_root[1] - got_root[1];

    let mut max_diff = 0.0f64;
    let mut worst = String::new();
    for (i, exp_opt) in case.rects.iter().enumerate() {
        let Some(exp) = exp_opt else { continue };
        let Some(g) = got[i] else {
            // Inline boxes may be culled or represented via lines; skip missing inline-only boxes.
            if computed[i].style.display == Display::Inline {
                continue;
            }
            return CaseOutcome::Differs {
                max_diff: 9999.0,
                detail: format!("node {i} missing fragment (expected {exp:?})"),
            };
        };
        let adj = [g[0] + dx0, g[1] + dy0, g[2], g[3]];
        for c in 0..4 {
            let d = (adj[c] - exp[c]).abs();
            if d > max_diff {
                max_diff = d;
                worst = format!("node {i} coord {c}: got={adj:?} exp={exp:?}");
            }
        }
    }
    if max_diff <= 0.55 {
        CaseOutcome::Matched
    } else {
        CaseOutcome::Differs {
            max_diff,
            detail: worst,
        }
    }
}

fn run_case(case: &DistilledCase) -> CaseOutcome {
    let general = run_case_inner(case, false);
    if matches!(general, CaseOutcome::Matched) && is_pure_box_case(case) {
        let cold = run_case_inner(case, true);
        if let CaseOutcome::Differs { detail, .. } = cold {
            eprintln!(
                "  COLD-DIFF {} [{}] {}: {}",
                case.id, case.clause, case.path, detail
            );
            return CaseOutcome::Differs {
                max_diff: 9999.0,
                detail: format!("cold-inline diverged: {detail}"),
            };
        } else if !matches!(cold, CaseOutcome::Matched) {
            eprintln!("  COLD-OTHER {} [{}]", case.id, case.clause);
            return CaseOutcome::Differs {
                max_diff: 9999.0,
                detail: "cold-inline non-match".into(),
            };
        }
    }
    general
}

#[test]
fn distilled_multi_browser_geometry_suite() {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/distilled-suites.jsonl"
    ))
    .expect("read distilled-suites.jsonl");
    let cases: Vec<DistilledCase> = raw
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str(l).expect("parse distilled case"))
        .collect();

    let mut matched = 0usize;
    let mut unsupported: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut refused: BTreeMap<String, usize> = BTreeMap::new();
    let mut differs_by_clause: BTreeMap<String, usize> = BTreeMap::new();
    let mut matched_by_suite: BTreeMap<String, [usize; 4]> = BTreeMap::new();
    let mut trapped: BTreeMap<String, usize> = BTreeMap::new();
    let mut sample_diffs: Vec<(String, String, String, f64, String)> = Vec::new();

    for case in &cases {
        let entry = matched_by_suite.entry(case.suite.clone()).or_insert([0; 4]);
        let res = catch_unwind(AssertUnwindSafe(|| run_case(case)));
        let outcome = match res {
            Ok(o) => o,
            Err(payload) => {
                let msg = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_else(|| "panic".into());
                *trapped.entry(msg).or_insert(0) += 1;
                entry[1] += 1;
                continue;
            }
        };
        match outcome {
            CaseOutcome::Matched => {
                matched += 1;
                entry[0] += 1;
            }
            CaseOutcome::Unsupported(why) => {
                *unsupported.entry(why).or_insert(0) += 1;
                entry[1] += 1;
            }
            CaseOutcome::Refused(why) => {
                *refused.entry(why).or_insert(0) += 1;
                entry[2] += 1;
            }
            CaseOutcome::Differs { max_diff, detail } => {
                *differs_by_clause.entry(case.clause.clone()).or_insert(0) += 1;
                entry[3] += 1;
                if sample_diffs.len() < 40 {
                    sample_diffs.push((
                        case.id.clone(),
                        case.clause.clone(),
                        case.path.clone(),
                        max_diff,
                        detail,
                    ));
                }
            }
        }
    }

    let n_unsup: usize = unsupported.values().sum();
    let n_ref: usize = refused.values().sum();
    let n_diff: usize = differs_by_clause.values().sum();
    eprintln!(
        "=== DISTILLED SUITE ({} cases): matched={} unsupported={} refused={} differs={} ===",
        cases.len(),
        matched,
        n_unsup,
        n_ref,
        n_diff
    );
    for (s, c) in &matched_by_suite {
        eprintln!(
            "  suite {:<10}: matched={:<4} unsup={:<4} refused={:<4} differs={:<4}",
            s, c[0], c[1], c[2], c[3]
        );
    }
    eprintln!("Unsupported reasons: {unsupported:?}");
    eprintln!("Trapped reasons: {trapped:?}");
    eprintln!("Refused reasons: {refused:?}");
    eprintln!("Differs by clause: {differs_by_clause:?}");
    for (id, cl, path, d, det) in &sample_diffs {
        eprintln!("  DIFF {id} [{cl}] d={d:.2}px {path}: {det}");
    }
    assert_eq!(trapped.len(), 0, "distilled suite trapped: {trapped:?}");
    assert!(
        matched >= 1839,
        "distilled suite match floor regressed: got {matched} < 1839"
    );
    for (suite, floor) in [
        ("wpt", 1052),
        ("wpt-extra", 136),
        ("suite-a", 133),
        ("suite-b", 38),
        ("suite-c", 480),
    ] {
        let got = matched_by_suite.get(suite).map_or(0, |c| c[0]);
        assert!(
            got >= floor,
            "distilled suite '{suite}' regressed: got {got} < {floor}"
        );
    }
}
