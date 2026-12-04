//! Native field chrome is engine geometry, never authored rows. LLP 1104 D5.
use super::*;
use crate::{ControlFont, FieldChrome, FieldChromeRequest, FieldKind};

impl LayoutTree {
    pub(super) fn index_field(&mut self, arena: &NodeArena, slot: u32, node: NodeId) {
        if !arena.node_type(slot).is_measured_leaf() {
            return;
        }
        let native = arena.is_native_text_control(slot);
        use std::collections::hash_map::Entry;
        match self.field_chrome.entry(node) {
            Entry::Vacant(entry) if native => {
                entry.insert(None);
            }
            Entry::Occupied(entry) if !native && entry.get().is_none() => {
                entry.remove();
            }
            _ => {}
        }
    }

    /// Local editor geometry from the engine that measured the field's chrome.
    /// Shared by ordinary, shell and retained-region publication (LLP 1104 D5).
    pub(crate) fn field_content_rect(
        &self,
        arena: &NodeArena,
        slot: u32,
        node: NodeId,
    ) -> Option<Frame> {
        if !arena.is_native_text_control(slot) {
            return None;
        }
        let l = self.layout(node);
        let inset = l.border + l.padding;
        Some(Frame {
            x: inset.left,
            y: inset.top,
            width: (l.size.width - inset.left - inset.right).max(0.0),
            height: (l.size.height - inset.top - inset.bottom).max(0.0),
        })
    }

    pub(super) fn prepare_fields(
        &mut self,
        root: NodeId,
        arena: &NodeArena,
        measurer: &mut dyn TextMeasurer,
    ) -> Result<(), LayoutError> {
        let answers =
            self.field_answers(root, arena, measurer, self.field_chrome.keys().copied())?;

        // Validate all answers before changing any derived engine style.
        self.provisional_chrome = answers
            .iter()
            .any(|(_, _, c)| c.is_some_and(|c| c.provisional));
        for (node, slot, chrome) in answers {
            if chrome.is_none() && self.field_chrome.get(&node).is_some_and(Option::is_none) {
                self.field_chrome.remove(&node);
                continue;
            }
            // Keep engine-only overrides, such as an auto-height measurement.
            // Only border insets and the field floor belong to this derivation.
            let authored = crate::style::taffy_style(arena, slot);
            let mut style = self.taffy.style(node).expect("field node").clone();
            style.border = authored.border;
            style.min_size.height = authored.min_size.height;
            if let Some(chrome) = chrome {
                let previous = self
                    .field_chrome
                    .get_mut(&node)
                    .expect("indexed field")
                    .replace(chrome);
                if previous.map(|mut c| {
                    c.provisional = false;
                    c
                }) != Some(crate::FieldChrome {
                    provisional: false,
                    ..chrome
                }) {
                    // A minimum-only change may leave the engine style equal.
                    // Drop its resolved floor and force a new measure probe.
                    self.field_minima.remove(&node);
                    self.mark_dirty(node);
                }
                add_chrome(&mut style, chrome);
                if chrome.minimum_height == 0.0
                    || crate::FieldKind::from_props(arena.props(slot)) == crate::FieldKind::Textarea
                {
                    self.field_minima.remove(&node);
                }
                if let Some(&minimum) = self.field_minima.get(&node) {
                    style.min_size.height = crate::solver::LengthPercentageAuto::length(minimum);
                }
                self.set_style(node, style);
            } else {
                self.field_chrome.remove(&node);
                self.field_minima.remove(&node);
                self.set_style(node, style);
            }
        }
        Ok(())
    }

