use super::*;

enum Stage {
    Clear,
    Intrinsic,
    Band,
    Layout,
    Receive,
    Export,
}
type Assumption = (U, Option<ExclusionSpaceId>, bool);

pub(super) struct Child {
    node: NodeKey,
    stage: Stage,
    space: ConstraintSpace,
    m: LayoutSides,
    strut: MarginStrut,
    bfc: bool,
    float: bool,
    adjoins: bool,
    clearance: Option<U>,
    base: U,
    y: U,
    x: U,
    scan: usize,
    l: U,
    r: U,
    next: Option<U>,
    required: U,
    preferred: Option<U>,
    probe_height: U,
    assumed: Option<Assumption>,
    attempts: usize,
    export_origin: LayoutPoint,
    exports: Vec<ExclusionRect>,
}
impl Child {
    pub fn new(
        f: &BlockFrame,
        ctx: &StepContext<'_>,
        node: NodeKey,
    ) -> Result<Self, UnitDiagnostic> {
        let s = ctx.tree.style(node);
        let mut space = f.child_space(ctx, node);
        let m = sides(s.margin, space.percent_basis[0], ctx.tree.calc_table())?;
        let float = s.float != FloatSide::None;
        let strut = if float {
            MarginStrut::default()
        } else {
            margin(f.pending, m.top)
        };
        let adjoins = f.adjoins && !float;
        let base = f.cursor();
        let y = if adjoins { base } else { base + sum(strut) };
        let bfc = separate(s);
        space.new_formatting_context = bfc;
        let mut measure = space.clone();
        measure.available[0] = Available::MaxContent;
        let metrics = Metrics::new(s, &measure, ctx.tree.calc_table())?;
        let width = metrics.size[0];
        Ok(Self {
            node,
            stage: Stage::Clear,
            space,
            m,
            strut,
            bfc,
            float,
            adjoins,
            clearance: None,
            base,
            y,
            x: Z,
            scan: 0,
            l: Z,
            r: Z,
            next: None,
            required: width.unwrap_or(metrics.min[0]),
            preferred: width,
            probe_height: metrics.size[1].unwrap_or(Z),
            assumed: None,
            attempts: 0,
            export_origin: LayoutPoint::default(),
            exports: vec![],
        })
    }
    fn reset_band(&mut self, f: &BlockFrame) {
        self.scan = 0;
        self.l = f.metrics.start.x;
        self.r = self.l + f.metrics.inner(0).unwrap_or(U::MAX);
        self.next = None;
        self.stage = Stage::Band;
    }
    /// CSS 2 §10.3.3: auto inline margins share the space the band leaves,
    /// never below zero, and the offset runs from the container's
    /// inline-start edge, the right one when its direction is rtl.
    fn inline_offset(&self, f: &BlockFrame, ctx: &StepContext<'_>, width: U) -> U {
        let s = ctx.tree.style(self.node);
        let rtl = ctx.tree.style(ctx.node).writing.direction == Direction::Rtl;
        if f.metrics.inner(0).is_none() {
            return self.x;
        }
        let auto = |i: usize| s.margin[i] == LengthValue::Auto;
        let (start, end, start_auto, end_auto) = if rtl {
            (self.m.right, self.m.left, auto(1), auto(3))
        } else {
            (self.m.left, self.m.right, auto(3), auto(1))
        };
        let spare = self.r - self.l - width - start - end;
        let start = match (start_auto, end_auto) {
            (true, true) => U::from_raw(spare.raw() / 2).max(Z),
            (true, false) => spare.max(Z),
            _ => start,
        };
        if rtl {
            self.r - start - width
        } else {
            self.l + start
        }
    }
    fn answer(&mut self, f: &mut BlockFrame, ctx: &StepContext<'_>) -> FrameStep {
        let FrameAnswer::Layout(id) = ctx.child.unwrap().expect("completed block child answer")
        else {
            unreachable!()
        };
        let frag = ctx.arena.get(id);
        let style = ctx.tree.style(self.node);
        if self.bfc && frag.size.height > self.probe_height && !f.rects.is_empty() {
            self.probe_height = frag.size.height;
            self.reset_band(f);
            return FrameStep::Continue;
        }
        let origin = f.origin();
        let mut lead = sum(self.strut);
        if !self.bfc && self.assumed.is_none() {
            lead = frag.bfc_block_offset.unwrap_or(lead)
        }
        let offset = if self.bfc {
            self.y
        } else if self.adjoins {
            self.base
        } else if self.assumed.is_some() {
            frag.bfc_block_offset.expect("resolved float placement") - origin.y
        } else {
            (self.base + lead).max(self.clearance.unwrap_or(U::MIN))
        };
        if !self.bfc && !f.rects.is_empty() {
            let produced = (origin.y + offset, frag.exclusions_out, frag.self_collapsing);
            if self.assumed != Some(produced) {
                self.attempts += 1;
                let bands = f.band_edges.len() + 1;
                let limit = bands + 2;
                debug_assert!(self.attempts < limit, "float layout did not converge");
                if self.attempts < limit {
                    if self.adjoins && self.assumed.is_none() {
                        f.resolved_leading = lead
                    }
                    self.assumed = Some(produced);
                    self.space.bfc_offset = Some(point(origin.x + self.x, produced.0));
                    self.stage = Stage::Layout;
                    return FrameStep::Continue;
                }
            }
        }
        f.hold(ctx, id);
        let x = if self.float {
            self.x
        } else {
            self.inline_offset(f, ctx, frag.size.width)
        };
        let p = point(x, offset);
        let mut visual = p;
        if style.position == Position::Relative {
            let basis = self.space.percent_basis;
            let calc = ctx.tree.calc_table();
            let [top, right, bottom, left] = match resolve_lengths(
                style.inset,
                [basis[1], basis[0], basis[1], basis[0]],
                calc,
            ) {
                Ok(insets) => insets,
                Err(error) => return error.into(),
            };
            visual.x = visual.x + left.unwrap_or(Z - right.unwrap_or(Z));
            visual.y = visual.y + top.unwrap_or(Z - bottom.unwrap_or(Z));
        }
        f.place(ctx, id, visual);
        f.width = f
            .width
            .max(self.x + frag.size.width + self.m.right - f.metrics.start.x);
        if self.float {
            let rect = LayoutRect {
                x: origin.x + p.x - self.m.left,
                y: origin.y + p.y - self.m.top,
                width: (frag.size.width + self.m.left + self.m.right).max(Z),
                height: (frag.size.height + self.m.top + self.m.bottom).max(Z),
            };
            f.rects.push(ExclusionRect {
                rect,
                side: if left(style.float, style.writing.direction) {
                    FloatSide::Left
                } else {
                    FloatSide::Right
                },
            });
            f.float_bottom = f.float_bottom.max(rect.y + rect.height - origin.y);
            f.float_top = Some(rect.y - origin.y);
            f.dirty_exclusions = true;
        } else {
            f.measured &= frag.proof != HeightProof::Unproved;
            f.baseline(frag.baselines.first, frag.baselines.last, visual.y);
            if frag.self_collapsing && self.clearance.is_none() {
                f.pending = margin(join(self.strut, frag.end_margin_strut), self.m.bottom);
                if self.adjoins {
                    f.leading = f.pending;
                    f.resolved_leading = sum(f.leading);
                }
            } else {
                if self.adjoins && self.assumed.is_none() {
                    f.resolved_leading = lead;
                }
                f.has_content = true;
                f.adjoins = false;
                f.cursor = f
                    .cursor
                    .add_unit(offset - self.base)
                    .add_unit(frag.size.height);
                f.pending = margin(frag.end_margin_strut, self.m.bottom);
            }
            if !self.bfc && frag.exclusions_out != self.space.exclusions {
                if let Some(e) = frag.exclusions_out {
                    self.exports = ctx.arena.exclusions(e).rects.into_vec();
                    self.scan = if self.space.exclusions.is_some() {
                        f.rects.len()
                    } else {
                        0
                    };
                    self.export_origin = translate(origin, p);
                    self.stage = Stage::Export;
                    return FrameStep::Continue;
                }
            }
        }
        f.phase = Phase::Children;
        FrameStep::Continue
    }
    pub fn step(&mut self, f: &mut BlockFrame, ctx: &StepContext<'_>) -> FrameStep {
        let s = ctx.tree.style(self.node);
        let origin = f.origin();
        match self.stage {
            Stage::Clear => {
                if s.clear != ClearSide::None {
                    if let Some(e) = f.rects.get(self.scan) {
                        self.scan += 1;
                        if clears(
                            s.clear,
                            left(e.side, s.writing.direction),
                            s.writing.direction,
                        ) {
                            let bottom = e.rect.y + e.rect.height - origin.y;
                            if bottom > self.y {
                                self.clearance =
                                    Some(self.clearance.map_or(bottom, |v| v.max(bottom)))
                            }
                        }
                        return FrameStep::Continue;
                    }
                }
                if let Some(clear) = self.clearance {
                    self.y = clear;
                    self.adjoins = false;
                }
                if self.float {
                    self.y = (self.base + if f.adjoins { Z } else { sum(f.pending) })
                        .max(self.clearance.unwrap_or(U::MIN))
                        .max(f.float_top.unwrap_or(U::MIN))
                        + self.m.top;
                }
                let shrink_to_fit = self.float || (self.bfc && !f.rects.is_empty());
                if shrink_to_fit && self.preferred.is_none() {
                    self.stage = Stage::Intrinsic;
                    return f.ask_intrinsic(ctx, self.node);
                }
                self.reset_band(f);
            }
            Stage::Intrinsic => {
                let FrameAnswer::Intrinsic(v) = ctx.child.unwrap().unwrap() else {
                    unreachable!()
                };
                self.required = v.min_content;
                self.preferred = Some(v.max_content);
                self.reset_band(f)
            }
            Stage::Band => {
                if self.bfc {
                    if let Some(e) = f.rects.get(self.scan) {
                        self.scan += 1;
                        let rect = e.rect;
                        let y = origin.y + self.y - if self.float { self.m.top } else { Z };
                        let outer_height = if self.float {
                            self.probe_height + self.m.top + self.m.bottom
                        } else {
                            self.probe_height
                        };
                        if rect.y < y + outer_height.max(U::from_raw(1)) && rect.y + rect.height > y
                        {
                            if left(e.side, s.writing.direction) {
                                self.l = self.l.max(rect.x + rect.width - origin.x)
                            } else {
                                self.r = self.r.min(rect.x - origin.x)
                            }
                            let end = rect.y + rect.height - origin.y
                                + if self.float { self.m.top } else { Z };
                            self.next = Some(self.next.map_or(end, |n| n.min(end)));
                        }
                        return FrameStep::Continue;
                    }
                }
                let available = (self.r - self.l - self.m.left - self.m.right).max(Z);
                if self.required > available {
                    if let Some(next) = self.next {
                        self.y = next;
                        self.reset_band(f);
                        return FrameStep::Continue;
                    }
                }
                let width = if self.float {
                    self.preferred
                        .unwrap_or(Z)
                        .min(available)
                        .max(self.required)
                } else {
                    available
                };
                if self.float && s.size[0] == LengthValue::Auto {
                    self.space.fixed[0] = Some((width, Definite(true)))
                }
                if self.float || matches!(self.space.available[0], Available::Definite(_)) {
                    self.space.available[0] = Available::Definite(width);
                }
                let right_float = self.float && !left(s.float, s.writing.direction);
                self.x = if right_float {
                    self.r
                        - self.m.right
                        - self
                            .preferred
                            .unwrap_or(width)
                            .min(width)
                            .max(self.required)
                } else {
                    self.l + self.m.left
                };
                if !self.bfc {
                    self.space.exclusions = f.exclusion_id(ctx);
                    self.space.margin_strut = self.strut;
                }
                self.stage = Stage::Layout
            }
            Stage::Layout => {
                self.stage = Stage::Receive;
                return f.ask_box(ctx, self.node, self.space.clone());
            }
            Stage::Receive => return self.answer(f, ctx),
            Stage::Export => {
                if let Some(mut e) = self.exports.get(self.scan).copied() {
                    self.scan += 1;
                    if self.space.exclusions.is_none() {
                        let p = self.export_origin;
                        e.rect.x = e.rect.x + p.x;
                        e.rect.y = e.rect.y + p.y;
                    }
                    f.float_bottom = f.float_bottom.max(e.rect.y + e.rect.height - origin.y);
                    f.float_top = Some(f.float_top.unwrap_or(U::MIN).max(e.rect.y - origin.y));
                    f.rects.push(e);
                    f.dirty_exclusions = true;
                } else {
                    f.phase = Phase::Children;
                }
            }
        }
        FrameStep::Continue
    }
}
