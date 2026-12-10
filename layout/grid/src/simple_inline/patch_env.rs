//! Helper environment for `try_patch_prev_grid`: eligibility, offset recovery,
//! natural row-height probing, item finalization, and `ColdObs` recording.
use crate::geometry::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::simple_inline::support::{solve_empty_grid_item, solve_leaf_grid_item};
use crate::tracks::{unit, Breadth, Track};
use exact_layout::*;

#[derive(Clone, Copy)]
pub(super) struct ItemCell {
    pub(super) row_start: usize,
    pub(super) row_end: usize,
    pub(super) col_start: usize,
    pub(super) col_end: usize,
}

#[inline]
pub(super) fn rect_fits_in_box(ov: LayoutRect, off: LayoutPoint, size: LayoutSize) -> bool {
    i64::from(off.x.raw()) + i64::from(ov.x.raw()) >= 0
        && i64::from(off.y.raw()) + i64::from(ov.y.raw()) >= 0
        && i64::from(off.x.raw()) + i64::from(ov.x.raw()) + i64::from(ov.width.raw())
            <= i64::from(size.width.raw())
        && i64::from(off.y.raw()) + i64::from(ov.y.raw()) + i64::from(ov.height.raw())
            <= i64::from(size.height.raw())
}

#[inline]
pub(super) fn solver_for(d: Display) -> Solver {
    match d {
        Display::Flex => Solver::Flex,
        Display::Grid | Display::GridLanes => Solver::Grid,
        _ => Solver::Block,
    }
}

pub(super) struct PatchEnv<'a, 'b> {
    pub(super) ctx: &'a StepContext<'b>,
    pub(super) s: &'a BoxStyle,
    pub(super) geom: &'a BoxGeometry,
    pub(super) cols: &'a [Track],
    pub(super) calc: &'a CalcTable,
    pub(super) pf: FragmentId,
    pub(super) allow_block: bool,
    pub(super) allow_flex: bool,
    pub(super) allow_leaf: bool,
    pub(super) rec_obs: bool,
}

impl<'a, 'b> PatchEnv<'a, 'b> {
    #[inline]
    pub(super) fn col_area_x(&self, c0: usize, c1: usize) -> (i64, LayoutUnit) {
        let cx = self.cols[c0].start;
        let last = &self.cols[c1 - 1];
        let cw = unit(last.start - cx + i64::from(last.base.raw()));
        (cx + i64::from(self.geom.start[0].raw()), cw)
    }

    pub(super) fn item_eligible(&self, ch: NodeKey, cinfo: &NodeInfo<'_>) -> Option<(bool, bool)> {
        let cs = cinfo.style;
        if cs.display == Display::None {
            return None;
        }
        let simple_pos = cs.position == Position::Static || cs.position == Position::Relative;
        let has_kids = !cinfo.children.is_empty();
        let is_leaf = !has_kids && cinfo.has_leaf;
        if !simple_pos
            || cs.order != 0
            || cs.writing != Writing::default()
            || cs.columns.is_some()
            || cinfo.has_text
            || cinfo.deps.nan_lengths != 0
            || row_dependent_ratio(cs)
            || !matches!(
                cs.display,
                Display::Block | Display::Flex | Display::Grid | Display::GridLanes
            )
        {
            return None;
        }
        if has_kids {
            let ok = match cs.display {
                Display::Block => self.allow_block,
                Display::Flex => self.allow_flex,
                _ => true,
            };
            if !ok || cinfo.has_leaf || !non_scrolling_overflow(cs) {
                return None;
            }
        } else if is_leaf {
            if !self.allow_leaf
                || cs.aspect_ratio.is_some()
                || cs.is_scroll_container()
                || !matches!(cs.overflow[0], Overflow::Visible | Overflow::Clip)
                || !matches!(cs.overflow[1], Overflow::Visible | Overflow::Clip)
                || cs.leaf_sizing.is_replaced()
                || matches!(cs.leaf_sizing, LeafSizing::Block { .. })
                || self.ctx.tree.text_style(ch).properties.is_some()
                || !self
                    .ctx
                    .tree
                    .leaf_source(ch)
                    .flatten()
                    .is_some_and(|src| src.natural_block_is_final())
            {
                return None;
            }
        } else if (cs.display == Display::Block && !self.allow_block)
            || (cs.display == Display::Flex && !self.allow_flex)
            || cs.is_scroll_container()
            || !matches!(cs.overflow[0], Overflow::Visible | Overflow::Clip)
            || !matches!(cs.overflow[1], Overflow::Visible | Overflow::Clip)
            || (cs.aspect_ratio.is_some() && cs.display != Display::Block)
        {
            return None;
        }
        if matches!(
            item_alignment(self.s, cs, 0).0,
            AlignSelf::Baseline | AlignSelf::LastBaseline
        ) || matches!(
            item_alignment(self.s, cs, 1).0,
            AlignSelf::Baseline | AlignSelf::LastBaseline
        ) {
            return None;
        }
        Some((has_kids, is_leaf))
    }