    fn field_answers(
        &self,
        root: NodeId,
        arena: &NodeArena,
        measurer: &mut dyn TextMeasurer,
        candidates: impl Iterator<Item = NodeId>,
    ) -> Result<Vec<(NodeId, u32, Option<FieldChrome>)>, LayoutError> {
        let mut answers = Vec::new();
        for node in candidates {
            #[cfg(test)]
            {
                self.field_visits.set(self.field_visits.get() + 1);
            }
            let slot = self.slots[&node];
            let native = arena.is_native_text_control(slot);
            if !native {
                match self.field_chrome.get(&node) {
                    None => continue,
                    Some(None) => {
                        answers.push((node, slot, None));
                        continue;
                    }
                    Some(Some(_)) => {}
                }
            }
            let mut at = Some(node);
            let mut visible = true;
            let mut inside = false;
            while let Some(n) = at {
                visible &= self
                    .taffy
                    .style(n)
                    .is_ok_and(|s| s.display != crate::solver::Display::None);
                if n == root {
                    inside = true;
                    break;
                }
                at = self.taffy.parent(n);
            }
            if !inside || !visible {
                continue;
            }
            let chrome = if native {
                let text = arena.text_style(slot);
                let kind = FieldKind::from_props(arena.props(slot));
                let platform = arena.control_font(slot);
                let family = platform
                    .filter(|f| f.family_id == text.font_family)
                    .map_or_else(String::new, |f| f.family.clone());
                let request = FieldChromeRequest {
                    kind,
                    font: ControlFont {
                        family,
                        family_id: text.font_family,
                        size: text.font_size,
                        weight: text.font_weight,
                        style: text.font_style,
                    },
                    cell: arena.is_cell_field(slot),
                    labelled: (arena.props(slot).str(crate::PropId::Placeholder))
                        .is_some_and(|p| !p.is_empty()),
                };
                let chrome = measurer.field_chrome(&request);
                if !chrome.is_valid() {
                    return Err(LayoutError::InvalidFieldChrome(arena.local_id(slot)));
                }
                Some(chrome)
            } else {
                None
            };
            answers.push((node, slot, chrome));
        }
        Ok(answers)
    }

    /// Whether this layout used a stand-in chrome answer, including cache hits.
    pub fn provisional_chrome(&self) -> bool {
        self.provisional_chrome
    }

    /// A stand-in answer an earlier root's pass of this layout used stands.
    pub(crate) fn keep_provisional_chrome(&mut self, earlier: bool) {
        self.provisional_chrome |= earlier;
    }

    pub(super) fn settle_field_minima(&mut self, minima: IdMap<NodeId, f32>) -> bool {
        let mut changed = false;
        for (node, minimum) in minima {
            self.field_minima.insert(node, minimum);
            let mut style = self.taffy.style(node).expect("measured node").clone();
            let next = crate::solver::LengthPercentageAuto::length(minimum);
            if style.min_size.height != next {
                style.min_size.height = next;
                self.set_style(node, style);
                changed = true;
            }
        }
        changed
    }
}

/// A leaf's text, measured. A text control's is its host's control's own
/// where the host says so ([`TextMeasurer::field_text`], LLP 1115.001 D8);
/// every other paragraph, and a control's on a host that paints it, is the
/// paragraph engine's.
pub(super) fn text(
    arena: &NodeArena,
    slot: u32,
    measurer: &mut dyn TextMeasurer,
    stamp: Option<&crate::text::ParagraphStamp>,
    request: &TextMeasureRequest<'_>,
) -> TextMetrics {
    if arena.node_type(slot) == NodeType::TextInput {
        let kind = FieldKind::from_props(arena.props(slot));
        if let Some(metrics) = measurer.field_text(kind, request) {
            return metrics;
        }
    }
    match stamp {
        Some(stamp) => measurer.measure_identified(stamp, request),
        None => measurer.measure(request),
    }
}

fn add_chrome(style: &mut crate::solver::Style, chrome: FieldChrome) {
    // Authored borders are absolute lengths. Chrome is kept in a separate
    // record, but is represented as additional border inset inside Taffy so
    // parents, flex/grid probes and constraints all see the full outer frame.
    for (edge, extra) in [
        (&mut style.border.top, chrome.top),
        (&mut style.border.right, chrome.right),
        (&mut style.border.bottom, chrome.bottom),
        (&mut style.border.left, chrome.left),
    ] {
        *edge = crate::solver::LengthPercentage::length(
            edge.resolve_or_zero(None, crate::style::resolve_calc) + extra,
        );
    }
}

