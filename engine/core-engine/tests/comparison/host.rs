const VIEWPORT: Viewport = Viewport {
    width: 320.,
    height: 640.,
    font: 16.,
};

struct Measurer;

impl Platform for Measurer {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let advance = size * 0.6;
        let per_line = ((width / advance).floor() as usize).max(1);
        let (mut widest, mut lines) = (0, 0);
        for line in text.split('\n') {
            let chars = line.chars().count();
            widest = widest.max(chars.min(per_line));
            lines += chars.max(1).div_ceil(per_line);
        }
        Metrics::new(
            (advance * widest as f32).min(width),
            size * 1.2 * lines as f32,
            size * 0.8,
        )
    }
}

/// Keep the stock line height and width. A common representable baseline lets
/// both hosts publish their typography row exactly, even in the native catalogue.
#[derive(Clone, Copy)]
struct GridBaseline;
impl Platform for GridBaseline {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let m = Measurer.measure(text, size, width);
        Metrics::new(m.width, m.height, (m.baseline * 64.).round() / 64.)
    }
}

fn grid_baseline_inputs() -> exact_core_engine::HostInputs {
    let mut host = measured();
    host.platform = Box::new(SizeOnly(GridBaseline));
    host
}

/// The comparison's host inputs: the viewport, the measurer both engines receive and the
/// column the current engine shows.
fn measured() -> exact_core_engine::HostInputs {
    measured_at(VIEWPORT)
}
fn measured_at(viewport: Viewport) -> exact_core_engine::HostInputs {
    exact_core_engine::HostInputs {
        viewport,
        platform: Box::new(SizeOnly(Measurer)),
        column: exact_kernel::style::metrics::column(),
    }
}

/// A size-only platform read from the styled request, as the current engine's own adapter
/// reads it: the runs' text, the first run's size and the offered width.
struct SizeOnly<P>(P);
impl<P: Platform> StyledPlatform for SizeOnly<P> {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        self.0.measure(&text, r.runs[0].style.font_size, width)
    }
}

/// A styled platform whose answer depends on the typography each request carries: the
/// letter spacing widens every advance, `nowrap` and `pre` keep one line, and the clamp
/// bounds the lines. It records, by text, the spacing, clamp and white space it was sent.
#[cfg(exact_typography)]
#[derive(Clone, Default)]
struct Typeset(
    std::rc::Rc<std::cell::RefCell<BTreeMap<String, (f32, u32, exact_kernel::WhiteSpace)>>>,
);
#[cfg(exact_typography)]
impl StyledPlatform for Typeset {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        use exact_kernel::WhiteSpace;
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let (style, paragraph) = (&r.runs[0].style, &r.paragraph);
        let (clamp, white_space) = (paragraph.line_clamp, paragraph.white_space);
        self.0
            .borrow_mut()
            .insert(text.clone(), (style.letter_spacing, clamp, white_space));
        let advance = style.font_size * 0.5 + style.letter_spacing;
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let wraps = !matches!(white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
        let per_line = match wraps {
            true => ((width / advance).floor() as usize).max(1),
            false => usize::MAX,
        };
        let chars = text.chars().count();
        let mut lines = chars.max(1).div_ceil(per_line);
        if clamp != 0 {
            lines = lines.min(clamp as usize);
        }
        let widest = advance * chars.min(per_line) as f32;
        Metrics::new(
            if wraps { widest.min(width) } else { widest },
            style.font_size * 1.25 * lines as f32,
            style.font_size * 0.75,
        )
    }
}