    pub(super) fn expected_offset(
        &self,
        cs: &BoxStyle,
        is_leaf: bool,
        area: [(i64, LayoutUnit); 2],
        sz: LayoutSize,
    ) -> Option<(LayoutPoint, i64)> {
        let fgeo =
            ItemGeometry::new((self.geom, self.s), (cs, is_leaf), area, false, self.calc).ok()?;
        let ox = fgeo.offset(0, sz.width);
        let oy = fgeo.offset(1, sz.height);
        let mut offset = LayoutPoint {
            x: unit(ox),
            y: unit(oy),
        };
        if cs.position == Position::Relative && cs.inset != [LengthValue::Auto; 4] {
            let delta =
                relative_offset(cs.inset, fgeo.size.map(Some), Writing::default(), self.calc)
                    .ok()?;
            offset.x = offset.x + delta.x;
            offset.y = offset.y + delta.y;
        }
        Some((offset, oy))
    }

    pub(super) fn recover_col_w(&self, ch: NodeKey, sp: &ConstraintSpace) -> Option<LayoutUnit> {
        if let Some(w) = sp.percent_basis[0] {
            return Some(w);
        }
        let cs = self.ctx.tree.style(ch);
        if cs.margin[3] == LengthValue::Auto
            || cs.margin[1] == LengthValue::Auto
            || cs.margin[3].reads_basis(self.calc)
            || cs.margin[1].reads_basis(self.calc)
        {
            return None;
        }
        let ml = resolve_length(cs.margin[3], None, self.calc)
            .ok()?
            .unwrap_or_default();
        let mr = resolve_length(cs.margin[1], None, self.calc)
            .ok()?
            .unwrap_or_default();
        if let Available::Definite(aw) = sp.available[0] {
            if aw > LayoutUnit::ZERO || (ml == LayoutUnit::ZERO && mr == LayoutUnit::ZERO) {
                return Some(aw + ml + mr);
            }
        }
        if let Some((fw, _)) = sp.fixed[0] {
            let align_x = item_alignment(self.s, cs, 0).0;
            let stretched = (align_x == AlignSelf::Stretch
                || (align_x == AlignSelf::Normal && cs.aspect_ratio.is_none()))
                && !cs.leaf_sizing.is_replaced()
                && cs.size[0] == LengthValue::Auto
                && (cs.min_size[0] == LengthValue::Auto || cs.min_size[0].is_zero_px())
                && cs.max_size[0] == LengthValue::Auto
                && !cs.padding.iter().any(|p| p.reads_basis(self.calc));
            if stretched {
                let edges_x = box_edges(cs, None, self.calc).ok()?[0];
                if fw > edges_x {
                    return Some(fw + ml + mr);
                }
            }
        }
        None
    }

