//! What a host links of the answers the runner gives itself (LLP 1047 D3).

use super::{
    canvas2d,
    collection::{ListEntries, ListFeedbackEntry},
    into_view::SeekDriver,
    reply::ReplyDriver,
    request_links, router, DataSource, RequestEntry, Runner, RunnerError, TransportLinks,
};
use crate::{instance::collection::IntoView, DataError, ListLinks};
use exact_kernel::{
    NodeType::{Canvas, List},
    PropId,
};
use exact_plan::{BindingKind, Opcode, Plan, ResourceSource, Stdlib, StrId, Value};

/// What a host links of the answers the runner gives itself (LLP 1047 D3):
/// each capability's, or `None` when the artifact doesn't link it, so its
/// code is gone. General-purpose hosts and tests boot with [`RunnerLinks::ALL`].
/// The web host passes what its entry registered.
#[derive(Clone, Copy)]
pub struct RunnerLinks {
    /// Sources and mutations enter only through their selected request part.
    pub requests: Option<&'static RequestLinks>,
    /// The musical transport and its sequence declarations.
    pub transport: Option<&'static TransportLinks>,
    /// A GPU surface's published record, as its `exactSurface` resource.
    pub surface_answer: SurfaceAnswer,
    /// The plan's router (LLP 1038), from its route table and shapes.
    pub router: RouterLink,
    /// The list engines (LLP 1047.000 §9): [`crate::instance::LISTS`].
    pub lists: Option<&'static crate::instance::ListLinks>,
    /// Compiled-once component frames (LLP 1191 S4a): [`crate::instance::COMPONENTS`].
    pub components: Option<&'static crate::instance::ComponentLinks>,
    /// Canvas 2D (LLP 1056), with surfaces: [`canvas2d::engine`].
    pub canvas: CanvasLink,
    /// `formatDate` and `formatNumber` (LLP 1054.000.003 D8):
    /// [`crate::formatting`].
    pub format: FormatLink,
    /// `frame` and `measure` (LLP 1051.000 D3/D4): the kernel's answers
    /// natively ([`crate::geometry::KERNEL`]), the page's on the web.
    pub geometry: GeometryLink,
    /// The I/O grant grammar (LLP 1047.001): [`crate::grants::validate`].
    pub grants: crate::grants::GrantsLink,
    /// CSS animations' `@keyframes`, resolved for a node's `animation` list
    /// (LLP 1055 D5): [`crate::bridge::KeyframesTable::resolve`].
    pub keyframes: crate::bridge::KeyframesLink,
    /// `font-weight`, `font-stretch` and `font-variation-settings`
    /// transitions and keyframes (LLP 1019 §13 D10), which the runner
    /// plays: `None` where a browser plays them.
    pub text_axes: super::text_axes::TextAxesLink,
}

/// A registry's links, with interpreter entries for the runner's data source.
pub struct RunnerSelection<D: DataSource> {
    pub(super) links: RunnerLinks,
    pub(super) seek: Option<SeekDriver<D>>,
    pub(super) reply: Option<ReplyDriver<D>>,
    pub(super) request_entry: Option<RequestEntry<D>>,
    pub(super) list_feedback: Option<ListEntries<D>>,
    /// The host's check of each commit's tree, the boot's first included.
    pub(super) tree_check: Option<super::TreeCheck>,
    pub(super) origin_hooks: Option<super::OriginHooks<D>>,
    pub(super) kept_entry: Option<crate::KeptEntry<D>>,
}

impl<D: DataSource> Copy for RunnerSelection<D> {}
impl<D: DataSource> Clone for RunnerSelection<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D: DataSource> From<RunnerLinks> for RunnerSelection<D> {
    #[inline(always)]
    fn from(links: RunnerLinks) -> Self {
        Self::with_reply_driver(links, links.requests, Some(Runner::reply_driver()))
    }
}

impl<D: DataSource> RunnerSelection<D> {
    /// Build the selection with the reply entry installed by the host registry.
    #[inline(always)]
    pub fn with_reply_driver(
        links: RunnerLinks,
        requests: Option<&'static RequestLinks>,
        reply: Option<ReplyDriver<D>>,
    ) -> Self {
        let seek = links.lists.is_some_and(crate::ListLinks::has_seek);
        Self::with_entries(links, requests, reply, seek.then(Runner::seek_driver))
    }