/// What an engine states, under test, of where its nodes come from in the plan (LLP 1190
/// C10): for each of `nodes` it holds, its place, and each windowed-list child the engine
/// itself owns. No host asks this.
trait Placed {
    fn places(&self, nodes: &[u32]) -> Vec<(u32, scene::Place)>;
    fn owned(&self, nodes: &[u32]) -> Vec<(u32, scene::Owned)>;
    /// The router it holds, where it states one.
    fn visits(&self) -> Option<scrolled::Visits> {
        None
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> Placed
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
{
    fn places(&self, nodes: &[u32]) -> Vec<(u32, scene::Place)> {
        let place = |&node: &u32| {
            let (site, address) = self.place(node)?;
            // The holder of a windowed list's row, and its gap, are of no declaration of
            // the plan: they come from no site.
            if site == exact_core_plan::lists::VIEW {
                return None;
            }
            let keys = address.map_or(Some(Vec::new()), |a| scene::row_keys(&a))?;
            Some((node, scene::Place { site, keys }))
        };
        nodes.iter().filter_map(place).collect()
    }

    fn owned(&self, nodes: &[u32]) -> Vec<(u32, scene::Owned)> {
        self.windowed_children(nodes)
            .into_iter()
            .map(|(node, list, kind)| {
                let owned = match kind {
                    Ok(row) => scene::Owned::Holder(list, scene::normalize_row(&row)),
                    Err(gap) => scene::Owned::Gap(list, gap),
                };
                (node, owned)
            })
            .collect()
    }
}

impl<S: exact_engine_interim::Answering> Placed for Interim<S> {
    fn places(&self, nodes: &[u32]) -> Vec<(u32, scene::Place)> {
        let asked: std::collections::BTreeSet<u32> = nodes.iter().copied().collect();
        let stated = self.selected_places().into_iter();
        let place = |(node, site, rows): (u32, u32, Vec<(exact_plan::Value, u32)>)| {
            let keys = (rows.iter())
                .map(|(key, repeat)| scene::row(key, *repeat))
                .collect();
            (node, scene::Place { site, keys })
        };
        stated.filter(|s| asked.contains(&s.0)).map(place).collect()
    }
    fn owned(&self, nodes: &[u32]) -> Vec<(u32, scene::Owned)> {
        let asked: std::collections::BTreeSet<u32> = nodes.iter().copied().collect();
        self.selected_windowed_children()
            .into_iter()
            .filter(|(node, _, _)| asked.contains(node))
            .map(|(node, list, kind)| {
                let owned = match kind {
                    Ok((key, repeat)) => scene::Owned::Holder(list, scene::row(&key, repeat)),
                    Err(gap) => scene::Owned::Gap(list, gap),
                };
                (node, owned)
            })
            .collect()
    }
    fn visits(&self) -> Option<scrolled::Visits> {
        scrolled::Visits::of(self.scroll_router_value()?)
    }
}

impl<S: exact_engine_interim::Answering> Placed for exact_engine_interim::Calling<S> {
    fn places(&self, nodes: &[u32]) -> Vec<(u32, scene::Place)> {
        Placed::places(&**self, nodes)
    }
    fn owned(&self, nodes: &[u32]) -> Vec<(u32, scene::Owned)> {
        Placed::owned(&**self, nodes)
    }
    fn visits(&self) -> Option<scrolled::Visits> {
        Placed::visits(&**self)
    }
}

struct Host<E: Engine> {
    engine: E,
    /// What the engine states of its nodes' places (`Placed`).
    placed: fn(&E, &[u32]) -> Vec<(u32, scene::Place)>,
    /// What the engine itself owns as windowed-list row holders and gaps (`Placed`).
    owned: fn(&E, &[u32]) -> Vec<(u32, scene::Owned)>,
    /// What the engine states of its router (`Placed`), and the plan's declared tabs.
    visits: fn(&E) -> Option<scrolled::Visits>,
    tabs: std::collections::BTreeSet<String>,
    /// Every node this host's scene holds or a revision it took has shown: each is asked
    /// of the engine at every revision taken.
    asked: std::collections::BTreeSet<u32>,
    /// The engine's answer at each revision this host took and has not applied.
    answers: BTreeMap<scene::At, scene::Answer>,
    /// The engine's reader held alone at every answer this host's scene, or a copy of
    /// it, came to hold (`scene::Alone`).
    alone: scene::Alone,
    scene: Snapshot,
    identities: scene::Identities,
    turns: u64,
    /// Authored strings, each asked of `Find` at every checkpoint.
    names: Vec<String>,
    /// The revisions this host took, in order; a journal names one by its ordinal.
    received: Vec<u64>,
    /// The last revision this host took and could not apply.
    unapplied: Option<exact_scene::Revision>,
    generations: BTreeMap<u64, u64>,
    handlers: Option<BTreeMap<(u32, &'static str), String>>,
    /// The work the checkpoints took, in order: each one's target and its capability, for
    /// a later reply.
    issued: Vec<(String, E::Capability)>,
    /// The laws of a handle, held of this engine alone at every revision applied.
    laws: scene::Laws,
    /// A defect made once in a revision this host is given, and whether it was made.
    breaks: Option<(scene::Break, bool)>,
    /// What a defect that lasts states in place of a handle in every later revision.
    stated: BTreeMap<scene::Handle, scene::Handle>,
}

impl<E: Engine + Deadlines + Placed> Host<E> {
    fn new(engine: E, plan: &Plan) -> Self {
        let mut identities = scene::Identities::default();
        identities.lists = windowed(plan);
        Self {
            engine,
            placed: E::places,
            owned: E::owned,
            visits: E::visits,
            tabs: (plan.routes.iter().filter(|r| r.tab))
                .map(|r| plan.str(r.name).to_owned())
                .collect(),
            asked: Default::default(),
            answers: BTreeMap::new(),
            alone: scene::Alone::default(),
            scene: Snapshot::default(),
            identities,
            turns: 0,
            names: plan.strings.iter().map(String::from).collect(),
            received: Vec::new(),
            unapplied: None,
            generations: BTreeMap::new(),
            handlers: None,
            issued: Vec::new(),
            laws: scene::Laws::default(),
            breaks: None,
            stated: BTreeMap::new(),
        }
    }
}

/// The sites of a plan's windowed lists, by what admission asks of a site
/// (`exact_core_plan::lists::enabled`, term for term, through the literal reader admission
/// itself uses): a list whose `virtualized` option is the literal `true`. A list that
/// declares the option `false` is eager, and holds no row holder and no gap.
fn windowed(plan: &Plan) -> std::collections::BTreeSet<u32> {
    let enabled = |id| {
        let binding = plan.binding(id);
        binding.kind == exact_plan::BindingKind::Prop
            && binding.id == exact_kernel::PropId::Virtualized as u16
            && exact_core_plan::literal_value(plan, &binding) == Some(exact_plan::Value::Bool(true))
    };
    let list = exact_kernel::NodeType::List as u8;
    let sites = 0..plan.nodes.len() as u32;
    sites
        .filter(|site| {
            let node = plan.node(exact_plan::NodesId(*site));
            node.node_type == list && node.bindings.iter().any(enabled)
        })
        .collect()
}

/// The revision a header names.
fn at(h: &exact_scene::Header) -> scene::At {
    (h.session, h.generation, h.revision)
}

impl<E: Engine + Deadlines> Host<E> {
    /// Ask the engine, as it stands, where every node this host holds or has been shown
    /// comes from in the plan: its answer at the revision `at`.
    fn place(&mut self, at: scene::At) {
        let asked: Vec<u32> = self.asked.iter().copied().collect();
        let answer = scene::Answer {
            places: (self.placed)(&self.engine, &asked),
            owned: (self.owned)(&self.engine, &asked),
        };
        self.answers.insert(at, answer);
    }

    /// Hold the engine's reader, alone, to the answer this host's scene now holds.
    fn read_alone(&mut self) {
        let read = self.identities.alone(&self.scene);
        let revision = format!("revision {}", self.scene.header.revision);
        self.alone.add(&revision, read);
    }

    /// The next revision, as the engine gives it.
    fn take(&mut self) -> Result<Option<exact_scene::Revision>, String> {
        self.take_as(false)
    }

    /// The next revision, which this host will refuse where `refused`.
    fn take_as(&mut self, refused: bool) -> Result<Option<exact_scene::Revision>, String> {
        let mut revision = self.engine.take_revision()?;
        if let Some(revision) = &mut revision {
            // The engine stands where the revision does: what it states now of every node
            // is its answer at this revision, a node it has stopped placing included.
            self.asked.extend(revision.nodes.iter().map(|n| n.node));
            self.place(at(&revision.header));
            scene::Laws::restate(&self.stated, revision);
            if let Some((seed, made @ false)) = &mut self.breaks {
                if let Some((given, stated)) = self.laws.seed_in(*seed, revision, refused) {
                    *made = true;
                    if seed.lasts() {
                        self.stated.insert(given, stated);
                    }
                }
            }
        }
        Ok(revision)
    }

    /// Apply a revision to this host's scene, entirely or not at all. A revision that
    /// breaks a law of a handle is refused before the scene reads it.
    fn apply(&mut self, revision: &exact_scene::Revision) -> Result<(), String> {
        if let Some(law) = self.laws.broken(revision) {
            return Err(format!("handle law: {law}"));
        }
        self.scene.apply(revision)?;
        self.laws.apply(revision);
        // The scene holds this revision, and the places read of it are the engine's
        // answer there and no earlier one.
        let at = at(&revision.header);
        self.answers = self.answers.split_off(&at);
        if let Some(stated) = self.answers.remove(&at) {
            self.identities.state(at, stated);
            self.read_alone();
        }
        let live = |id: &u32| self.scene.item(*id).is_some();
        self.asked.retain(live);
        Ok(())
    }

    fn capability_info(&mut self, cap: &E::Capability) -> CapabilityInfo {
        let mut info = E::info(cap);
        // An engine mints the epoch for its own construction. Compare equality
        // and epoch changes within the construction.
        let next = self.generations.len() as u64 + 1;
        info.generation = *self.generations.entry(info.generation).or_insert(next);
        info
    }

    fn receive(&mut self) -> Result<Option<Verdict>, String> {
        let Some(revision) = self.take()? else {
            return Ok(None);
        };
        if let Err(refusal) = self.apply(&revision) {
            self.unapplied = Some(revision);
            return Err(refusal);
        }
        let h = revision.header;
        self.received.push(h.revision);
        Ok(Some(self.engine.acknowledge(Acknowledgement::new(
            h.session,
            h.revision,
            h.generation,
        ))))
    }

    fn new_turns(&mut self) -> Vec<Turn> {
        let mut turns = self.engine.turns(self.turns);
        self.turns += turns.len() as u64;
        for turn in &mut turns {
            if let Cause::Event(event) = &mut turn.cause {
                normalize_event(event, &self.identities, &self.received);
            }
        }
        turns
    }

    fn effects(&mut self) -> (Vec<Work<CapabilityInfo>>, Vec<Ticket>) {
        let work = self
            .engine
            .take_work()
            .into_iter()
            .map(|work| {
                let capability = self.capability_info(&work.capability);
                self.issued.push((work.target.to_string(), work.capability));
                Work {
                    capability,
                    target: work.target,
                    method: work.method,
                    url: work.url,
                    headers: work.headers,
                    body: work.body,
                    forced: work.forced,
                }
            })
            .collect();
        (work, self.engine.take_cancelled())
    }

    fn send(&mut self, event: Event) -> (Verdict, Verdict) {
        (self.engine.post(event), self.engine.run())
    }

    fn target(&self) -> exact_scene::Target {
        let Some(item) = self.scene.tables().items.into_iter().next() else {
            return exact_scene::Target::default();
        };
        exact_scene::Target::new(
            self.scene.header.revision,
            item.node.node,
            item.node.generation,
        )
    }
}

/// A revision a journal names, as the ordinal of this host's publication that carried it:
/// 0 names none, and one this host never took is `u64::MAX`.
fn ordinal(revision: u64, received: &[u64]) -> u64 {
    match received.iter().position(|r| *r == revision) {
        _ if revision == 0 => 0,
        Some(i) => i as u64 + 1,
        None => u64::MAX,
    }
}

/// The node an event names by its pair, as the pair's own ordinal in both parts: the
/// node the event captured, whichever node holds its id now. A pair no scene showed is
/// the id's last holder at no generation.
fn captured(ids: &scene::Identities, node: u32, generation: u32) -> (u32, u32) {
    match ids.shown(node, generation) {
        0 => (ids.get(node), u32::MAX),
        shown => (shown, shown),
    }
}

fn normalize_event(event: &mut Event, ids: &scene::Identities, received: &[u64]) {
    match event {
        // A bare id names whichever node holds it.
        Event::Press { node } | Event::Text { node, .. } | Event::Scroll { node, .. } => {
            *node = ids.get(*node);
        }
        Event::Observed { record, .. } => {
            (record.node, record.node_generation) =
                captured(ids, record.node, record.node_generation);
            record.revision = ordinal(record.revision, received);
            // Each construction has its own document generation.
            record.generation = 0;
        }
        Event::Shown {
            revision,
            generation,
            input,
        } => {
            *revision = ordinal(*revision, received);
            // The node as the revision showed it, by its handle's ordinal.
            if let Event::Press { node } | Event::Text { node, .. } | Event::Scroll { node, .. } =
                &mut **input
            {
                (*node, *generation) = captured(ids, *node, *generation);
            } else {
                normalize_event(input, ids, received);
            }
        }
        #[cfg(exact_native)]
        Event::Native { target, .. } | Event::Submit { target } => {
            (target.node, target.generation) = captured(ids, target.node, target.generation);
            target.revision = ordinal(target.revision, received);
        }
        Event::Back | Event::Clock { .. } => {}
    }
}

#[derive(Default)]
struct Run {
    geometry: Option<String>,
    /// A difference past the unit and within one unit for each measured text.
    summed: Option<String>,
    other: Option<String>,
    /// Both hosts refused the document at boot, for the same reason.
    refused: bool,
    /// The core's detail of a boot it refused.
    boot: Option<String>,
    /// Every difference at every checkpoint: its step, its kind and its detail.
    every: Vec<(String, &'static str, String)>,
    /// What each host was given at each checkpoint, core then reference: a digest of
    /// its applied scene and of what `Find` resolves.
    given: Vec<[u64; 2]>,
    /// The nodes read at every checkpoint, as `classify::Difference::placed` counts them.
    placed: [usize; 4],
    /// The rows of `engine/core-plan/tests/awaited.tsv` whose named differences this run's
    /// plan may show, each held to its witness (`replies/named.rs`).
    rows: Vec<&'static str>,
    /// The scroll this turn makes, where the two engines' rules answer it unlike.
    scroll: Option<scrolled::Scroll>,
}

/// A digest of everything a host holds of one checkpoint.
fn given(seen: &classify::Observation) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let scene = &seen.scene;
    format!("{:?}{:?}{:?}", scene.properties, scene.geometry, seen.finds).hash(&mut hasher);
    hasher.finish()
}

impl Run {
    /// Every difference past the unit, as `step\tdetail`, in the order recorded.
    fn past_unit(&self) -> Vec<String> {
        (self.every.iter())
            .filter(|(_, kind, _)| !matches!(*kind, "geometry" | "unit hit"))
            .map(|(step, _, detail)| format!("{step}\t{detail}"))
            .collect()
    }

    fn past_detail(&self) -> Option<String> {
        let details = self.past_unit();
        (!details.is_empty()).then(|| details.join(" | "))
    }

    fn difference(&mut self, step: &str, detail: String) {
        self.other
            .get_or_insert_with(|| format!("{step}\t{detail}"));
        self.every.push((step.into(), "other", detail));
    }

    /// What a classified checkpoint found: every difference, and the first of each kind
    /// named as the caller left it. A caller may move a difference to another kind (the
    /// reply matrix refuses a sum it cannot explain), which the slots carry and the list
    /// does not.
    fn found(&mut self, step: &str, found: classify::Difference) {
        for (held, read) in self.placed.iter_mut().zip(found.placed) {
            *held += read;
        }
        let others: Vec<_> = (found.every.iter())
            .filter(|(kind, _)| *kind == "other")
            .map(|(_, detail)| detail.clone())
            .collect();
        if let Some(moved) = found.other.filter(|detail| !others.contains(detail)) {
            self.difference(step, moved);
        }
        for detail in others {
            self.difference(step, detail);
        }
        for (slot, detail) in [
            (&mut self.summed, found.summed),
            (&mut self.geometry, found.geometry),
        ] {
            if let Some(detail) = detail {
                slot.get_or_insert_with(|| format!("{step}\t{detail}"));
            }
        }
        for (kind, detail) in found.every {
            if kind != "other" {
                self.every.push((step.into(), kind, detail));
            }
        }
    }

    fn compare<T: PartialEq + Debug>(&mut self, step: &str, property: &str, core: T, interim: T) {
        if core != interim {
            self.difference(
                step,
                format!("{property}: core {core:?}, interim {interim:?}"),
            );
        }
    }

    fn journal(
        &mut self,
        step: &str,
        mut left: Vec<Turn>,
        right: Vec<Turn>,
        found: &mut classify::Difference,
    ) {
        if let Some(scroll) = self.scroll.take() {
            match scroll.journal(&mut left, &right) {
                Ok(detail) => {
                    self.every
                        .push((step.into(), replies::named::NAMED, detail));
                }
                Err(why) => self.difference(step, why),
            }
        }
        for (a, b) in left.iter_mut().zip(&right) {
            if let (Cause::Event(a), Cause::Event(b)) = (&mut a.cause, &b.cause) {
                classify::scroll_positions(a, b, found);
            }
        }
        self.compare(step, "turn journal", left, right);
    }

    fn checkpoint<A: Engine + Deadlines, B: Engine + Deadlines>(
        &mut self,
        step: &str,
        core: &mut Host<A>,
        interim: &mut Host<B>,
    ) {
        self.checkpoint_projected(step, core, interim, |_| None);
    }

    fn checkpoint_projected<A: Engine + Deadlines, B: Engine + Deadlines>(
        &mut self,
        step: &str,
        core: &mut Host<A>,
        interim: &mut Host<B>,
        project: impl FnOnce(&mut Host<A>) -> Option<Snapshot>,
    ) {
        let receipts = [core.receive(), interim.receive()];
        let published = receipts.each_ref().map(|r| matches!(r, Ok(Some(_))));
        // A bad committed word refuses publication on both readers. Compare the exact
        // diagnosis and every observation of the last accepted scene and the new turn.
        let same_property_refusal = matches!(&receipts, [Err(a), Err(b)] if a == b &&
            (a.starts_with("role `") || a.starts_with("navigationBar `")));
        if !same_property_refusal
            && receipts
                .iter()
                .any(|r| !matches!(r, Ok(None) | Ok(Some(Verdict::Accepted))))
        {
            self.difference(
                step,
                format!(
                    "scene receipts: core {:?}, interim {:?}",
                    receipts[0], receipts[1]
                ),
            );
        }
        let actual = project(core).map(|scene| std::mem::replace(&mut core.scene, scene));
        let a = observe(core, published[0]);
        if let Some(actual) = actual {
            core.scene = actual;
        }
        let b = observe(interim, published[1]);
        self.given.push([given(&a), given(&b)]);
        let mut found = classify::classify(&a, &b);
        self.journal(step, core.new_turns(), interim.new_turns(), &mut found);
        self.found(step, found);
        self.compare(step, "URL", core.engine.url(), interim.engine.url());
        self.compare(
            step,
            "work and cancellations",
            core.effects(),
            interim.effects(),
        );
        self.compare(
            step,
            "deadline",
            core.engine.deadline(),
            interim.engine.deadline(),
        );
        self.compare(
            step,
            "armed deadline",
            core.engine.armed_deadline(),
            interim.engine.armed_deadline(),
        );
        self.compare(
            step,
            "held completions",
            core.engine.completions_held(),
            interim.engine.completions_held(),
        );
    }

    /// The named differences this run holds, each held to its witness.
    fn named(&self) -> usize {
        let kinds = self.every.iter().map(|(_, kind, _)| *kind);
        kinds.filter(|kind| *kind == replies::named::NAMED).count()
    }

    /// Equal, unit, differs, or refused by both at boot. A named difference is one.
    fn class(&self) -> usize {
        match (self.other.as_ref().or(self.summed.as_ref()), &self.geometry) {
            (Some(_), _) => 2,
            _ if self.named() != 0 => 2,
            _ if self.refused => 3,
            (None, Some(_)) => 1,
            (None, None) => 0,
        }
    }
}

/// One host's checkpoint: its scene, every authored string `Find` resolves, and on the
/// first checkpoint what its handlers do on a fresh boot.
fn observe<E: Engine + Deadlines>(host: &mut Host<E>, published: bool) -> classify::Observation {
    let (mut finds, mut misses) = (BTreeMap::new(), BTreeMap::new());
    // A scene the host was given by another way than its own take is placed here, as
    // the engine stands.
    let held = at(&host.scene.header);
    if host.identities.stated_at() != Some(held) {
        host.asked = (host.scene.tables().items.iter())
            .map(|i| i.node.node)
            .collect();
        host.place(held);
        let stated = host.answers.remove(&held).unwrap_or_default();
        host.identities.state(held, stated);
        host.read_alone();
    }
    let mut observation = classify::Observation::read(
        published,
        &host.scene,
        &mut host.identities,
        BTreeMap::new(),
    );
    for name in &host.names {
        match host.engine.sync(Question::Find {
            test_id: name.clone(),
        }) {
            Ok(Answered::Node(Some(node))) => {
                finds.insert(name.clone(), host.identities.found(&host.scene, node));
            }
            other => {
                misses.insert(name.clone(), format!("{other:?}"));
            }
        }
    }
    (observation.finds, observation.misses) = (finds, misses);
    if let Some(handlers) = host.handlers.take() {
        observation.handlers = handlers;
    }
    observation
}

/// What pressing and typing into each node of a fresh boot does, by normalised node.
fn probe<E: Engine + Deadlines>(
    make: impl Fn() -> Option<Host<E>>,
) -> BTreeMap<(u32, &'static str), String> {
    let mut found = BTreeMap::new();
    let boot = || {
        let mut host = make()?;
        host.engine.open("/").ok()?;
        host.receive().ok()?;
        scene::Scene::read(&host.scene, &mut host.identities);
        Some(host)
    };
    let Some(host) = boot() else {
        return found;
    };
    for item in host.scene.tables().items {
        let node = item.node.node;
        let inputs = [
            ("press", Event::Press { node }),
            (
                "text",
                Event::Text {
                    node,
                    text: "probe".into(),
                },
            ),
        ];
        for (input, event) in inputs {
            let Some(mut fresh) = boot() else { continue };
            let verdicts = fresh.send(event);
            let writes = fresh.engine.turns(0).pop().map(|t| t.writes);
            let key = (host.identities.get(node), input);
            found.insert(key, format!("{verdicts:?} {writes:?}"));
        }
    }
    found
}

fn pair(plan: &Plan, selected: bool) -> Result<(Host<CoreEngine>, Host<Interim>), String> {
    let (mut core, mut interim) = hosts(plan, selected)?;
    core.handlers = Some(probe(|| hosts(plan, selected).ok().map(|h| h.0)));
    interim.handlers = Some(probe(|| hosts(plan, selected).ok().map(|h| h.1)));
    Ok((core, interim))
}

/// The reference: the current engine with the publisher a product whose registry selects
/// accessibility is linked with, which reads each node's accessibility state and progress
/// value into its authored row. Its host holds the revisions that publisher gives it and
/// nothing else.
fn reference_host(plan: &Plan) -> Result<Host<Interim>, String> {
    reference_host_at(plan, VIEWPORT)
}

fn reference_host_at(plan: &Plan, viewport: Viewport) -> Result<Host<Interim>, String> {
    reference_measured(plan, viewport, Box::new(Measurer))
}
fn reference_links() -> exact_engine_interim::Linked {
    exact_engine_interim::Linked(
        Links::ALL,
        exact_apple_session::accessibility::ACCESSIBLE_RECEIPTS,
    )
}
fn reference_measured(
    plan: &Plan,
    viewport: Viewport,
    platform: Box<dyn Platform>,
) -> Result<Host<Interim>, String> {
    let links = reference_links();
    let interim = Interim::from_plan(&plan.encode(), 7, platform, viewport, links)
        .map_err(|e| format!("interim constructor: {e}"))?;
    Ok(Host::new(field_policy(interim, plan), plan))
}

/// The current engine with the field policy a native product installs for a plan whose
/// fields take focus, blur or submit.
#[cfg_attr(not(exact_native), allow(unused_mut))]
fn field_policy(mut interim: Interim, plan: &Plan) -> Interim {
    #[cfg(exact_native)]
    {
        use exact_plan::EventKind::{Blur, Focus, Submit};
        let takes = |events: &[exact_plan::EventKind]| {
            plan.handlers.iter().any(|h| events.contains(&h.event))
        };
        if takes(&[Focus, Blur, Submit]) {
            interim.install_field_policy();
        }
        if takes(&[Submit]) {
            interim.install_field_submit();
        }
    }
    #[cfg(not(exact_native))]
    let _ = plan;
    interim
}

fn open(
    run: &mut Run,
    core: &mut Host<impl Engine + Deadlines>,
    interim: &mut Host<impl Engine + Deadlines>,
) {
    let (a, b) = (core.engine.open("/"), interim.engine.open("/"));
    // Refusal diagnostics may contain the engine's own compatible repair advice; the
    // core's detail is kept where only the core refused, so a table can name its fault.
    let detail = a.as_ref().err().map(|e| e.detail.clone());
    let (a, b) = (a.map_err(|e| e.reason), b.map_err(|e| e.reason));
    run.refused = a.is_err() && a == b;
    run.boot.clone_from(&detail);
    run.compare("open", "canonical URL or refusal reason", &a, &b);
    if let (Some(detail), Ok(_)) = (detail, &b) {
        run.other = run
            .other
            .take()
            .map(|d| format!("{d}\tcore detail {detail}"));
    }
    run.checkpoint("open", core, interim);
    for (name, opened, revision) in [
        ("core", a.is_ok(), core.scene.header.revision),
        ("interim", b.is_ok(), interim.scene.header.revision),
    ] {
        if opened && revision == 0 {
            run.difference("open", format!("{name} opened without a first revision"));
        }
    }
}

fn compare_scroll(
    run: &mut Run,
    name: &str,
    a: u32,
    b: u32,
    core: &mut Host<impl Engine + Deadlines>,
    interim: &mut Host<impl Engine + Deadlines>,
) {
    for motion in [ScrollMotion::End, ScrollMotion::Offset(50.)] {
        let event = |node| Event::Scroll {
            node,
            motion,
            position: None,
        };
        let step = format!("{name} {motion:?}");
        // What the two engines' rules say of it, on a plan that may show them unlike.
        let scroll = match run.rows.contains(&scrolled::SCROLL) {
            true => scrolled::Scroll::read((core, a), (interim, b), motion, || {
                [core.scene.clone(), interim.scene.clone()]
            }),
            false => Ok(None),
        };
        let inert = interim.scene.inert(b);
        let verdicts = (core.send(event(a)), interim.send(event(b)));
        match scroll {
            Ok(Some(scroll)) => {
                match scroll.verdicts(verdicts.0, verdicts.1) {
                    Ok(()) => run.scroll = Some(scroll),
                    Err(why) => run.difference(&step, why),
                }
                run.checkpoint(&step, core, interim);
                continue;
            }
            Ok(None) => {}
            Err(why) => run.difference(&step, why),
        }
        run.compare(&step, "scroll verdicts", verdicts.0, verdicts.1);
        // A scroller the current engine's scene holds inert, as under a covered entry,
        // takes no scroll: each engine drops it and neither settles a position.
        let expected = match inert {
            true => (Verdict::Queued, Verdict::Dropped),
            false => (Verdict::Queued, Verdict::Accepted),
        };
        if verdicts.0 != expected {
            run.difference(
                &step,
                format!(
                    "a scroll of a scroller that is inert ({inert}) was answered: core {:?}, interim {:?}",
                    verdicts.0, verdicts.1
                ),
            );
        }
        for (side, turns) in [
            ("core", core.engine.turns(core.turns)),
            ("interim", interim.engine.turns(interim.turns)),
        ] {
            let settled = turns.iter().any(|t| {
                matches!(
                    &t.cause,
                    Cause::Event(Event::Scroll {
                        position: Some(_),
                        ..
                    })
                )
            });
            if settled == inert {
                run.difference(
                    &step,
                    format!("{side} published a settled scroll position: {settled}"),
                );
            }
        }
        run.checkpoint(&step, core, interim);
    }
}