    pub(super) fn recover_row_h(
        &self,
        ch: NodeKey,
        sp: &ConstraintSpace,
        col_w: LayoutUnit,
    ) -> Option<LayoutUnit> {
        if let Some(h) = sp.percent_basis[1] {
            return Some(h);
        }
        let cs = self.ctx.tree.style(ch);
        if cs.margin[0] == LengthValue::Auto || cs.margin[2] == LengthValue::Auto {
            return None;
        }
        let mt = resolve_length(cs.margin[0], Some(col_w), self.calc)
            .ok()?
            .unwrap_or_default();
        let mb = resolve_length(cs.margin[2], Some(col_w), self.calc)
            .ok()?
            .unwrap_or_default();
        if let Available::Definite(ah) = sp.available[1] {
            if ah > LayoutUnit::ZERO || (mt == LayoutUnit::ZERO && mb == LayoutUnit::ZERO) {
                return Some(ah + mt + mb);
            }
        }
        if let Some((fh, _)) = sp.fixed[1] {
            let align_y = item_alignment(self.s, cs, 1).0;
            let stretched = (align_y == AlignSelf::Stretch
                || (align_y == AlignSelf::Normal && cs.aspect_ratio.is_none()))
                && !cs.leaf_sizing.is_replaced()
                && cs.size[1] == LengthValue::Auto
                && (cs.min_size[1] == LengthValue::Auto || cs.min_size[1].is_zero_px())
                && cs.max_size[1] == LengthValue::Auto;
            if stretched {
                let edges_y = box_edges(cs, Some(col_w), self.calc).ok()?[1];
                if fh > edges_y {
                    return Some(fh + mt + mb);
                }
            }
        }
        None
    }