/// Resolve the frame floor into the node's sizing box using this pass's
/// actual percentage bases. Returning it to the engine lets flex/grid use
/// the same floor on their next size probe, before any frame is published.
pub(super) fn minimum(
    arena: &NodeArena,
    slot: u32,
    inputs: LayoutInput,
    style: &crate::solver::Style,
    chrome: FieldChrome,
) -> Option<f32> {
    if chrome.minimum_height == 0.0
        || FieldKind::from_props(arena.props(slot)) == FieldKind::Textarea
    {
        return None;
    }
    let inset = style
        .padding
        .resolve_or_zero(inputs.parent_size.width, crate::style::resolve_calc)
        + style
            .border
            .resolve_or_zero(inputs.parent_size.width, crate::style::resolve_calc);
    let floor = if style.box_sizing == crate::solver::BoxSizing::ContentBox {
        (chrome.minimum_height - inset.top - inset.bottom).max(0.0)
    } else {
        chrome.minimum_height
    };
    let authored = crate::style::taffy_style(arena, slot)
        .min_size
        .height
        .maybe_resolve(inputs.parent_size.height, crate::style::resolve_calc)
        .unwrap_or(0.0);
    Some(authored.max(floor))
}

#[cfg(test)]
#[test]
fn field_preparation_visits_only_fields() {
    use crate::{Kernel, MonospaceMeasurer, Op};
    for seed in [false, true] {
        let counts = [10, 1_000, 10_000].map(|rows| {
            let mut k = Kernel::with_monospace();
            let mut ops: Vec<_> = (1..=rows + 2)
                .map(|id| Op::CreateView {
                    id,
                    node_type: if id == 2 {
                        NodeType::TextInput
                    } else {
                        NodeType::View
                    },
                })
                .collect();
            ops.extend([
                Op::SetChildren {
                    id: 1,
                    children: (2..=rows + 2).collect(),
                },
                Op::AttachRoot { id: 1 },
            ]);
            k.apply(0, 1, &ops).unwrap();
            let arena = k.arena();
            let root = arena.slot_of(1).unwrap();
            let (mut layout, handles) = LayoutTree::of_subtrees(arena, &[root]);
            let start = std::time::Instant::now();
            let mut font = MonospaceMeasurer::default();
            if seed {
                layout
                    .field_answers(
                        handles[&root],
                        arena,
                        &mut font,
                        layout.slots.keys().copied(),
                    )
                    .unwrap();
            } else {
                layout
                    .prepare_fields(handles[&root], arena, &mut font)
                    .unwrap();
            }
            eprintln!(
                "field preparation {rows}: {} visits in {:?}",
                layout.field_visits.get(),
                start.elapsed()
            );
            layout.field_visits.get()
        });
        assert_eq!(
            counts == [1; 3],
            !seed,
            "one field visit per pass: {counts:?}"
        );
    }
}

