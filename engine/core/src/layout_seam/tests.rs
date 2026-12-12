//! The seam's own tests, and the driver double other modules' tests mount.
use super::*;
use crate::{CoreFault, CoreSession, CoreVerdict, RefusalCause};

/// Every box is 100 points wide at its declared height; a scroll box's port is inset
/// by its layout border.
#[derive(Default)]
pub(crate) struct MockDriver {
    staged: Vec<(SlotId, i32, Option<i32>)>,
    committed: Vec<(SlotId, i32, Option<i32>)>,
}
impl LayoutDriver for MockDriver {
    fn set_text_source(&mut self, _: &TextSource) {}

    fn retire(self: Box<Self>) -> LayoutRetirement {
        Box::new(|| true)
    }
    fn begin(&mut self) {
        self.staged = self.committed.clone();
    }
    fn commit(&mut self) -> bool {
        self.committed = self.staged.clone();
        true
    }
    fn rollback(&mut self) -> Option<u64> {
        self.staged = self.committed.clone();
        Some(0)
    }
    fn mount(
        &mut self,
        id: SlotId,
        _: Option<SlotId>,
        kind: LayoutKind,
        style: &ComputedStyle,
        _: &str,
        _: Option<Constraints>,
    ) -> Result<bool, CoreFault> {
        let h = style.height.length(0)?.unwrap_or(1024);
        let border = style.border.length(0)?.unwrap_or(0);
        self.staged
            .push((id, h, (kind == LayoutKind::Scroll).then_some(border)));
        Ok(true)
    }
    fn unmount(&mut self, id: SlotId) -> Result<bool, CoreFault> {
        self.staged.retain(|(k, ..)| *k != id);
        Ok(true)
    }
    fn place_before(&mut self, _: SlotId, _: SlotId, _: Option<SlotId>) -> Result<(), CoreFault> {
        Ok(())
    }
    fn set_style(&mut self, id: SlotId, style: &ComputedStyle) -> Result<(), CoreFault> {
        let h = style.height.length(0)?.unwrap_or(1024);
        let border = style.border.length(0)?.unwrap_or(0);
        if let Some(entry) = self.staged.iter_mut().find(|(k, ..)| *k == id) {
            entry.1 = h;
            entry.2 = entry.2.map(|_| border);
        }
        Ok(())
    }
    fn set_text(&mut self, _: SlotId, _: &str) -> Result<bool, CoreFault> {
        Ok(true)
    }
    fn set_kind(&mut self, _: SlotId, _: LayoutKind) -> Result<(), CoreFault> {
        Ok(())
    }
    fn constrain_root(&mut self, _: SlotId, _: Constraints) -> Result<(), CoreFault> {
        Ok(())
    }
    fn flush<'a>(
        &'a mut self,
        _: &'a TextSource,
        emit: &'a mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> LayoutFlush<'a> {
        Box::pin(async move {
            for &(id, h, border) in &self.staged {
                emit(LayoutDelta {
                    id,
                    rect: Rect {
                        x: 0,
                        y: 0,
                        width: 6400,
                        height: h,
                    },
                    baseline: h,
                    first_line: 0,
                    participates: true,
                    interior: border.map(|b| {
                        LayoutInterior::Scroll(ScrollBounds {
                            left: b,
                            top: b,
                            width: 6400 - 2 * b,
                            height: h - 2 * b,
                            overflow_bottom: h - b,
                        })
                    }),
                })?;
            }
            Ok(DriverStats::default())
        })
    }
}

#[test]
fn unlinked_driver_refuses_layout_turn() {
    let mut s = CoreSession::new(1);
    let verdict = s.turn(|t| {
        t.layout_node(
            "hi",
            None,
            LayoutKind::Text,
            Constraints::new(6400, 6400),
            StyleSite::default(),
        )
    });
    assert_eq!(
        verdict,
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::InvalidPlan
        )))
    );
}

