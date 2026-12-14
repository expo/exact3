//! A window row's render collects reads and panel facts within its remaining byte budget.
use super::*;

struct WindowReads<'a> {
    row_enclosing: &'a Cell<bool>,
    facts: Option<Rc<crate::tabs::Facts>>,
    left: usize,
    region: u32,
}

impl exact_core_regions::template::Sole for WindowReads<'_> {
    fn keeps(&self, _: &Plan, _: u32, _: bool) -> bool {
        false
    }

    fn tracks_owned(&self) -> bool {
        true
    }

    fn entered_fill(&self) {
        // A fill can read a captured item directly from its caller's context.
        self.row_enclosing.set(true);
    }

    fn collects_panel_facts(&self) -> bool {
        true
    }

    fn panel_facts(&mut self, facts: Box<dyn Any>) {
        self.facts = Some(Rc::new(*facts.downcast().expect("window row panel facts")));
    }

    fn keeps_window(&self, _: u32) -> bool {
        false
    }
    fn selects_panels(&self) -> bool {
        false
    }

    fn begin(&mut self) {}
    fn charge_outer(&mut self, _: &Plan, bytes: usize) -> Result<(), Trap> {
        self.left = self
            .left
            .checked_sub(bytes)
            .ok_or_else(|| Trap::ValueTooLarge { pc: 0 }.at(ReadSite::Region(self.region)))?;
        Ok(())
    }
    fn release_outer(&mut self, bytes: usize) {
        self.left = self.left.saturating_add(bytes);
    }
    fn placed(&mut self, _: &str, _: SlotId) -> bool {
        false
    }
    fn replaced(&mut self, _: &[SlotId]) {}
    fn retiring(&mut self, _: &[SlotId]) {}
    fn before_kept(
        &mut self,
        _: &Plan,
        _: SlotId,
        _: &mut dyn Scope,
        _: &Turn<'_>,
    ) -> Result<(), Trap> {
        Ok(())
    }

    fn render(
        &mut self,
        _: &exact_core_regions::template::Forest,
        _: SoleSite,
        _: &Plan,
        _: &mut dyn Scope,
        _: &LocalWrites<Value>,
        _: &mut Instances<Value>,
    ) -> Result<(Vec<Node<Value>>, usize), Trap> {
        unreachable!("window reads keep no nested region")
    }
}

impl List {
    pub(super) fn render(
        &self,
        child: Child,
        program: &rows::Program<'_>,
        p: &Plan,
        scope: &mut dyn Scope,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
        left: usize,
    ) -> Result<RenderedChild, Trap> {
        let mut window = WindowReads {
            row_enclosing: &self.row_enclosing,
            facts: None,
            left,
            region: self.site.region,
        };
        let (children, reads, bytes) = match child {
            Child::Space(..) => (vec![], Default::default(), 0),
            Child::Row(i) => {
                let mut r = exact_core_regions::template::Rendered::default();
                let mut render = |scope: &mut dyn Scope| {
                    (program.links.occurrence)(
                        program.program,
                        p,
                        self.site.region,
                        &self.site.path,
                        &self.site.context,
                        scope,
                        previous,
                        writes,
                        live,
                        self.row(i).as_occurrence(),
                        i,
                        &mut Some(&mut window),
                        &mut r,
                    )
                };
                // A measurement can outlive its mounted row. Remember enclosing reads
                // on the staged list even after the reading row leaves the window.
                if !self.site.frames.is_empty() && !self.row_enclosing.get() {
                    window_inputs(
                        &self.site.context,
                        scope,
                        &|read| match read {
                            WindowRead::Prop(id) => {
                                if self.site.context.component_prop(id).is_none()
                                    && !self.site.literal_argument(p, id)
                                {
                                    self.row_enclosing.set(true);
                                }
                            }
                            WindowRead::Enclosing => self.row_enclosing.set(true),
                        },
                        render,
                    )?
                } else {
                    render(scope)?
                };
                if let Some(theme) = program.theme {
                    (theme.rows)(p, &mut r.nodes)
                }
                (r.nodes, r.reads, r.bytes)
            }
        };
        Ok(RenderedChild {
            node: nodes::view(self, child, children),
            reads,
            bytes,
            panels: window.facts,
        })
    }
}