#[cfg(test)]
#[test]
fn field_index_agrees_with_a_slot_scan_after_generated_edits() {
    use crate::{Kernel, MonospaceMeasurer, Op, StyleId, StyleMask, StyleProps, StyleValue};
    let mut k = Kernel::with_monospace();
    let create = |id| Op::CreateView {
        id,
        node_type: NodeType::TextInput,
    };
    let painted = |id| {
        let mut patch = StyleProps::default();
        patch
            .set_dynamic(StyleId::Appearance, &StyleValue::Text("none".into()))
            .unwrap();
        Op::SetStyle {
            id,
            patch: Box::new(patch),
        }
    };
    let view = |id| Op::CreateView {
        id,
        node_type: NodeType::View,
    };
    let children = |id, children| Op::SetChildren { id, children };
    let initial = [
        view(1),
        view(2),
        view(10),
        view(11),
        children(1, vec![2]),
        children(10, vec![11]),
        Op::AttachRoot { id: 1 },
        Op::AttachRoot { id: 10 },
    ];
    k.apply(0, 0, &initial).unwrap();

    // The oracle remembers when a visible native field was laid out.
    let mut applied = IdSet::default();
    let check = |kernel: &mut Kernel, applied: &IdSet<_>| {
        let (arena, tree, _) = kernel.parts();
        let scan: IdSet<_> = tree
            .slots
            .iter()
            .filter_map(|(&node, &slot)| {
                (arena.is_native_text_control(slot) || applied.contains(&arena.key(slot)))
                    .then_some(node)
            })
            .collect();
        assert_eq!(
            tree.field_chrome.keys().copied().collect::<IdSet<_>>(),
            scan
        );

        let mut direct = LayoutTree::new();
        for slot in arena
            .iter_live()
            .filter(|&slot| arena.is_native_text_control(slot))
        {
            let node = direct.new_leaf(taffy_style(arena, slot), slot, true);
            let mut font = MonospaceMeasurer::default();
            direct.prepare_fields(node, arena, &mut font).unwrap();
            assert!(direct.field_chrome[&node].is_some());
            direct.remove(node);
        }
    };
    let laid_out_fields = |kernel: &mut Kernel| {
        let (arena, tree, _) = kernel.parts();
        tree.slots
            .values()
            .copied()
            .filter(|&slot| {
                arena.is_native_text_control(slot) && {
                    let mut at = Some(slot);
                    let mut root = false;
                    while let Some(s) = at {
                        root = arena.is_root(s);
                        at = arena.parent(s);
                    }
                    root
                }
            })
            .map(|slot| arena.key(slot))
            .collect::<IdSet<_>>()
    };
    let mut random = 17u64;
    for step in 1..=192 {
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        let field = 3 + (random >> 32) as u32 % 7;
        if k.node(field).is_none() {
            k.apply(0, step, &[create(field)]).unwrap();
        }
        let edit = match step % 11 {
            0 => painted(field),
            1 => Op::ClearStyle {
                id: field,
                mask: StyleMask::of(StyleId::Appearance),
                written: true,
            },
            2 => Op::SetChildren {
                id: 1,
                children: vec![2, field],
            },
            3 => Op::SetChildren {
                id: 2,
                children: vec![field],
            },
            4 => Op::DestroyView { id: field },
            5 => children(11, vec![field]),
            6 => {
                k.apply(
                    0,
                    step,
                    &[children(2, vec![field]), children(11, vec![field])],
                )
                .unwrap();
                children(2, vec![field])
            }
            7 => {
                k.apply(
                    0,
                    step,
                    &[children(11, vec![field]), Op::DestroyView { id: 11 }],
                )
                .unwrap();
                k.apply(0, step, &[view(11)]).unwrap();
                children(10, vec![11])
            }
            8 => {
                k.reset();
                applied.clear();
                k.apply(0, step, &initial).unwrap();
                create(field)
            }
            _ => {
                let epoch = k.epoch();
                assert!(k
                    .apply(0, step, &[painted(field), Op::DestroyView { id: 1000 }])
                    .is_err());
                assert_eq!(k.epoch(), epoch);
                check(&mut k, &applied);
                continue;
            }
        };
        k.apply(0, step, &[edit]).unwrap();
        check(&mut k, &applied);
        for root in [1, 10] {
            k.compute_layout(root, Offer::definite(400., 300.)).unwrap();
        }
        let (arena, _, _) = k.parts();
        applied.retain(|&key| {
            arena.resolve(key).is_some_and(|mut slot| loop {
                if arena.is_root(slot) {
                    return false;
                }
                let Some(parent) = arena.parent(slot) else {
                    return true;
                };
                slot = parent;
            })
        });
        applied.extend(laid_out_fields(&mut k));
        check(&mut k, &applied);
        if step % 19 == 0 {
            k = k.rehydrate(Box::new(MonospaceMeasurer::default()));
            applied.clear();
            check(&mut k, &applied);
        }
    }
}

#[cfg(test)]
#[test]
fn direct_field_leaf_applies_native_chrome() {
    use crate::{Kernel, MonospaceMeasurer, Op, TextMetrics};

    struct Chrome(usize);
    impl TextMeasurer for Chrome {
        fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
            MonospaceMeasurer::default().measure(request)
        }

        fn field_chrome(&mut self, _: &FieldChromeRequest) -> FieldChrome {
            self.0 += 1;
            FieldChrome {
                left: 1.0,
                ..FieldChrome::default()
            }
        }
    }

    let mut k = Kernel::with_monospace();
    k.apply(
        0,
        0,
        &[
            Op::CreateView {
                id: 1,
                node_type: NodeType::TextInput,
            },
            Op::AttachRoot { id: 1 },
        ],
    )
    .unwrap();
    let arena = k.arena();
    let slot = arena.slot_of(1).unwrap();
    let mut tree = LayoutTree::new();
    let node = tree.new_leaf(taffy_style(arena, slot), slot, true);
    let mut chrome = Chrome(0);
    tree.compute(node, Offer::definite(100.0, 100.0), arena, &mut chrome)
        .unwrap();
    assert_eq!((chrome.0, tree.layout(node).border.left), (1, 1.0));
}