    pub(super) fn recover_row_y(
        &self,
        cs: &BoxStyle,
        is_leaf: bool,
        col_w: LayoutUnit,
        row_h: LayoutUnit,
        old_p: PlacedChild,
        old_sz: LayoutSize,
    ) -> Option<i64> {
        let (zero_off, _) = self.expected_offset(cs, is_leaf, [(0, col_w), (0, row_h)], old_sz)?;
        Some(i64::from(old_p.offset.y.raw()) - i64::from(zero_off.y.raw()))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn measure_natural_height(
        &self,
        ch: NodeKey,
        cinfo: &NodeInfo<'_>,
        has_kids: bool,
        is_leaf: bool,
        area_x: i64,
        col_w: LayoutUnit,
        old_frag: FragmentId,
        cold: &mut ColdContext<'_>,
        budget: &mut Budget,
    ) -> Option<(LayoutUnit, Option<(FragmentId, ConstraintSpace, u64)>)> {
        let cs = cinfo.style;
        let mut mgeo = ItemGeometry::new(
            (self.geom, self.s),
            (cs, is_leaf),
            [(area_x, col_w), (0, LayoutUnit::ZERO)],
            true,
            self.calc,
        )
        .ok()?;
        let mb = mgeo.margin[1][0].unwrap_or_default() + mgeo.margin[1][1].unwrap_or_default();
        if has_kids {
            if mgeo.fit_inline {
                return None;
            }
            let solver = solver_for(cs.display);
            let (cid, crun) = if let Some(cached) = cold.lookup_cached(
                self.ctx.arena,
                ch,
                solver,
                &mgeo.space,
                cinfo.deps,
                cinfo.hints,
                cinfo.epoch,
            ) {
                (cached, 0)
            } else {
                let child_ctx = StepContext {
                    prior: None,
                    tree: self.ctx.tree,
                    arena: self.ctx.arena,
                    node: ch,
                    key: None,
                    child: None,
                    child_proof: None,
                    provisional: self.ctx.provisional,
                    shaping: &[],
                    inline_cache: None,
                };
                let qk = QuestionKind::Layout(mgeo.space);
                let id = match cold.try_answer(solver, &qk, &child_ctx, Some(old_frag), budget)? {
                    Ok(FrameAnswer::Layout(id)) => id,
                    _ => return None,
                };
                (
                    id,
                    if cold.recording_obs() {
                        cold.last_serial()
                    } else {
                        0
                    },
                )
            };
            let (h, oof_empty) = self
                .ctx
                .arena
                .with(cid, |f| (f.size.height, f.out_of_flow.is_empty()));
            if !oof_empty {
                self.ctx.arena.release(cid);
                return None;
            }
            Some((h + mb, Some((cid, mgeo.space, crun))))
        } else if is_leaf {
            let (_, h, _, _, _) = solve_leaf_grid_item(
                self.ctx.tree,
                ch,
                cs,
                &mut mgeo.space,
                mgeo.fit_inline,
                cold.leaf_memos,
                self.calc,
            )?;
            Some((h + mb, None))
        } else {
            let (_, h, _, _) = solve_empty_grid_item(cs, &mgeo.space, self.calc)?;
            Some((h + mb, None))
        }
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub(super) fn finalize_item(
        &self,
        idx: usize,
        ch: NodeKey,
        cinfo: &NodeInfo<'_>,
        has_kids: bool,
        is_leaf: bool,
        area: [(i64, LayoutUnit); 2],
        old_frag: FragmentId,
        prebuilt: Option<(FragmentId, ConstraintSpace, u64)>,
        cold: &mut ColdContext<'_>,
        budget: &mut Budget,
    ) -> Option<(
        FragmentId,
        LayoutSize,
        LayoutRect,
        Baselines,
        LayoutPoint,
        u64,
        bool,
    )> {
        let cs = cinfo.style;
        let mut fgeo =
            ItemGeometry::new((self.geom, self.s), (cs, is_leaf), area, false, self.calc).ok()?;
        let arena = self.ctx.arena;
        let (cid, f_size, f_ov, f_bls, child_run, reused_prev) = if has_kids {
            if fgeo.fit_inline {
                if let Some((pid, _, _)) = prebuilt {
                    arena.release(pid);
                }
                return None;
            }
            let mut reused_pb = None;
            if let Some((pid, pspace, prun)) = prebuilt {
                let p_h = arena.with(pid, |f| f.size.height);
                let ok = pspace.percent_basis[0] == fgeo.space.percent_basis[0]
                    && pspace.available[0] == fgeo.space.available[0]
                    && pspace.fixed[0] == fgeo.space.fixed[0]
                    && (fgeo.space.fixed[1].is_none()
                        || (natural_grid_item(self.ctx.tree, ch, cs)
                            && fgeo.space.fixed[1].is_some_and(|(th, d)| d.0 && th == p_h)));
                if ok {
                    reused_pb = Some((pid, prun));
                } else {
                    arena.release(pid);
                }
            }
            let (cid, crun, reused_p) = if let Some((pid, prun)) = reused_pb {
                (pid, prun, false)
            } else {
                let solver = solver_for(cs.display);
                let reused = (!cold.has_patched(ch)).then(|| {
                    arena.reuse_child_if_matches(
                        self.pf,
                        idx,
                        ch,
                        cinfo.epoch,
                        &fgeo.space,
                        cinfo.deps,
                        cinfo.hints,
                    )
                });
                if let Some(Some(id)) = reused {
                    (id, 0, true)
                } else if let Some(cached) = cold.lookup_cached(
                    arena,
                    ch,
                    solver,
                    &fgeo.space,
                    cinfo.deps,
                    cinfo.hints,
                    cinfo.epoch,
                ) {
                    (cached, 0, false)
                } else {
                    let child_ctx = StepContext {
                        prior: None,
                        tree: self.ctx.tree,
                        arena,
                        node: ch,
                        key: None,
                        child: None,
                        child_proof: None,
                        provisional: self.ctx.provisional,
                        shaping: &[],
                        inline_cache: None,
                    };
                    let qk = QuestionKind::Layout(fgeo.space);
                    let id =
                        match cold.try_answer(solver, &qk, &child_ctx, Some(old_frag), budget)? {
                            Ok(FrameAnswer::Layout(id)) => id,
                            _ => return None,
                        };
                    (id, if self.rec_obs { cold.last_serial() } else { 0 }, false)
                }
            };
            let (sz, ov, bl, pr, oof_empty) = arena.with(cid, |f| {
                (
                    f.size,
                    f.overflow_for_parent(cs),
                    f.baselines,
                    f.proof,
                    f.out_of_flow.is_empty(),
                )
            });
            if !oof_empty || pr == HeightProof::Unproved {
                arena.release(cid);
                return None;
            }
            (cid, sz, ov, bl, crun, reused_p)
        } else if is_leaf {
            if let Some((pid, _, _)) = prebuilt {
                arena.release(pid);
            }
            let (w, h, pad, bl, pr) = solve_leaf_grid_item(
                self.ctx.tree,
                ch,
                cs,
                &mut fgeo.space,
                fgeo.fit_inline,
                cold.leaf_memos,
                self.calc,
            )?;
            if pr == HeightProof::Unproved {
                return None;
            }
            let bls = Baselines {
                first: bl,
                last: bl,
            };
            let sz = LayoutSize {
                width: w,
                height: h,
            };
            let reused = if cold.has_patched(ch) {
                None
            } else {
                arena.reuse_child_if_matches(
                    self.pf,
                    idx,
                    ch,
                    cinfo.epoch,
                    &fgeo.space,
                    cinfo.deps,
                    cinfo.hints,
                )
            };
            let (cid, crun, reused_p) = if let Some(id) = reused {
                (id, 0, true)
            } else {
                let crun = if self.rec_obs { cold.alloc_serial() } else { 0 };
                let id = arena.insert_leaf_in_space(
                    &fgeo.space,
                    cinfo.deps,
                    cinfo.hints,
                    cinfo.epoch,
                    ch,
                    sz,
                    pad,
                    cs.border,
                    bls,
                    None,
                    pr,
                );
                (id, crun, false)
            };
            (
                cid,
                sz,
                LayoutRect {
                    width: w,
                    height: h,
                    ..Default::default()
                },
                bls,
                crun,
                reused_p,
            )
        } else {
            if let Some((pid, _, _)) = prebuilt {
                arena.release(pid);
            }
            let (w, h, pad, pr) = solve_empty_grid_item(cs, &fgeo.space, self.calc)?;
            if pr == HeightProof::Unproved {
                return None;
            }
            let sz = LayoutSize {
                width: w,
                height: h,
            };
            let reused = if cold.has_patched(ch) {
                None
            } else {
                arena.reuse_child_if_matches(
                    self.pf,
                    idx,
                    ch,
                    cinfo.epoch,
                    &fgeo.space,
                    cinfo.deps,
                    cinfo.hints,
                )
            };
            let (cid, crun, reused_p) = if let Some(id) = reused {
                (id, 0, true)
            } else {
                let crun = if self.rec_obs { cold.alloc_serial() } else { 0 };
                let id = arena.insert_leaf_in_space(
                    &fgeo.space,
                    cinfo.deps,
                    cinfo.hints,
                    cinfo.epoch,
                    ch,
                    sz,
                    pad,
                    cs.border,
                    Baselines::default(),
                    (cs.display == Display::Block).then_some(LayoutUnit::ZERO),
                    pr,
                );
                (id, crun, false)
            };
            (
                cid,
                sz,
                LayoutRect {
                    width: w,
                    height: h,
                    ..Default::default()
                },
                Baselines::default(),
                crun,
                reused_p,
            )
        };

        let ox = fgeo.offset(0, f_size.width);
        let oy = fgeo.offset(1, f_size.height);
        let mut offset = LayoutPoint {
            x: unit(ox),
            y: unit(oy),
        };
        if cs.position == Position::Relative && cs.inset != [LengthValue::Auto; 4] {
            let Ok(delta) =
                relative_offset(cs.inset, fgeo.size.map(Some), Writing::default(), self.calc)
            else {
                arena.release(cid);
                return None;
            };
            offset.x = offset.x + delta.x;
            offset.y = offset.y + delta.y;
        }
        Some((cid, f_size, f_ov, f_bls, offset, child_run, reused_prev))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_child_obs(
        &self,
        cold: &mut ColdContext<'_>,
        prev_serial: Option<u64>,
        ch: NodeKey,
        display: Display,
        cell: ItemCell,
        row_auto: bool,
        cid: FragmentId,
        child_run: u64,
        reused_prev: bool,
    ) {
        if let Some(pser) = prev_serial {
            if !reused_prev {
                let sp_id = self.ctx.arena.with(cid, |f| f.key.0);
                let final_sp = self.ctx.arena.space(sp_id);
                let col_auto = (cell.col_start..cell.col_end).any(|c| {
                    self.cols[c].min == Breadth::Auto || self.cols[c].max == Breadth::Auto
                });
                let ineligible = (col_auto && final_sp.fixed[0].is_some())
                    || (row_auto && final_sp.fixed[1].is_some());
                cold.record_obs(ColdObs {
                    parent: self.ctx.node,
                    parent_solver: Solver::Grid,
                    parent_run: pser,
                    child: ch,
                    child_solver: solver_for(display),
                    child_run: (child_run != 0).then_some(child_run),
                    fragment: cid,
                    space: sp_id,
                    ineligible,
                    measure_unconstrained_block: false,
                    intrinsic_sizes: None,
                });
            }
        }
    }
}