#[test]
fn refusal_observer_rejects_skipped_layout_replay() {
    for skip in [false, true] {
        let mut s = CoreSession::new(4);
        s.set_layout_driver(Some(Box::new(MockDriver::default())));
        let id = s
            .turn(|t| {
                t.layout_node(
                    "a",
                    None,
                    LayoutKind::Text,
                    Constraints::new(6400, 6400),
                    StyleSite::default(),
                )
            })
            .unwrap();
        let before = s.layout.row(id).unwrap().clone();
        let new = StyleSite::new(
            StyleIr::compile(&[StyleRule {
                selector: Selector::default(),
                specificity: 1,
                order: 0,
                property: StylePropId::HEIGHT,
                operand: StyleOperand::Value(StyleValue::Length(4096)),
            }])
            .unwrap(),
        );
        s.limits().committed_effects = 0;
        let verdict = s.turn(|t| {
            t.propose_effect(99)?;
            t.set_layout_style(id, new)?;
            t.into_view(|q| {
                assert_eq!(q.layout(id)?.rect.height, 4096);
                if skip {
                    q.turn.session.scratch.journal.drop_layout_records();
                }
                Ok(())
            })
        });
        assert_eq!(
            verdict,
            Err(CoreVerdict::Refused(RefusalCause::Fault(
                CoreFault::AllocationRefused
            )))
        );
        assert_eq!(*s.layout.row(id).unwrap() == before, !skip);
        let next = s.turn(|t| t.into_view(|q| q.layout(id))).unwrap();
        assert_eq!(next == before.output(), !skip);
    }
}

/// A refused turn leaves the styles last shared as the turn before left them: its own
/// are gone and none it replaced is lost, so the next box styled like a kept one holds
/// that one's allocation. Seed: a rollback that skips the kept styles' records keeps the
/// refused turn's styles and has lost the committed ones.
#[test]
fn a_refused_turn_restores_the_kept_styles() {
    let site = |height: i32| {
        StyleSite::new(
            StyleIr::compile(&[StyleRule {
                selector: Selector::default(),
                specificity: 1,
                order: 0,
                property: StylePropId::HEIGHT,
                operand: StyleOperand::Value(StyleValue::Length(height)),
            }])
            .unwrap(),
        )
    };
    let space = Constraints::new(6400, 6400);
    for skip in [false, true] {
        let mut s = CoreSession::new(4);
        s.set_layout_driver(Some(Box::new(MockDriver::default())));
        // As many boxes as styles are kept, each styled apart: the list is full.
        let ids: Vec<_> = s
            .turn(|t| {
                let mount = |h| t.layout_node("a", None, LayoutKind::Text, space, site(h));
                (1024..).take(KEPT).map(mount).collect()
            })
            .unwrap();
        let (kept, oldest) = (s.layout.styles.clone(), s.layout.oldest);
        assert_eq!(kept.len(), KEPT);
        s.limits().committed_effects = 0;
        let verdict = s.turn(|t| {
            t.propose_effect(99)?;
            // Each new style takes the place of one the turn before left.
            for (&id, height) in ids.iter().zip(8192..) {
                let value = StyleOperand::Value(StyleValue::Length(height));
                t.set_style_value(id, StylePropId::HEIGHT, Some(value))?;
            }
            t.into_view(|q| {
                let seam = &mut q.turn.session.layout;
                assert!(seam
                    .styles
                    .iter()
                    .zip(&kept)
                    .all(|(a, b)| !a.style.0.identical(&b.style.0)));
                if skip {
                    q.turn.session.scratch.journal.drop_style_records();
                }
                Ok(())
            })
        });
        assert_eq!(
            verdict,
            Err(CoreVerdict::Refused(RefusalCause::Fault(
                CoreFault::AllocationRefused
            )))
        );
        let restored = s.layout.oldest == oldest
            && s.layout.styles.len() == kept.len()
            && (s.layout.styles.iter().zip(&kept)).all(|(a, b)| a.style.0.identical(&b.style.0));
        assert_eq!(restored, !skip);
        let like_first = s
            .turn(|t| t.layout_node("b", None, LayoutKind::Text, space, site(1024)))
            .unwrap();
        let (new, first) = (s.layout.row(like_first), s.layout.row(ids[0]));
        let shared = new.unwrap().style.0.identical(&first.unwrap().style.0);
        assert_eq!(shared, !skip);
    }
}