    /// Select request settlement whenever the host supplies the protocol.
    #[inline(always)]
    pub fn with_entries(
        links: RunnerLinks,
        requests: Option<&'static RequestLinks>,
        reply: Option<ReplyDriver<D>>,
        seek: Option<SeekDriver<D>>,
    ) -> Self {
        let requests = requests.map(|protocol| (protocol, RequestEntry::LINKED));
        let lists = links.lists.map(|_| ListFeedbackEntry::LINKED);
        Self::with_registry_entries(links, requests, lists, reply, seek)
    }

    /// Use the typed entries supplied by a product's registry.
    #[doc(hidden)]
    #[inline(always)]
    pub fn with_registry_entries(
        links: RunnerLinks,
        requests: Option<(&'static RequestLinks, RequestEntry<D>)>,
        lists: Option<ListFeedbackEntry<D>>,
        reply: Option<ReplyDriver<D>>,
        seek: Option<SeekDriver<D>>,
    ) -> Self {
        // A registry filled at run time supplies the entry itself: deriving it here from the
        // link would take the feedback transaction's address in every product.
        let lists = links.lists.zip(lists);
        Self::with_link_entries(links, requests, lists, reply, seek)
    }

    #[inline(always)]
    fn with_link_entries(
        mut links: RunnerLinks,
        requests: Option<(&'static RequestLinks, RequestEntry<D>)>,
        lists: Option<(&'static ListLinks, ListFeedbackEntry<D>)>,
        reply: Option<ReplyDriver<D>>,
        seek: Option<SeekDriver<D>>,
    ) -> Self {
        let (protocol, request_entry) = requests.unzip();
        let (list_link, list_feedback) = lists.map(|(link, entry)| (link, entry.0)).unzip();
        links.requests = protocol;
        links.lists = list_link;
        Self {
            links,
            seek,
            reply: protocol.and(reply),
            request_entry,
            list_feedback,
            tree_check: None,
            origin_hooks: None,
            kept_entry: None,
        }
    }

    /// Attach origin collection hooks for a test or origin-backed runner.
    #[doc(hidden)]
    #[inline(always)]
    pub fn with_origin_hooks(self, origin_hooks: Option<super::OriginHooks<D>>) -> Self {
        Self {
            origin_hooks,
            ..self
        }
    }

    /// Attach a declared kept-entry hook for a kept-image runner.
    #[doc(hidden)]
    #[inline(always)]
    pub fn with_kept_entry(self, kept_entry: Option<crate::KeptEntry<D>>) -> Self {
        Self { kept_entry, ..self }
    }

    /// The selection with `check` asked of every commit's tree, from the boot's first, so a
    /// session whose first tree the host refuses does not open.
    #[inline(always)]
    pub fn with_tree_check(self, check: Option<super::TreeCheck>) -> Self {
        Self {
            tree_check: check,
            ..self
        }
    }

    /// Decode a delivered plan with this product's selected components reader.
    /// `runner/` refuses `FRAMES_FORMAT_DIGEST` plans loudly (`LLP 1243.002` §1).
    pub fn decode_plan(&self, bytes: &[u8]) -> Result<Plan, exact_plan::PlanError> {
        let plan = Plan::decode_linked(bytes, self.links.components.map(|link| link.reader))?;
        if plan.uses_frames_format() {
            return Err(exact_plan::PlanError::BadReference {
                table: "component_def_frames",
                row: 0,
                field:
                    "runner does not execute FRAMES_FORMAT_DIGEST; use CoreEngine or --static-web",
            });
        }
        Ok(plan)
    }

    /// Install the registry's router for the admitted plan.
    pub fn with_router(mut self, router: RouterLink, plan: &Plan) -> Result<Self, String> {
        self.links.router = router;
        // Construction boots next, and the boot refuses a plan its request
        // link cannot classify.
        let required = self::origin_or_ordinary!(self.origin_hooks, plan);
        if let Some(source) = required.account.filter(|_| !D::answers_accounts()) {
            let name = plan.str(source);
            return Err(format!(
                "this host cannot answer `{name}`; select a host with account support"
            ));
        }
        required.check(self.links)?;
        Ok(self)
    }
}

/// How the VM reaches the `format` capability's entries, when linked: the
/// entry, its arguments and the plan (whose tables hold each locale's format
/// data) to its value, `None` when they don't fit.
pub type FormatLink = Option<fn(exact_plan::Stdlib, &[Value], &Plan) -> Option<Value>>;

/// How the runner answers geometry reads, when linked (LLP 1051.000 D2).
pub type GeometryLink = Option<&'static crate::geometry::GeometryLinks>;

/// How a runner makes its Canvas 2D engine, when linked.
pub type CanvasLink = Option<fn() -> Box<dyn canvas2d::CanvasEngine>>;

/// How a host builds a plan's router: [`router::routing`], when linked.
pub type RouterLink = Option<fn(&Plan) -> Result<Option<Box<dyn router::Routing>>, RunnerError>>;

/// The runner's answer for a surface resource, when a host links surfaces:
/// [`crate::surface_record::answer`].
pub type SurfaceAnswer =
    Option<fn(&Plan, &exact_kernel::SortedMap<String, String>, usize) -> Result<Value, DataError>>;

/// A selected request implementation and its account resource boundary.
pub struct RequestLinks {
    protocol: request_links::RequestLinks,
    pub(super) resource_sources: fn(&Plan) -> Vec<ResourceSource>,
    /// Whether this link classifies account resources: without it,
    /// [`RunnerLinks::check`] and the boot refuse a plan that needs it.
    classifies: bool,
    /// The cost law's seed: the boot computes the plan's classification
    /// requirement again rather than reading its program's.
    #[cfg(test)]
    recompute: bool,
}

/// The refusal of a plan whose request link classifies no account resource.
const UNCLASSIFIED: &str =
    "missing links: account resource classification; regenerate the product links for this plan";

impl RequestLinks {
    /// The request link with account classification, for hosts that admit
    /// arbitrary plans and for a plan that needs it.
    pub const LINKED: Self = Self {
        protocol: request_links::RequestLinks::LINKED,
        resource_sources: Plan::resource_sources,
        classifies: true,
        #[cfg(test)]
        recompute: false,
    };

    /// The request link without account classification: what `required`
    /// chooses, and a product's request row installs, for a plan that needs
    /// none. The links' check and the boot refuse a plan that needs it, so
    /// the boot's classification is empty and walks nothing.
    pub const ORDINARY: Self = Self {
        protocol: request_links::RequestLinks::LINKED,
        resource_sources: |_| Vec::new(),
        classifies: false,
        #[cfg(test)]
        recompute: false,
    };

    /// [`Self::ORDINARY`] whose boot computes the classification requirement
    /// again at each boot: the seeded excess work the cost law refuses.
    #[cfg(all(test, debug_assertions))]
    pub(super) const RECOMPUTING: Self = Self {
        recompute: true,
        ..Self::ORDINARY
    };

    /// Whether this link classifies account resources: a product selects
    /// its account requests row only for such a link.
    pub fn classifies_accounts(&self) -> bool {
        self.classifies
    }

    #[cfg(test)]
    pub(super) const NO_CLASSIFICATION: Self = Self {
        resource_sources: |_| panic!("a resource-free plan reached classification"),
        ..Self::LINKED
    };

    /// A classifier that loses every dependency edge, for the checks' seeds.
    #[cfg(test)]
    pub(super) const DIRECT_ONLY: Self = Self::seeded(|plan| {
        let mut sources = plan.resource_sources();
        for source in &mut sources {
            if let ResourceSource::AccountDependent { host_owned } = *source {
                *source = if host_owned {
                    ResourceSource::Runner
                } else {
                    ResourceSource::Ordinary
                };
            }
        }
        sources
    });

    /// The linked request link with `resource_sources` in place of the
    /// classifier: a check's seed.
    #[cfg(test)]
    pub(super) const fn seeded(resource_sources: fn(&Plan) -> Vec<ResourceSource>) -> Self {
        Self {
            resource_sources,
            ..Self::LINKED
        }
    }
}

impl std::ops::Deref for RequestLinks {
    type Target = request_links::RequestLinks;

    fn deref(&self) -> &Self::Target {
        &self.protocol
    }
}

impl RunnerLinks {
    /// Every capability.
    pub const ALL: Self = RunnerLinks {
        requests: Some(&RequestLinks::LINKED),
        transport: Some(&TransportLinks::LINKED),
        surface_answer: Some(crate::surface_record::answer),
        router: Some(router::routing),
        lists: Some(&crate::instance::LISTS),
        components: Some(&crate::instance::COMPONENTS),
        canvas: Some(canvas2d::engine),
        format: Some(crate::format::formatting),
        geometry: Some(&crate::geometry::KERNEL),
        grants: Some(crate::grants::validate),
        keyframes: Some(crate::bridge::KeyframesTable::resolve),
        text_axes: Some(exact_motion::Engine::new),
    };

    /// The core alone.
    pub const CORE: Self = RunnerLinks {
        requests: None,
        transport: None,
        surface_answer: None,
        router: None,
        lists: None,
        components: None,
        canvas: None,
        format: None,
        geometry: None,
        grants: None,
        keyframes: None,
        text_axes: None,
    };
}

// Selection and refusal share this roster; admission never takes optional function addresses.
macro_rules! roster {
    ($($field:ident),* $(,)?) => {
        pub(super) struct Required { account: Option<StrId>, seek: bool, $($field: bool),* }
        impl Required {
            fn links(self) -> RunnerLinks {
                let links = RunnerLinks {
                    $($field: if self.$field { RunnerLinks::ALL.$field } else { None }),*
                };
                RunnerLinks {
                    lists: links.lists.map(|all| {
                        if self.seek { all } else { &crate::LISTS_WITHOUT_SEEK }
                    }),
                    ..links
                }
            }
            fn check(self, links: RunnerLinks) -> Result<(), String> {
                let mut missing = vec![];
                $(if self.$field && links.$field.is_none() { missing.push(stringify!($field)); })*
                if self.seek_missing(links) && links.lists.is_some() {
                    missing.push("seek");
                }
                if missing.is_empty() { return Ok(()); }
                Err(format!("missing links: {}; supply these capability links", missing.join(", ")))
            }

            fn seek_missing(&self, links: RunnerLinks) -> bool {
                self.seek && !links.lists.is_some_and(crate::ListLinks::has_seek)
            }
        }
    };
}
roster!(
    requests,
    transport,
    router,
    lists,
    components,
    canvas,
    format,
    geometry,
    keyframes,
    surface_answer,
    grants,
    text_axes
);
impl RunnerLinks {
    /// Select optional links from the same roster that names missing capabilities. A
    /// [`Program`](crate::Program) answers the account classification requirement from its
    /// cache, so selection and every boot of it compute it once.
    pub fn required<P: Classified + ?Sized>(plan: &P) -> Self {
        requirements(plan.plan(), false)
            .links()
            .for_resource_sources(|| plan.needs_account_classification())
    }

    fn for_resource_sources(mut self, needs: impl FnOnce() -> bool) -> Self {
        if self.requests.is_some() && !needs() {
            self.requests = Some(&RequestLinks::ORDINARY);
        }
        self
    }

    /// The boot's check of `program`: its classification requirement is the
    /// program's, computed once for every boot of it.
    pub(super) fn check_data(self, program: &crate::Program) -> Result<(), String> {
        let plan: &Plan = program;
        let required = requirements(plan, false);
        let mut missing = Vec::new();
        if required.requests && self.requests.is_none() {
            missing.push("requests");
        }
        if required.transport && self.transport.is_none() {
            missing.push("transport");
        }
        if required.components && self.components.is_none() {
            missing.push("components");
        }
        if required.seek_missing(self) {
            missing.push("seek");
        }
        if missing.is_empty() {
            self.check_classification(plan, || {
                #[cfg(test)]
                if self.requests.is_some_and(|requests| requests.recompute) {
                    return program.classify_again();
                }
                program.needs_account_classification()
            })
        } else {
            Err(format!(
                "missing links: {}; supply these capability links",
                missing.join(", ")
            ))
        }
    }
    /// Refuse every required capability the host did not link.
    pub fn check<P: Classified + ?Sized>(self, plan: &P) -> Result<(), String> {
        Self::check_frames_refusal(plan.plan())?;
        requirements(plan.plan(), false).check(self)?;
        self.check_classification(plan.plan(), || plan.needs_account_classification())
    }

    /// Refuse a plan whose resources need account classification (`needs`,
    /// asked only of a plan with resources under a link that classifies
    /// none) when the selected request link classifies none.
    fn check_classification(self, plan: &Plan, needs: impl FnOnce() -> bool) -> Result<(), String> {
        match self.requests {
            // As the boot classifies only a plan with resources.
            Some(requests) if !requests.classifies && !plan.resources.is_empty() && needs() => {
                Err(UNCLASSIFIED.into())
            }
            _ => Ok(()),
        }
    }
}
/// A plan, with where its account classification requirement
/// ([`Plan::needs_account_classification`]) comes from: a bare plan computes it at each call, a
/// [`Program`](crate::Program) once for all of its uses.
pub trait Classified {
    /// The plan.
    fn plan(&self) -> &Plan;
    /// Whether the plan's resources need account classification.
    fn needs_account_classification(&self) -> bool;
}

impl Classified for Plan {
    fn plan(&self) -> &Plan {
        self
    }

    fn needs_account_classification(&self) -> bool {
        Plan::needs_account_classification(self)
    }
}

impl Classified for crate::Program {
    fn plan(&self) -> &Plan {
        self
    }

    fn needs_account_classification(&self) -> bool {
        crate::Program::needs_account_classification(self)
    }
}

/// The first account source used by an executable resource or send.
pub fn account_source(p: &Plan) -> Option<&str> {
    p.account_call()
}

/// What `p` requires; with `account`, also the first account source a
/// resource or send names, read in the same pass.
fn requirements(p: &Plan, account_sources: bool) -> Required {
    let node = |kind| p.nodes.iter().any(|n| n.node_type == kind as u8);
    let (mut format, mut geometry, mut seek) = (p.format.is_some(), false, false);
    let mut transport = !p.sequences.is_empty();
    let mut surface_answer = false;
    let mut account = None;
    for row in &p.resources {
        let name = p.str(row.source);
        transport |= name == crate::transport::SOURCE;
        surface_answer |= name == "exactSurface";
        if account_sources && account.is_none() && exact_plan::is_account_source(name) {
            account = Some(row.source);
        }
    }
    p.each_code(&mut |c| {
        for i in crate::vm::instructions(p.code(c)).flatten() {
            if account_sources && account.is_none() && i.op == Opcode::Send {
                let source = StrId(i.args[1] as u32);
                if exact_plan::is_account_source(p.str(source)) {
                    account = Some(source);
                }
            }
            if i.op == Opcode::Command
                && IntoView::is_list_command(p.str(StrId(i.args[0] as u32)), i.args[1] as usize)
            {
                seek = true;
            }
            if i.op != Opcode::Call {
                continue;
            }
            match Stdlib::from_wire(i.args[0] as u8)
                .and_then(|f| crate::stdlib::required_capability(f, p))
            {
                Some("format") => format = true,
                Some("geometry") => geometry = true,
                _ => {}
            }
        }
    });
    let lists = node(List);
    if lists && !seek {
        let mut group = false;
        let mut handle = false;
        for b in p.bindings.iter() {
            if b.kind == BindingKind::Prop {
                group |= b.id == PropId::ReorderGroup as u16;
                handle |= b.id == PropId::ReorderFor as u16;
            }
        }
        seek = group && handle;
    }
    Required {
        account,
        transport,
        requests: !p.sources.is_empty()
            || !p.fetches.is_empty()
            || !p.mutations.is_empty()
            || !p.resources.is_empty(),
        router: p.router.is_some(),
        lists,
        components: !p.component_defs.is_empty()
            || !p.route_params.is_empty()
            || !p.redirects.is_empty()
            || !p.route_guards.is_empty()
            || !p.route_splits.is_empty()
            || !p.route_windows.is_empty(),
        // A seek command in a plan with no list is refused as a missing list, as it was.
        seek: seek && lists,
        canvas: node(Canvas),
        format,
        geometry,
        keyframes: !p.keyframes.is_empty(),
        surface_answer,
        grants: false,
        text_axes: false,
    }
}

// The origin path's reading of a plan: every code unit it runs, a collection plan's write
// arguments too. An ordinary product calls `required`, `check` and `requirements` above,
// unchanged; these are generic, so only a crate that calls them compiles them.
impl RunnerLinks {
    /// Check that `self` carries every link `plan` needs, refusing `FRAMES_FORMAT_DIGEST`
    /// plans loudly (`LLP 1243.002` §1).
    pub fn check_frames_refusal(plan: &Plan) -> Result<(), String> {
        if plan.uses_frames_format() {
            return Err(
                "runner does not execute FRAMES_FORMAT_DIGEST (component_def_frames); use CoreEngine or --static-web"
                    .into(),
            );
        }
        Ok(())
    }

    /// [`Self::required`] over every code unit `units` runs ([`crate::uses::Units`]).
    pub fn required_units(units: &(impl crate::uses::Units + ?Sized)) -> Self {
        requirements_units(units)
            .links()
            .for_resource_sources(|| units.needs_account_classification())
    }

    /// [`Self::check`] over every code unit `units` runs ([`crate::uses::Units`]), by the
    /// same refusal.
    pub fn check_units(self, units: &(impl crate::uses::Units + ?Sized)) -> Result<(), String> {
        requirements_units(units).check(self)?;
        self.check_classification(units.plan(), || units.needs_account_classification())
    }
}

/// [`requirements`] of the plan, and the calls and list commands of each unit it does not
/// name. Seek is a list's alone, as there.
fn requirements_units(units: &(impl crate::uses::Units + ?Sized)) -> Required {
    let p = units.plan();
    let mut required = origin_requirements(p, false);
    units.each_unit(&mut |c| {
        for i in crate::vm::instructions(p.code(c)).flatten() {
            if i.op == Opcode::Command
                && IntoView::is_list_command(p.str(StrId(i.args[0] as u32)), i.args[1] as usize)
            {
                required.seek |= required.lists;
            }
            if i.op != Opcode::Call {
                continue;
            }
            match Stdlib::from_wire(i.args[0] as u8)
                .and_then(|f| crate::stdlib::required_capability(f, p))
            {
                Some("format") => required.format = true,
                Some("geometry") => required.geometry = true,
                _ => {}
            }
        }
    });
    required
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DataSource;
    use exact_kernel::{Kernel, SCHEMA_DIGEST};
    use exact_plan::{builder::PlanBuilder, TypeKind};

    struct Data;
    impl DataSource for Data {
        fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
            Ok(Value::Number(1.))
        }
    }

    #[test]
    fn installing_router_links_refuses_executable_account_sends() {
        let selection = RunnerSelection::<Data>::from(RunnerLinks::ALL);
        for (source, accepted) in [("exactSignIn", false), ("signIn", true)] {
            let plan = contract::compile(&format!(
                "shape Result\n  ok: bool\ncomponent App\n  mutation attempt as shape Result queue\n  action go\n    send attempt = {source}()\n  view\n    button \"exactSignIn\" press=go\n"
            ))
            .unwrap();
            let result = selection.with_router(None, &plan);
            assert_eq!(result.is_ok(), accepted);
            if let Err(message) = result {
                assert!(message.contains("`exactSignIn`"), "{message}");
            }
        }
    }

    #[test]
    fn compiled_row_commands_and_grouped_handles_select_the_seek_driver() {
        for (command, group, row, seek) in [
            ("", "", "text log", false),
            ("    scrollIntoView(\"top\")\n", "", "text log", false),
            (
                "    scrollIntoView(\"feed\", \"80\")\n",
                "",
                "text log",
                true,
            ),
            ("", " reorderGroup=\"board\"", "text log", false),
            (
                "",
                "",
                "column reorderFor=\"feed\"\n            text log",
                false,
            ),
            (
                "",
                " reorderGroup=\"board\"",
                "column reorderFor=\"feed\"\n            text log",
                true,
            ),
        ] {
            let plan = contract::compile(&format!(
                r#"component App
  state log = ""
  action go
    log = "scrollIntoView"
{command}  action dropRow(item: string, before: option<string>)
    log = item
  view
    column id="top"
      button "Go" press=go
      list id="feed" virtualized=true height=80 reorderdrop=dropRow{group}
        for i in range(81) key=`${{i}}`
          {row}
"#
            ))
            .unwrap();
            let selected = RunnerLinks::required(&plan);
            assert_eq!(
                selected.lists.unwrap().has_seek(),
                seek,
                "{command}{group}{row}"
            );
            let unselected = RunnerLinks {
                lists: Some(&crate::LISTS_WITHOUT_SEEK),
                ..selected
            };
            assert_eq!(
                unselected.check(&plan).is_err(),
                seek,
                "{command}{group}{row}"
            );
        }
    }

    #[test]
    fn selected_data_links_are_required_at_boot() {
        let boot = |plan: Plan, links| {
            super::super::Runner::boot_with_delivery_linked(
                links,
                plan,
                Data,
                Kernel::with_monospace(),
                None,
                Vec::new(),
                Default::default(),
                Default::default(),
                "/",
            )
        };
        let builder_plan = |kind| {
            let mut b = PlanBuilder::new(SCHEMA_DIGEST, 1);
            let number = b.primitive(TypeKind::Number);
            match kind {
                "source" => {
                    b.source("read", &[], number);
                }
                "fetch" => {
                    let source = b.source("read", &[], number);
                    b.fetch(
                        source,
                        "GET",
                        "https://example.test/read",
                        "",
                        &[],
                        &[],
                        "",
                        "",
                        "",
                    );
                }
                "module" => {
                    let source = b.source("read", &[], number);
                    b.module(
                        source,
                        ("fixture", "@fixture/read"),
                        "read",
                        false,
                        true,
                        "",
                        "",
                        "{}",
                    );
                }
                "mutation" => {
                    let option = b.option(number);
                    let none = b.constant(&Value::NONE);
                    let slot = b.slot("send", option, none);
                    b.mutation("send", slot, number);
                }
                _ => unreachable!(),
            }
            b.node(
                exact_kernel::NodeType::View as u8,
                None,
                None,
                0,
                &[],
                &[],
                None,
            );
            b.finish().unwrap()
        };
        let component = |declaration: &str| {
            contract::compile(&format!(
                "shape Transport\n  state: string\ncomponent App\n{declaration}  view\n    text \"App\"\n"
            ))
            .unwrap()
        };
        for (kind, plan, requests, transport) in [
            ("source", builder_plan("source"), true, false),
            ("fetch", builder_plan("fetch"), true, false),
            ("module", builder_plan("module"), true, false),
            ("mutation", builder_plan("mutation"), true, false),
            (
                "resource",
                component("  resource item = read() as shape number else empty()\n"),
                true,
                false,
            ),
            (
                "sequence",
                component("  sequence music when false\n    play([], bpm=120)\n"),
                false,
                true,
            ),
            (
                "transport resource",
                component("  resource sound = exactTransport() as shape Transport\n"),
                true,
                true,
            ),
            ("plain", component(""), false, false),
        ] {
            let selected = RunnerLinks::required(&plan);
            assert_eq!(selected.requests.is_some(), requests, "{kind}");
            assert_eq!(selected.transport.is_some(), transport, "{kind}");
            assert!(boot(plan.clone(), selected).is_ok(), "{kind}");
            for (link, missing) in [
                (
                    "requests",
                    RunnerLinks {
                        requests: None,
                        ..selected
                    },
                ),
                (
                    "transport",
                    RunnerLinks {
                        transport: None,
                        ..selected
                    },
                ),
            ] {
                if (link == "requests" && !requests) || (link == "transport" && !transport) {
                    continue;
                }
                let error = boot(plan.clone(), missing).err().expect(kind);
                assert!(
                    matches!(&error, RunnerError::Data { error: DataError::Unavailable(message), .. }
                        if message.contains(&format!("missing links: {link};"))),
                    "{kind}: {error:?}"
                );
            }
        }
    }
}

pub(crate) fn check_roots(
    plan: &Plan,
    components: Option<&'static crate::instance::ComponentLinks>,
) -> Result<(), super::RunnerError> {
    let is_root = |p: Option<_>, a: Option<_>| p.is_none() && a.is_none();
    let rr = components.map_or_else(
        || {
            plan.regions
                .iter()
                .filter(|r| is_root(r.parent, r.arm))
                .count()
        },
        |link| (link.root_regions)(plan),
    );
    let roots = plan
        .nodes
        .iter()
        .filter(|n| is_root(n.parent, n.arm))
        .count()
        + rr;
    if roots != 1 {
        Err(super::RunnerError::NotOneRoot(roots))
    } else if rr > 0 {
        Err(super::RunnerError::RootRegion)
    } else {
        Ok(())
    }
}

// A module of its own: an impl here would renumber the derived ones above.
mod selection;

// The cost law reads development-only counters.
#[cfg(all(test, debug_assertions))]
#[path = "links_classification_tests.rs"]
mod classification_tests;

// The origin path's reading at boot and at router installation. Kept at the end of the file,
// so no line an ordinary product links moves, and with no impl, which would renumber the
// impls above.

/// `$links.check_data($program)` for an ordinary source `$D`, and an origin source's own check
/// through its hooks ([`check_origin`]). An expression, not a function, so the
/// runner over an ordinary source instantiates nothing it did not before.
macro_rules! checked {
    ($origin_hooks:expr, $links:expr, $program:expr) => {
        match $origin_hooks {
            Some(hooks) => (hooks.check_boot)($links, $program),
            None => $links.check_data($program),
        }
    };
}
pub(super) use checked;

/// `requirements($plan, true)` for an ordinary source, and `origin_requirements($plan, true)`
/// through its hooks ([`origin_router_requirements`]) for an origin source.
macro_rules! origin_or_ordinary {
    ($origin_hooks:expr, $plan:expr) => {
        match $origin_hooks {
            Some(hooks) => (hooks.router_requirements)($plan),
            None => requirements($plan, true),
        }
    };
}
use origin_or_ordinary;

/// An origin source's router requirements: [`origin_requirements`] with account-source scanning.
pub(super) fn origin_router_requirements<D: crate::DataSource>(plan: &Plan) -> Required {
    origin_requirements(plan, true)
}

/// An origin source's boot check of `links`, by the reading its selection used: it checks
/// the data links and account classification, and a resource the runner answers itself asks
/// for no request part. Generic, so only an origin source's crate compiles it.
pub(super) fn check_origin<D: crate::DataSource>(
    links: RunnerLinks,
    program: &crate::Program,
) -> Result<(), String> {
    let plan: &Plan = program;
    let required = requirements(plan, false);
    let missing = [
        (asks_a_source(plan) && links.requests.is_none(), "requests"),
        (required.transport && links.transport.is_none(), "transport"),
        (
            required.components && links.components.is_none(),
            "components",
        ),
        (required.seek_missing(links), "seek"),
    ];
    let missing: Vec<&str> = (missing.iter())
        .filter_map(|&(missing, link)| missing.then_some(link))
        .collect();
    if missing.is_empty() {
        return links.check_classification(plan, || {
            #[cfg(test)]
            if links.requests.is_some_and(|requests| requests.recompute) {
                return program.classify_again();
            }
            program.needs_account_classification()
        });
    }
    Err(format!(
        "missing links: {}; supply these capability links",
        missing.join(", ")
    ))
}

/// [`requirements`] by the origin path's reading of requests ([`asks_a_source`]).
#[inline(always)]
fn origin_requirements(p: &Plan, account_sources: bool) -> Required {
    let mut required = requirements(p, account_sources);
    required.requests = asks_a_source(p);
    required
}

/// Whether `p` asks anything the request part answers: a fetch or mutation, or a source or
/// resource the runner does not answer itself. `exactTime()` is the runner's clock, answered
/// now, so a plan that reads only it links no request part. The origin path reads requests
/// so; an ordinary product's [`requirements`] is unchanged.
#[inline(always)]
fn asks_a_source(p: &Plan) -> bool {
    let answered = |name| p.str(name) == crate::time::SOURCE;
    !p.fetches.is_empty()
        || !p.mutations.is_empty()
        || p.sources.iter().any(|source| !answered(source.name))
        || (p.resources.iter()).any(|resource| !answered(resource.source))
}

#[cfg(test)]
mod origin_reading_tests {
    use super::*;

    /// The origin path's reading selects no request part for a plan whose only resource is
    /// the runner's clock, and one for any other resource. The ordinary reading, unchanged,
    /// is the seed: it selects one for the clock alone.
    #[test]
    fn the_origin_reading_links_no_request_part_for_the_runner_clock_alone() {
        let component = |declaration: &str| {
            contract::compile(&format!(
                "shape Clock\n  epochAtZero: number\ncomponent App\n{declaration}  view\n    text \"App\"\n"
            ))
            .unwrap()
        };
        let clock = component("  resource wall = exactTime() as shape Clock\n");
        assert!(RunnerLinks::required_units(&clock).requests.is_none());
        assert!(RunnerLinks::required_units(&clock)
            .check_units(&clock)
            .is_ok());
        assert!(RunnerLinks::required(&clock).requests.is_some());
        let asked = component(
            "  resource wall = exactTime() as shape Clock\n  resource item = read() as shape number else empty()\n",
        );
        let selected = RunnerLinks::required_units(&asked);
        assert!(selected.requests.is_some());
        let unlinked = RunnerLinks {
            requests: None,
            ..selected
        };
        assert!(unlinked
            .check_units(&asked)
            .is_err_and(|error| error.contains("missing links: requests;")));
    }
}