/// What a body change costs where one box is named: the restyle visits and the
/// words of the set read to find the named boxes. `sparse` first marks the box in
/// the last slot the session can address and frees it; `root` names the root's own
/// size, and no other box is mounted.
#[cfg(debug_assertions)]
fn body_change(sparse: bool, root: bool) -> (u64, u64) {
    let named = || {
        StyleSite::new(
            StyleIr::compile(&[StyleRule {
                selector: Selector::default(),
                specificity: 1,
                order: 0,
                property: StylePropId::FONT_SIZE,
                operand: StyleOperand::Value(StyleValue::NamedFont(0)),
            }])
            .unwrap(),
        )
    };
    let mut s = CoreSession::new(4);
    s.layout
        .link(named::FontColumn::default(), Some(named::NAMED_STYLES));
    s.set_layout_driver(Some(Box::new(MockDriver::default())));
    let space = Constraints::new(6400, 6400);
    let top = s
        .turn(|t| {
            let (kind, text) = (LayoutKind::Container, LayoutKind::Text);
            let plain = StyleSite::default;
            if root {
                return t.layout_node("", None, kind, space, named());
            }
            let top = t.layout_node("", None, kind, space, plain())?;
            for _ in 0..8 {
                t.layout_node("a", Some(top), text, space, plain())?;
            }
            t.layout_node("a", Some(top), text, space, named())?;
            Ok(top)
        })
        .unwrap();
    if sparse {
        let mut j = TxnJournal::default();
        let last = SlotId {
            slot: crate::slot::SLOT_LIMIT - 1,
            generation: 1,
        };
        s.layout.depends(last, false, true, &mut j).unwrap();
        s.layout.depends(last, true, false, &mut j).unwrap();
    }
    let body = BodyFont::from_points(20.).unwrap();
    s.resize_session(&[top], space, body).unwrap();
    let counted = s.layout.counters();
    (counted.restyle_visits, counted.named_reads)
}

/// A body change finds the named boxes by the pages of slots that hold one, and the
/// words it reads to find them are counted beside its restyle visits. With one named
/// box among ten it reads one word and visits the root, the eight texts that inherit
/// the body and the named box; after a named box has lived in the last of the
/// session's 65,536 slots and gone, the count is the same and not the 1,024 words
/// of the set. A root that is itself named is restyled once, as a root.
#[cfg(debug_assertions)]
#[test]
fn a_body_change_reads_the_pages_that_hold_a_named_box_and_no_root_twice() {
    assert_eq!(crate::slot::SLOT_LIMIT, 65_536);
    assert_eq!(body_change(false, false), (10, 1), "ten slots");
    assert_eq!(body_change(true, false), (10, 1), "the last slot freed");
    assert_eq!(body_change(false, true), (1, 1), "a named root");
}

/// The set of named boxes reaches the session's slot limit: the box in the last slot
/// the session can address is marked and unmarked, each mark journaled by its slot,
/// and the set holds a word for each page of slots and no more. The set is made and
/// grows through the named styles' link: a seam without it marks nothing.
#[test]
fn a_named_style_in_the_last_slot_is_marked() {
    let mut seam = LayoutSeam::default();
    let mut j = TxnJournal::default();
    let last = SlotId {
        slot: crate::slot::SLOT_LIMIT - 1,
        generation: 1,
    };
    let read = |seam: &LayoutSeam, page: usize| {
        let held = seam.named.as_deref()?;
        let (word, pages) = held.read(page);
        Some((word, pages.to_vec()))
    };
    let unlinked = seam.depends(last, false, true, &mut j);
    assert_eq!(
        (unlinked, read(&seam, 0)),
        (Err(CoreFault::InvalidPlan), None)
    );
    seam.link(named::FontColumn::default(), Some(named::NAMED_STYLES));
    assert_eq!(seam.depends(last, false, true, &mut j), Ok(()));
    let pages = (crate::slot::SLOT_LIMIT / u64::BITS) as usize;
    let listed = Vec::from([pages as u32 - 1]);
    let ends = (read(&seam, pages - 1), read(&seam, pages));
    let marked = Some((Some(1 << 63), listed.clone()));
    assert_eq!(ends, (marked.clone(), Some((None, listed))));
    assert_eq!(seam.depends(last, true, true, &mut j), Ok(()));
    assert_eq!(read(&seam, pages - 1), marked);
    assert_eq!(seam.depends(last, true, false, &mut j), Ok(()));
    assert!((0..pages).all(|page| read(&seam, page) == Some((Some(0), Vec::new()))));
}

#[test]
fn select_control_accepts_option_children_while_other_form_controls_stay_leaves() {
    assert!(LayoutKind::Select.accepts_child(LayoutKind::Container));
    assert!(LayoutKind::Select.accepts_child(LayoutKind::Text));
    assert!(!LayoutKind::Checkbox.accepts_child(LayoutKind::Text));
    assert!(!LayoutKind::Range.accepts_child(LayoutKind::Container));
}
