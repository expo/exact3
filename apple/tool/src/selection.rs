use crate::{tool_command, Result};
use exact_engine_origin::{notebook_write_stamps, ClockEntries, CollectionLinks};
use exact_plan::collection::{Admission, CollectionPlan};
include!("../../link_table.rs");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RequestFlag(pub(crate) bool);
impl RequestFlag {
    pub(crate) fn classifies_accounts(self) -> bool {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ListFlag(pub(crate) bool);
impl ListFlag {
    pub(crate) fn has_seek(self) -> bool {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RequiredLinks {
    pub(crate) requests: Option<RequestFlag>,
    pub(crate) transport: Option<()>,
    pub(crate) router: Option<()>,
    pub(crate) lists: Option<ListFlag>,
    pub(crate) canvas: Option<()>,
    pub(crate) format: Option<()>,
    pub(crate) geometry: Option<()>,
    pub(crate) surface_answer: Option<()>,
    pub(crate) keyframes: Option<()>,
    pub(crate) components: Option<()>,
}

pub(crate) fn app_sources(bytes: &[u8]) -> Result<Vec<String>> {
    let plan = exact_plan::Plan::decode(bytes).map_err(|e| e.to_string())?;
    Ok(exact_core_plan::app_sources(&plan))
}

pub fn required_inputs(plan: &exact_plan::Plan) -> bool {
    !plan.timers.is_empty()
        || plan.nodes.iter().any(|node| {
            matches!(
                exact_schema::NodeType::from_wire(node.node_type),
                Some(exact_schema::NodeType::List | exact_schema::NodeType::ScrollView)
            )
        })
}

pub(crate) fn required_links(bytes: &[u8]) -> Result<RequiredLinks> {
    let plan = exact_plan::Plan::decode(bytes).map_err(|e| e.to_string())?;
    Ok(required_plan_links(&plan))
}

pub(crate) fn required_plan_links(plan: &exact_plan::Plan) -> RequiredLinks {
    scan_required_links(
        plan,
        false,
        || plan.needs_account_classification(),
        |f| plan.each_code(f),
    )
}

pub(crate) fn required_collection_links(opened: &CollectionPlan) -> RequiredLinks {
    let plan = opened.plan();
    scan_required_links(
        plan,
        true,
        || opened.needs_account_classification(),
        |f| {
            plan.each_code(f);
            for site in &opened.declaration().sites {
                f(site.argument);
            }
        },
    )
}

fn scan_required_links(
    plan: &exact_plan::Plan,
    origin: bool,
    needs_account: impl FnOnce() -> bool,
    each_unit: impl FnOnce(&mut dyn FnMut(exact_plan::Code)),
) -> RequiredLinks {
    use exact_plan::{bytes::Reader, BindingKind, Opcode, Operand, Stdlib, StrId};
    use exact_schema::{NodeType, PropId};

    let node = |kind: NodeType| plan.nodes.iter().any(|n| n.node_type == kind as u8);
    let mut format = plan.format.is_some();
    let mut geometry = false;
    let mut seek = false;
    let mut transport = !plan.sequences.is_empty();
    let mut surface_answer = false;
    for row in &plan.resources {
        let name = plan.str(row.source);
        transport |= name == "exactTransport";
        surface_answer |= name == "exactSurface";
    }
    each_unit(&mut |code| {
        let (bytes, _) = plan.read_code(plan.code(code));
        let mut reader = Reader::new(bytes);
        while !reader.is_empty() {
            let Some(op) = reader.u8().ok().and_then(Opcode::from_wire) else {
                break;
            };
            let mut args = [0u64; 3];
            let mut ok = true;
            for (arg, operand) in args.iter_mut().zip(op.operands()) {
                let parsed = match operand {
                    Operand::U8 | Operand::Enum(_) => reader.u8().map(u64::from),
                    Operand::U16 => reader.u16().map(u64::from),
                    Operand::U32 | Operand::Idx(_) | Operand::Str => reader.u32().map(u64::from),
                    Operand::F64 => reader.f64().map(f64::to_bits),
                };
                match parsed {
                    Ok(value) => *arg = value,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                break;
            }
            match op {
                Opcode::Command => {
                    let name = plan.str(StrId(args[0] as u32));
                    if name == "scrollIntoView" && args[1] == 7 {
                        seek = true;
                    }
                }
                Opcode::Call => {
                    if let Some(f) = Stdlib::from_wire(args[0] as u8) {
                        match f {
                            Stdlib::FormatTime if plan.format.is_none() => {}
                            Stdlib::FormatTime
                            | Stdlib::FormatDate
                            | Stdlib::FormatNumber
                            | Stdlib::ToFixed
                            | Stdlib::FormatDecimal
                            | Stdlib::FormatDay => format = true,
                            Stdlib::Frame
                            | Stdlib::Measure
                            | Stdlib::RangeFrame
                            | Stdlib::ElementFromPoint
                            | Stdlib::ElementsFromPoint
                            | Stdlib::QuerySelectorAll => geometry = true,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    });
    let lists = node(NodeType::List);
    if lists && !seek {
        let (mut group, mut handle) = (false, false);
        for binding in plan.bindings.iter() {
            if binding.kind == BindingKind::Prop {
                group |= binding.id == PropId::ReorderGroup as u16;
                handle |= binding.id == PropId::ReorderFor as u16;
            }
        }
        seek = group && handle;
    }
    let requests = if origin {
        let answered = |name| plan.str(name) == "exactTime";
        !plan.fetches.is_empty()
            || !plan.mutations.is_empty()
            || plan.sources.iter().any(|source| !answered(source.name))
            || plan
                .resources
                .iter()
                .any(|resource| !answered(resource.source))
    } else {
        !plan.sources.is_empty()
            || !plan.fetches.is_empty()
            || !plan.mutations.is_empty()
            || !plan.resources.is_empty()
    };
    let components = !plan.component_defs.is_empty()
        || !plan.route_params.is_empty()
        || !plan.redirects.is_empty()
        || !plan.route_guards.is_empty()
        || !plan.route_splits.is_empty()
        || !plan.route_windows.is_empty();
    RequiredLinks {
        requests: requests.then(|| RequestFlag(needs_account())),
        transport: transport.then_some(()),
        router: plan.router.is_some().then_some(()),
        lists: lists.then_some(ListFlag(seek && lists)),
        canvas: node(NodeType::Canvas).then_some(()),
        format: format.then_some(()),
        geometry: geometry.then_some(()),
        surface_answer: surface_answer.then_some(()),
        keyframes: (!plan.keyframes.is_empty()).then_some(()),
        components: components.then_some(()),
    }
}
macro_rules! presenter {
    (core) => {
        true
    };
    (request) => {
        false
    };
}
macro_rules! names {
    ($($name:ident => $field:ident [$catalogue:ident $($selection:tt)*]),*) => {
        const NAMES: &[&str] = &[$(stringify!($name)),*];
        const PRESENTERS: &[bool] = &[$(presenter!($catalogue)),*];
    };
}
apple_links!(names);

pub(crate) struct CanvasSelection {
    pub drawers: Vec<String>,
    pub has_undrawn: bool,
    pub refusals: Vec<(usize, String)>,
    pub single_refusal: Option<String>,
}

/// Select drawer admission without consulting or building the app data crate.
pub(crate) fn app_drawers_requested(
    plan: &exact_plan::Plan,
    app: &std::path::Path,
    compile_only: bool,
) -> bool {
    !compile_only
        && app.join("data/Cargo.toml").is_file()
        && plan
            .nodes
            .iter()
            .any(|node| node.node_type == exact_schema::NodeType::Canvas as u8)
}

pub(crate) fn app_canvas(
    plan: &exact_plan::Plan,
    app: &std::path::Path,
    compile_only: bool,
) -> Result<Vec<String>> {
    if !app_drawers_requested(plan, app, compile_only) {
        return Ok(Vec::new());
    }
    canvas(plan, app)
}

pub(crate) fn canvas(plan: &exact_plan::Plan, app: &std::path::Path) -> Result<Vec<String>> {
    let selected = canvas_selection(plan, app, false)?;
    if selected.refusals.is_empty() {
        Ok(selected.drawers)
    } else if selected.refusals.len() == 1 && selected.single_refusal.is_some() {
        Err(selected.single_refusal.unwrap().into())
    } else {
        Err(selected
            .refusals
            .into_iter()
            .map(|(_, message)| message)
            .collect::<Vec<_>>()
            .join("\n")
            .into())
    }
}

pub(crate) fn resident_canvas(
    plan: &exact_plan::Plan,
    app: &std::path::Path,
) -> Result<CanvasSelection> {
    canvas_selection(plan, app, true)
}

pub(crate) fn drawing_worker(app: &std::path::Path) -> Result<std::path::PathBuf> {
    crate::raise_open_file_limit();
    let Some(target) = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET") else {
        return Ok(exact_engine_carrier::built_drawing(app)?);
    };
    let worker = stage_drawing_worker(app, std::path::Path::new(&target))?;
    Ok(exact_engine_carrier::built_drawing(&worker)?)
}

fn stage_drawing_worker(
    app: &std::path::Path,
    target: &std::path::Path,
) -> Result<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::symlink};

    let app = app.canonicalize().map_err(|error| error.to_string())?;
    let data = app
        .join("data")
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let key = Sha256::new()
        .chain_update(app.as_os_str().as_encoded_bytes())
        .chain_update([0])
        .chain_update(data.as_os_str().as_encoded_bytes())
        .finalize();
    let worker = target.join("canvas-workers").join(format!("{key:x}"));
    fs::create_dir_all(&worker).map_err(|error| error.to_string())?;
    let linked_data = worker.join("data");
    if let Err(error) = symlink(&data, &linked_data) {
        if error.kind() != std::io::ErrorKind::AlreadyExists
            || fs::read_link(&linked_data).as_ref().ok() != Some(&data)
        {
            return Err(format!(
                "link Canvas worker data at {}: {error}",
                linked_data.display()
            )
            .into());
        }
    }
    Ok(worker)
}

/// A Canvas surface is 2D when the app data source registers its name.
fn canvas_selection(
    plan: &exact_plan::Plan,
    app: &std::path::Path,
    resident: bool,
) -> Result<CanvasSelection> {
    let mut names = std::collections::BTreeSet::new();
    let mut surfaces = Vec::new();
    let mut refusals = Vec::new();
    for (site, node) in plan.nodes.iter().enumerate() {
        if node.node_type != exact_schema::NodeType::Canvas as u8 {
            continue;
        }
        let Some(surface) = node.surface else {
            refusals.push((site, format!("UIKit cannot present Canvas without a surface on plan node {site}; name a registered drawer")));
            continue;
        };
        let surface = plan.surface(surface);
        let name = plan.str(surface.name);
        if !resident {
            if let Err(error) = check_canvas_colour(plan, node, site, name) {
                refusals.push((site, error.to_string()));
            }
        }
        surfaces.push((site, node, name, surface.args.len as usize));
        names.insert(name);
    }
    if names.is_empty() || (!resident && !refusals.is_empty()) {
        return Ok(CanvasSelection {
            drawers: Vec::new(),
            has_undrawn: false,
            refusals,
            single_refusal: None,
        });
    }
    let roster = (|| -> Result<Vec<(String, usize)>> {
        if !app.join("data/Cargo.toml").is_file() {
            return Err("no data/Cargo.toml crate in app directory".into());
        }
        let worker = drawing_worker(app)?;
        let output = tool_command(worker)
            .current_dir(app)
            .arg("--drawers")
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
        }
        serde_json::from_slice(&output.stdout).map_err(|error| {
            format!("the data module supplied an invalid drawer roster: {error}").into()
        })
    })();
    let drawers = match roster {
        Ok(drawers) => drawers,
        Err(error) => {
            let single_refusal = Some(format!("UIKit cannot present Canvas {names:?}: {error}"));
            refusals.extend(surfaces.into_iter().map(|(site, _, name, _)| {
                (
                    site,
                    format!(
                        "UIKit cannot present Canvas surface `{name}` on plan node {site}: {error}"
                    ),
                )
            }));
            return Ok(CanvasSelection {
                drawers: Vec::new(),
                has_undrawn: false,
                refusals,
                single_refusal,
            });
        }
    };
    let drawers: std::collections::BTreeMap<_, _> = drawers
        .iter()
        .map(|(name, arity)| (name.as_str(), *arity))
        .collect();
    let selected: Vec<_> = names
        .iter()
        .filter(|name| drawers.contains_key(**name))
        .map(|name| (*name).to_owned())
        .collect();
    let has_undrawn = names.iter().any(|name| !drawers.contains_key(name));
    for &(site, _, name, bound) in &surfaces {
        if let Some(&declared) = drawers.get(name).filter(|&&declared| declared != bound) {
            refusals.push((site, format!("UIKit cannot present Canvas plan node {site} (surface `{name}`). Bound argument count is {bound}. The drawer declares {declared}.")));
        }
    }
    let scene = scene_table();
    let fallback = scene["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Canvas")
        .and_then(|row| row["uikit_gpu_children_only"]["diagnostic"].as_str());
    let mut single_refusal = None;
    if has_undrawn && (!resident || selected.is_empty() || fallback.is_none()) {
        let missing: Vec<_> = names
            .iter()
            .filter(|name| !drawers.contains_key(**name))
            .collect();
        single_refusal = Some(format!(
            "UIKit cannot present Canvas surfaces {missing:?}; register each drawer in canvas_surfaces"
        ));
        for (site, _, name, _) in &surfaces {
            if !drawers.contains_key(name) {
                refusals.push((*site, format!("UIKit cannot present Canvas surfaces [\"{name}\"] on plan node {site}; register the drawer in canvas_surfaces")));
            }
        }
    }
    if resident {
        for (site, node, name, _) in surfaces
            .iter()
            .copied()
            .filter(|(_, _, name, _)| drawers.contains_key(name))
        {
            if let Err(error) = check_canvas_colour(plan, node, site, name) {
                refusals.push((site, error.to_string()));
            }
        }
        if let Some(diagnostic) = fallback.filter(|_| !selected.is_empty()) {
            for (site, _, name, _) in surfaces
                .into_iter()
                .filter(|(_, _, name, _)| !drawers.contains_key(name))
            {
                eprintln!("UIKit plan node {site}, GPU surface `{name}`: {diagnostic}");
            }
        }
    }
    Ok(CanvasSelection {
        drawers: selected,
        has_undrawn,
        refusals,
        single_refusal,
    })
}

fn check_canvas_colour(
    plan: &exact_plan::Plan,
    node: exact_plan::NodesRow,
    site: usize,
    name: &str,
) -> Result<()> {
    if let Some(binding) = node
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|binding| {
            binding.kind == exact_plan::BindingKind::Prop
                && binding.id == exact_schema::PropId::ColorSpace as u16
        })
    {
        let colour = literal_string(plan, binding.expr).unwrap_or("computed");
        if colour != "srgb" {
            return Err(format!("UIKit cannot present Canvas plan node {site} (surface `{name}`): color-space `{colour}`; use `srgb`").into());
        }
    }
    Ok(())
}

fn literal_string(plan: &exact_plan::Plan, expr: exact_plan::Code) -> Option<&str> {
    use exact_plan::{Opcode, StrId};
    let [op, index @ .., ret] = plan.read_code(plan.code(expr)).0 else {
        return None;
    };
    if *op != Opcode::Str as u8 || *ret != Opcode::Return as u8 {
        return None;
    }
    Some(plan.str(StrId(u32::from_le_bytes(index.try_into().ok()?))))
}

pub fn swift(bytes: &[u8]) -> Result<(String, String)> {
    swift_registry(bytes).map(|(registry, _)| registry)
}

pub(crate) fn swift_registry(bytes: &[u8]) -> Result<((String, String), bool)> {
    let plan = exact_plan::Plan::decode(bytes).map_err(|e| e.to_string())?;
    let required = required_plan_links(&plan);
    registry(&plan, &required, Registry::Ordinary)
}

pub(crate) fn swift_origin_registry(envelope: &[u8]) -> Result<((String, String), bool)> {
    let opened =
        CollectionPlan::decode_with_account(envelope, Admission::Open, CollectionPlan::decode)
            .map_err(|e| e.to_string())?;
    let required = required_collection_links(&opened);
    let collection = OriginCollection::for_plan(&opened);
    let clock = ClockEntries::for_plan(&opened).bits();
    let account = opened.account_partition().is_some();
    let plan = opened.plan();
    let ((mut header, mut swift), router) = registry(
        plan,
        &required,
        Registry::Origin {
            collection,
            clock,
            account,
        },
    )?;
    let open = origin_open(&opened);
    if open != "exact_origin_view_open" {
        header += &format!("bool {open}(void *, const uint8_t *, size_t);\n");
    }
    swift += &format!("let exact_session_open = {open}\n");
    Ok(((header, swift), router))
}

pub(crate) fn origin_open(opened: &CollectionPlan) -> &'static str {
    opener(ClockEntries::for_plan(opened))
}

/// The opener that boots with the clock reads `entries` names.
pub(crate) fn opener(entries: ClockEntries) -> &'static str {
    match (entries.wall, entries.elapsed) {
        (true, true) => "exact_origin_view_open_clocked",
        (true, false) => "exact_origin_view_open_wall",
        (false, true) => "exact_origin_view_open_monotonic",
        (false, false) => "exact_origin_view_open",
    }
}

/// The collection entries an origin product's archive compiles, decided from the plan by
/// the rule every host's selection follows ([`CollectionLinks::for_plan`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OriginCollection {
    /// Ascending primary key: the flat reader and entries.
    Flat,
    /// A declared order: the projected fold, window checks and store entries.
    Projected,
    /// The projected entries and Notebook's selected write entry.
    Notebook,
}

impl OriginCollection {
    /// The selection for an admitted envelope, checked against its declaration.
    pub(crate) fn for_envelope(envelope: &[u8]) -> Result<Self> {
        let opened =
            CollectionPlan::decode_with_account(envelope, Admission::Open, CollectionPlan::decode)
                .map_err(|e| e.to_string())?;
        Self::for_plan(&opened).check(opened)
    }

    fn for_plan(opened: &CollectionPlan) -> Self {
        if notebook_write_stamps(opened) {
            Self::Notebook
        } else if opened.declaration().projected_order().is_some() {
            Self::Projected
        } else {
            Self::Flat
        }
    }

    /// The generated registry calls the constructor exported only by its archive.
    pub(crate) fn constructor(self) -> &'static str {
        match self {
            Self::Flat => "exact_origin_links_create_flat",
            Self::Projected => "exact_origin_links_create_projected",
            Self::Notebook => "exact_origin_links_create_notebook",
        }
    }

    /// Refuse, by the collection's name, a plan whose declaration these entries do not carry.
    pub(crate) fn check(self, opened: CollectionPlan) -> Result<Self> {
        let links = match self {
            Self::Flat => CollectionLinks::FLAT,
            Self::Projected => CollectionLinks::FLAT.with_projected_order(),
            Self::Notebook => CollectionLinks::NOTEBOOK,
        };
        links.select(opened).map_err(|reason| {
            format!("{reason}; an Apple origin product carries the flat or the projected entries")
        })?;
        Ok(self)
    }

    /// The origin archive's Cargo features for this selection.
    pub(crate) fn features(self) -> &'static [&'static str] {
        match self {
            Self::Flat => &[],
            Self::Projected => &["--features", "projected-order"],
            Self::Notebook => &["--features", "notebook-write-stamps"],
        }
    }
}

#[derive(Clone, Copy)]
enum Registry {
    Ordinary,
    /// An origin's collection entries, the clock entries its product binds, and account scope.
    Origin {
        collection: OriginCollection,
        clock: u8,
        account: bool,
    },
}

fn registry(
    plan: &exact_plan::Plan,
    required: &RequiredLinks,
    registry: Registry,
) -> Result<((String, String), bool)> {
    let selected = required_rows(required);
    Ok((
        emit_registry(&selected, accessibility(plan), registry)?,
        required.router.is_some(),
    ))
}
fn required_rows(required: &RequiredLinks) -> Vec<&'static str> {
    macro_rules! select {
        ($($name:ident => $field:ident [$($selection:tt)*]),*) => {
            [$(apple_links!(@required required, $field [$($selection)*]).then_some(stringify!($name))),*]
        };
    }
    apple_links!(select).into_iter().flatten().collect()
}
#[cfg(test)]
fn emit(selected: &[&str], accessible: bool) -> Result<(String, String)> {
    emit_registry(selected, accessible, Registry::Ordinary)
}
fn emit_registry(
    selected: &[&str],
    accessible: bool,
    registry: Registry,
) -> Result<(String, String)> {
    let (mut header, mut swift) = match registry {
        Registry::Ordinary => (
            "void *exact_links_create(void);\nvoid *exact_links_create_deferred(void);\n".to_owned(),
            "import UIKit\nfunc appLinks(_ openAtCreation: Bool = true) -> UnsafeMutableRawPointer {\n    let links = (openAtCreation ? exact_links_create() : exact_links_create_deferred())!\n".to_owned(),
        ),
        Registry::Origin {
            collection, clock, ..
        } => {
            let create = collection.constructor();
            (
                format!("void *{create}(uint8_t);\n"),
                format!("import UIKit\n@_cdecl(\"exact_apple_origin_product_links\")\nfunc appOriginLinks() -> UnsafeMutableRawPointer {{\n    let links = {create}({clock})!\n"),
            )
        }
    };
    if let Registry::Origin {
        collection,
        account,
        ..
    } = registry
    {
        let projected = collection == OriginCollection::Projected;
        for (used, name) in [
            (projected, "projected"),
            (account && collection == OriginCollection::Flat, "account"),
            (
                account && collection != OriginCollection::Flat,
                "account_projected",
            ),
        ] {
            if used {
                header += &format!("void exact_origin_links_{name}(void *);\n");
                swift += &format!("    exact_origin_links_{name}(links)\n");
            }
        }
    }
    let mut receipts = false;
    // Every core row selects receipts; a list row installs row pairs, so it is selected last.
    let list_row = |name: &&&str| matches!(**name, "lists" | "list_seek");
    let (lists, others): (Vec<&&str>, Vec<&&str>) = selected.iter().partition(list_row);
    for name in others.into_iter().chain(lists) {
        let Some(index) = NAMES.iter().position(|known| known == name) else {
            return Err(format!("unknown link {name}; extend apple/link_table.rs").into());
        };
        receipts |= PRESENTERS[index];
        let prefix = match (registry, *name) {
            (Registry::Origin { .. }, "lists" | "list_seek" | "requests" | "requests_account") => {
                "exact_origin_links"
            }
            _ => "exact_links",
        };
        header += &format!("void {prefix}_{name}(void *);\n");
        swift += &format!("    {prefix}_{name}(links)\n");
    }
    if accessible {
        // Protocol links preserve the publisher; presenter links choose receipts or row pairs.
        let publisher = if selected.contains(&"lists") {
            "row_pairs"
        } else if receipts {
            "receipts"
        } else {
            "walk"
        };
        header += &format!("void exact_links_accessibility_{publisher}(void *);\n");
        swift += &format!("    exact_links_accessibility_{publisher}(links)\n");
    }
    swift += "    return links\n}\n";
    if !selected.contains(&"router") {
        swift += "extension SessionView { func presentEntries() throws {} }\n";
    }
    Ok((header, swift))
}
#[cfg(test)]
#[path = "selection_account_tests.rs"]
mod account_tests;
#[cfg(test)]
#[path = "selection_tests.rs"]
mod tests;

pub fn form_controls(plan: &exact_plan::Plan) -> bool {
    native(plan, "Switch")
        || native(plan, "Range")
        || plan
            .handlers
            .iter()
            .any(|h| h.event == exact_plan::EventKind::Refresh)
}

/// Tab roots, form controls and authored hints select the native scene catalogue.
pub fn native_hints(plan: &exact_plan::Plan) -> bool {
    plan.routes
        .iter()
        .filter(|route| route.tab)
        .nth(1)
        .is_some()
        || authored_native_hints(plan)
        || form_controls(plan)
}

fn authored_native_hints(plan: &exact_plan::Plan) -> bool {
    let scene: serde_json::Value =
        serde_json::from_str(include_str!("../../../scene/tables/scene.json")).unwrap();
    let kernel: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json")).unwrap();
    plan.bindings.iter().any(|b| match b.kind {
        exact_plan::BindingKind::Prop => kernel["props"].as_array().unwrap().iter().any(|p| {
            p["id"] == b.id
                && scene["native_props"]
                    .as_array()
                    .unwrap()
                    .contains(&p["name"])
        }),
        exact_plan::BindingKind::Style => kernel["styles"].as_array().unwrap().iter().any(|p| {
            p["bit"] == b.id
                && scene["native_style_groups"][p["field"].as_str().unwrap()] == "fields"
        }),
    })
}
/// Authored appearance is a separate Swift source, absent from a plan that uses none.
pub fn appearance(plan: &exact_plan::Plan) -> bool {
    selects_style(plan, |style, field| {
        style["layout"] != true
            || field.starts_with("border_")
            || ["overflow_x", "overflow_y"].contains(&field)
    })
}

pub(crate) fn emits_paint(plan: &exact_plan::Plan) -> bool {
    selects_style(plan, |_, field| {
        field == "background_color" || field.starts_with("border_")
    })
}

fn selects_style(
    plan: &exact_plan::Plan,
    selects: impl Fn(&serde_json::Value, &str) -> bool,
) -> bool {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json"))
            .expect("kernel schema");
    plan.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Style
            && schema["styles"].as_array().unwrap().iter().any(|s| {
                let field = s["field"].as_str().unwrap();
                s["bit"].as_u64() == Some(u64::from(b.id)) && selects(s, field)
            })
    })
}

/// A leaf's authored state is already applied by the accessibility presenter.
pub(crate) fn accessibility_hidden(plan: &exact_plan::Plan) -> bool {
    plan.nodes
        .iter()
        .filter_map(|node| node.parent)
        .chain(plan.regions.iter().filter_map(|region| region.parent))
        .chain(plan.component_uses.iter().filter_map(|u| u.parent))
        .chain(plan.component_slots.iter().filter_map(|sl| sl.parent))
        .any(|parent| {
            plan.node(parent)
                .bindings
                .iter()
                .map(|id| plan.binding(id))
                .any(|binding| {
                    binding.kind == exact_plan::BindingKind::Prop
                        && binding.id == exact_schema::PropId::AccessibilityElementsHidden as u16
                })
        })
}

/// A dynamic role can produce a heading; the property id comes from the kernel table.
pub fn heading(plan: &exact_plan::Plan) -> bool {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json"))
            .expect("kernel schema");
    let role = schema["props"]
        .as_array()
        .expect("props")
        .iter()
        .find(|p| p["name"] == "accessibilityRole")
        .expect("role property")["id"]
        .as_u64()
        .unwrap();
    plan.bindings
        .iter()
        .any(|b| b.kind == exact_plan::BindingKind::Prop && u64::from(b.id) == role)
}

fn control_matches(plan: &exact_plan::Plan, n: &exact_plan::NodesRow, want: &str) -> bool {
    use exact_schema::{ControlKind, NodeType, PropId};
    let (mut ty, mut role, mut has_val) = (None, None, false);
    for b in n
        .bindings
        .iter()
        .map(|i| plan.binding(i))
        .filter(|b| b.kind == exact_plan::BindingKind::Prop)
    {
        match PropId::from_wire(b.id) {
            Some(PropId::Type) => ty = literal_string(plan, b.expr),
            Some(PropId::AccessibilityRole) => role = literal_string(plan, b.expr),
            Some(PropId::Value | PropId::Start) => has_val = true,
            _ => {}
        }
    }
    ControlKind::from_parts(NodeType::Control, ty, role, has_val)
        .is_some_and(|k| format!("{k:?}") == want)
}

/// The currently admitted native kinds select their own Swift sources from the scene table.
pub fn native(plan: &exact_plan::Plan, kind: &str) -> bool {
    let scene: serde_json::Value =
        serde_json::from_str(include_str!("../../../scene/tables/scene.json"))
            .expect("scene schema");
    let kernel: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json"))
            .expect("kernel schema");
    scene["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["name"] == kind)
        .flat_map(|r| r["from"].as_array().unwrap())
        .any(|from| {
            let spec = from.as_str().unwrap();
            let (name, subtype) = spec
                .split_once(':')
                .map_or((spec, None), |(a, b)| (a, Some(b)));
            kernel["nodeTypes"].as_array().unwrap().iter().any(|n| {
                n["name"] == name
                    && plan.nodes.iter().any(|p| {
                        Some(u64::from(p.node_type)) == n["id"].as_u64()
                            && subtype.is_none_or(|want| control_matches(plan, &p, want))
                    })
            })
        })
}

/// Whether the plan contains any multiline `textarea` (`NodeType::TextInput` with
/// `PropId::SemanticTag == "textarea"`, or dynamic `SemanticTag` on a `TextInput`).
/// Selects `apple/swift/TextArea.swift` via `Links.swift` (`LLP 1245.000` S2, `P9`: 0 B in
/// `apps/hello`, `apps/shop`, `apps/caltrain`, and single-line-only apps).
pub fn textarea(plan: &exact_plan::Plan) -> bool {
    use exact_plan::BindingKind;
    use exact_schema::{NodeType, PropId};
    plan.nodes
        .iter()
        .filter(|node| node.node_type == NodeType::TextInput as u8)
        .any(|node| {
            node.bindings.iter().any(|id| {
                let binding = plan.binding(id);
                binding.kind == BindingKind::Prop
                    && PropId::from_wire(binding.id) == Some(PropId::SemanticTag)
                    && literal_string(plan, binding.expr)
                        .is_none_or(|value| value.eq_ignore_ascii_case("textarea"))
            })
        })
}

/// A field with a value and only an input handler already uses the ordinary editor.
pub(crate) fn field_policy(plan: &exact_plan::Plan) -> bool {
    use exact_plan::{BindingKind, EventKind};
    use exact_schema::{NodeType, PropId};
    plan.nodes
        .iter()
        .filter(|node| node.node_type == NodeType::TextInput as u8)
        .any(|node| {
            let mut has_value = false;
            for id in node.bindings.iter() {
                let binding = plan.binding(id);
                if binding.kind == BindingKind::Prop {
                    match PropId::from_wire(binding.id) {
                        Some(PropId::Value) => has_value = true,
                        Some(PropId::Editable) => return true,
                        Some(PropId::Type) if field_type_may_be_secure(plan, binding.expr) => {
                            return true;
                        }
                        _ => {}
                    }
                }
            }
            let mut handlers = node.handlers.iter();
            !has_value
                || !matches!((handlers.next(), handlers.next()),
                    (Some(id), None) if plan.handler(id).event == EventKind::Input)
        })
}

fn field_type_may_be_secure(plan: &exact_plan::Plan, expr: exact_plan::Code) -> bool {
    literal_string(plan, expr).is_none_or(|value| value.eq_ignore_ascii_case("password"))
}

pub(crate) fn secure_field_text(plan: &exact_plan::Plan) -> bool {
    use exact_plan::BindingKind;
    use exact_schema::{NodeType, PropId};
    plan.nodes
        .iter()
        .filter(|node| node.node_type == NodeType::TextInput as u8)
        .any(|node| {
            node.bindings.iter().any(|id| {
                let binding = plan.binding(id);
                binding.kind == BindingKind::Prop
                    && PropId::from_wire(binding.id) == Some(PropId::Type)
                    && field_type_may_be_secure(plan, binding.expr)
            })
        })
}

/// Apple installs readers only for the compiled handlers they can receive.
pub(crate) fn field_handles(plan: &exact_plan::Plan, event: exact_plan::EventKind) -> bool {
    plan.nodes.iter().any(|node| {
        node.node_type == exact_schema::NodeType::TextInput as u8
            && node
                .handlers
                .iter()
                .any(|handler| plan.handler(handler).event == event)
    })
}

pub(crate) fn field_submit(plan: &exact_plan::Plan) -> bool {
    field_handles(plan, exact_plan::EventKind::Submit)
}

pub(crate) fn field_completion(plan: &exact_plan::Plan) -> bool {
    use exact_plan::EventKind::{Change, Input};
    plan.nodes.iter().any(|node| {
        node.node_type == exact_schema::NodeType::TextInput as u8
            && [Input, Change].into_iter().all(|event| {
                node.handlers
                    .iter()
                    .any(|handler| plan.handler(handler).event == event)
            })
    })
}

fn scene_table() -> serde_json::Value {
    serde_json::from_str(include_str!("../../../scene/tables/scene.json")).expect("scene schema")
}

pub(crate) fn kind_refusals(plan: &exact_plan::Plan, draws: bool) -> Vec<String> {
    let scene = scene_table();
    scene["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| {
            let reason = row["uikit_refusal"].as_str()?;
            if draws && row["uikit_drawer"] == true {
                return None;
            }
            native(plan, row["name"].as_str().unwrap()).then(|| reason.to_owned())
        })
        .collect()
}

fn has_heading(plan: &exact_plan::Plan, n: &exact_plan::NodesRow) -> bool {
    n.bindings.iter().map(|id| plan.binding(id)).any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && u32::from(b.id) == exact_scene::UIKIT_HEADING_PROPERTY
    })
}
fn has_gesture(plan: &exact_plan::Plan, n: &exact_plan::NodesRow) -> bool {
    n.bindings.iter().map(|id| plan.binding(id)).any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && b.id == exact_schema::PropId::Dataset as u16
            && pushes_str(plan, b.expr, "exact-gesture")
    })
}
fn pushes_str(plan: &exact_plan::Plan, code: exact_plan::Code, target: &str) -> bool {
    use exact_plan::{Opcode, Operand};
    let bytes = &plan.code[code.offset as usize..(code.offset + code.len) as usize];
    let mut at = 0;
    while at < bytes.len() {
        let Some(op) = Opcode::from_wire(bytes[at]) else {
            return false;
        };
        at += 1;
        for operand in op.operands() {
            let width = match operand {
                Operand::U8 | Operand::Enum(_) => 1,
                Operand::U16 => 2,
                Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
                Operand::F64 => 8,
            };
            if let (Operand::Str, Some(word)) = (operand, bytes.get(at..at + 4)) {
                let text = plan.str(exact_plan::StrId(u32::from_le_bytes(
                    word.try_into().unwrap(),
                )));
                if text == target {
                    return true;
                }
            }
            at = at.saturating_add(width);
        }
    }
    false
}
fn has_reorder_handle(plan: &exact_plan::Plan, node: &exact_plan::NodesRow) -> bool {
    node.bindings.iter().map(|id| plan.binding(id)).any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && exact_schema::PropId::from_wire(b.id) == Some(exact_schema::PropId::ReorderFor)
    })
}
fn gesture_carried_style(id: u32) -> bool {
    id == exact_schema::StyleId::Translate as u32
        || id == exact_schema::StyleId::TranslatePercent as u32
        || id == exact_schema::StyleId::TranslateZ as u32
        || id == exact_schema::StyleId::Scale as u32
        || id == exact_schema::StyleId::Rotate as u32
        || id == exact_schema::StyleId::RotateAxis as u32
        || id == exact_schema::StyleId::Opacity as u32
        || id == exact_schema::StyleId::TouchAction as u32
}
/// Translation styles select the styled measurement and presentation link.
pub fn text_styles(plan: &exact_plan::Plan) -> bool {
    plan.nodes.iter().any(|n| {
        n.bindings.iter().map(|id| plan.binding(id)).any(|b| {
            b.kind == exact_plan::BindingKind::Style
                && exact_scene_images::uikit_style(b.id.into())
                    .is_some_and(|r| r.3 && !(r.2 && !b.written && has_heading(plan, &n)))
        })
    })
}
pub use exact_core_plan::{format_tier2_promotion_diagnostic, tier2_carried_style, Tier2Promotion};

/// Build-time per-feature predicate (`P18`, `LLP 1186.003` D1, `LLP 1236.000` D3) naming
/// every authored plan node and property (outside SVG vector sites) that promotes an Apple
/// build from Tier 1 (`0 B` `exact-text`) to Tier 2 (`exact-text` + `CoreTextShaper` +
/// `GlyphTextView`).
pub fn tier2_text_promotions(plan: &exact_plan::Plan) -> Vec<Tier2Promotion> {
    exact_core_plan::tier2_text_promotions(plan, &vector_sites(plan))
}

/// Whether the authored plan promotes to Tier-2 inline text outside SVG vector sites
/// (`LLP 1186.003` D1, `LLP 1236.000` D3).
pub fn needs_tier2_text(plan: &exact_plan::Plan) -> bool {
    !tier2_text_promotions(plan).is_empty()
}

/// Every unsupported authored style is refused before a platform revision is applied.
pub fn style_refusals(plan: &exact_plan::Plan) -> Vec<(u32, &'static str)> {
    style_refusals_for_tier(plan, false)
}

/// Unsupported authored style refusals for Tier 1 (`tier2 = false`) or Tier 2 (`tier2 = true`).
pub fn style_refusals_for_tier(plan: &exact_plan::Plan, tier2: bool) -> Vec<(u32, &'static str)> {
    use exact_schema::{NodeType, StyleId};
    let vectors = vector_sites(plan);
    plan.nodes
        .iter()
        .enumerate()
        .filter(|(i, _)| !vectors.contains(&(*i as u32)))
        .flat_map(|(i, n)| {
            let gesture = has_gesture(plan, &n);
            let reorder_handle = has_reorder_handle(plan, &n);
            let is_input = n.node_type == NodeType::TextInput as u8;
            n.bindings
                .iter()
                .map(|id| plan.binding(id))
                .filter(|b| b.kind == exact_plan::BindingKind::Style)
                .filter_map(move |b| {
                    let id = b.id as u32;
                    let (name, carried, heading_only, _) =
                        exact_scene_images::uikit_style(id).expect("a plan style has a kernel row");
                    let carried = carried
                        || exact_scene::uikit_style(id).is_some_and(|r| r.1)
                        || (tier2 && tier2_carried_style(id))
                        || (gesture && gesture_carried_style(id))
                        || (reorder_handle && id == StyleId::TouchAction as u32)
                        || (is_input && id == StyleId::OverflowWrap as u32);
                    (!carried && !(heading_only && has_heading(plan, &n)))
                        .then_some((i as u32, name))
                })
        })
        .collect()
}

/// A list's window and edges read the offset UIKit's scroll views report (LLP 1172.005 E2):
/// an app with no list carries no report.
pub fn reports(plan: &exact_plan::Plan) -> bool {
    let kernel: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json"))
            .expect("kernel schema");
    let list = kernel["nodeTypes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "List")
        .expect("list row")["id"]
        .as_u64();
    plan.nodes
        .iter()
        .any(|n| Some(u64::from(n.node_type)) == list)
}
/// Select a native wake handler when the engine can report a deadline.
pub fn clock(plan: &exact_plan::Plan) -> bool {
    !exact_core_plan::never_wakes(plan)
}
fn ancestor_nodes(
    plan: &exact_plan::Plan,
    start: Option<exact_plan::NodesId>,
    start_arm: Option<exact_plan::ArmsId>,
) -> impl Iterator<Item = exact_plan::NodesId> {
    exact_apple_stamp::classify::ancestor_nodes(plan, start, start_arm).into_iter()
}

/// An image below a pressable control must pass the hit to that control.
pub(crate) fn image_control_hit(plan: &exact_plan::Plan) -> bool {
    use exact_schema::NodeType;
    plan.nodes
        .iter()
        .filter(|node| node.node_type == NodeType::Image as u8)
        .any(|image| {
            ancestor_nodes(plan, image.parent, image.arm).any(|parent| {
                let node_type = plan.node(parent).node_type;
                node_type == NodeType::Control as u8 || node_type == NodeType::Pressable as u8
            })
        })
}

/// Optional native image roots are absent from an app that selects no image.
pub fn image_roots(symbols: &str) -> Vec<&'static str> {
    [
        "SceneImageView",
        "ImageLoader",
        "ImageDecodeScheduler",
        "ImageDiskCache",
        "exact_images_clock_shown_create",
        "exact_images_snapshot_source",
    ]
    .into_iter()
    .filter(|name| symbols.contains(name))
    .collect()
}

/// An accessibility role or state selects the accessibility presenter and the reader of state
/// (LLP 1172.023.000 R11): a binding of a state prop, or a role binding whose code
/// names a role the table presents with that source. A role computed from data, which the
/// build cannot read, selects it too.
pub fn accessibility(plan: &exact_plan::Plan) -> bool {
    accessibility_rows(plan, None)
}

pub fn landmarks(plan: &exact_plan::Plan) -> bool {
    accessibility_rows(plan, Some("LANDMARKS"))
}

pub(crate) fn status_announcements(plan: &exact_plan::Plan) -> bool {
    accessibility_rows(plan, Some("STATUS_ANNOUNCEMENTS"))
}

fn accessibility_rows(plan: &exact_plan::Plan, flag: Option<&str>) -> bool {
    let scene: serde_json::Value =
        serde_json::from_str(include_str!("../../../scene/tables/scene.json"))
            .expect("scene schema");
    let kernel: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json"))
            .expect("kernel schema");
    let id = |name: &str| {
        kernel["props"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .and_then(|p| p["id"].as_u64())
    };
    let rows = |key: &str| scene[key].as_array().unwrap().clone();
    let props: Vec<u64> = rows("states")
        .iter()
        .filter(|_| flag.is_none())
        .filter_map(|s| s["prop"].as_str().and_then(id))
        .collect();
    let role = id("accessibilityRole").expect("role property");
    let mut names = vec![];
    for r in rows("roles")
        .iter()
        .filter(|r| r["uikit"]["feature"] == "accessibility")
        .filter(|r| flag.is_none_or(|flag| r["uikit"]["swift_flag"] == flag))
    {
        names.push(r["name"].as_str().unwrap().to_string());
        names.extend(
            r["aliases"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| a.as_str().unwrap().to_string()),
        );
    }
    plan.bindings
        .iter()
        .filter(|b| b.kind == exact_plan::BindingKind::Prop)
        .any(|b| {
            props.contains(&u64::from(b.id))
                || (!names.is_empty()
                    && u64::from(b.id) == role
                    && names_role(plan, b.expr, &names))
        })
}

/// Whether a role binding's code can name one of `roles`: a string it pushes has one as a
/// token, or it reads anything but constants.
fn names_role(plan: &exact_plan::Plan, code: exact_plan::Code, roles: &[String]) -> bool {
    use exact_plan::{Opcode, Operand};
    let bytes = &plan.code[code.offset as usize..(code.offset + code.len) as usize];
    let mut at = 0;
    while at < bytes.len() {
        let Some(op) = Opcode::from_wire(bytes[at]) else {
            return true;
        };
        at += 1;
        for operand in op.operands() {
            let width = match operand {
                Operand::U8 | Operand::Enum(_) => 1,
                Operand::U16 => 2,
                Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
                Operand::F64 => 8,
            };
            if let (Operand::Str, Some(word)) = (operand, bytes.get(at..at + 4)) {
                let text = plan.str(exact_plan::StrId(u32::from_le_bytes(
                    word.try_into().unwrap(),
                )));
                if text
                    .split_ascii_whitespace()
                    .any(|t| roles.iter().any(|r| r.eq_ignore_ascii_case(t)))
                {
                    return true;
                }
            }
            at += width;
        }
        if !matches!(
            op,
            Opcode::Str | Opcode::Number | Opcode::Bool | Opcode::Return
        ) {
            return true;
        }
    }
    false
}

/// Optional typography fields select a separate catalogue; unused styles change no core records.
pub fn typography(plan: &exact_plan::Plan) -> bool {
    let table: serde_json::Value =
        serde_json::from_str(include_str!("../../../scene/tables/scene.json"))
            .expect("scene schema");
    plan.nodes.iter().any(|n| {
        n.bindings.iter().map(|id| plan.binding(id)).any(|b| {
            b.kind == exact_plan::BindingKind::Style
                && exact_scene::uikit_style(b.id.into()).is_some_and(|r| {
                    !(r.2 && !b.written && has_heading(plan, &n))
                        && table["uikit_styles"]["typography"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|name| name == r.0)
                })
        })
    })
}

/// Native dialogs and invokers select their own presentation and input adapter.
pub fn alerts(plan: &exact_plan::Plan) -> bool {
    let kernel: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json")).unwrap();
    plan.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && kernel["props"].as_array().unwrap().iter().any(|p| {
                p["id"] == b.id
                    && match p["name"].as_str().unwrap() {
                        "commandfor" | "popovertarget" | "popover" => true,
                        "semanticTag" => names_role(plan, b.expr, &["dialog".into()]),
                        "accessibilityRole" => names_role(plan, b.expr, &["alertdialog".into()]),
                        _ => false,
                    }
            })
    })
}

pub(crate) fn prompt_fields(plan: &exact_plan::Plan) -> bool {
    use exact_plan::{BindingKind, NodesId};
    use exact_schema::{NodeType, PropId};

    let alert_role = ["alertdialog".into()];
    plan.nodes.iter().enumerate().any(|(index, field)| {
        field.node_type == NodeType::TextInput as u8
            && ancestor_nodes(plan, Some(NodesId(index as u32)), None).any(|id| {
                plan.node(id)
                    .bindings
                    .iter()
                    .map(|id| plan.binding(id))
                    .any(|row| {
                        row.kind == BindingKind::Prop
                            && row.id == PropId::AccessibilityRole as u16
                            && names_role(plan, row.expr, &alert_role)
                    })
            })
    })
}

fn native_style_group(plan: &exact_plan::Plan, group: &str) -> bool {
    let scene: serde_json::Value =
        serde_json::from_str(include_str!("../../../scene/tables/scene.json")).unwrap();
    plan.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Style
            && exact_scene::uikit_style(b.id.into())
                .is_some_and(|r| scene["native_style_groups"][r.0] == group)
    })
}
pub fn colour_scopes(plan: &exact_plan::Plan) -> bool {
    native_style_group(plan, "colour_scope")
}
pub fn snap(plan: &exact_plan::Plan) -> bool {
    native_style_group(plan, "snap")
}
pub fn visual_effects(plan: &exact_plan::Plan) -> bool {
    native_style_group(plan, "effects") || {
        let kernel: serde_json::Value =
            serde_json::from_str(include_str!("../../../kernel/tables/schema.json")).unwrap();
        let id = kernel["props"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "disabledStyled")
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        plan.bindings
            .iter()
            .any(|b| b.kind == exact_plan::BindingKind::Prop && u64::from(b.id) == id)
    }
}
pub fn appearance_effects(plan: &exact_plan::Plan) -> bool {
    visual_effects(plan) || snap(plan)
}

fn native_property(plan: &exact_plan::Plan, names: &[&str]) -> bool {
    let kernel: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json")).unwrap();
    plan.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && kernel["props"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == b.id && names.contains(&p["name"].as_str().unwrap()))
    })
}
pub fn navigation_chrome(plan: &exact_plan::Plan) -> bool {
    plan.router.is_some()
        && (native_property(plan, &["navigationBar", "navigationScroll", "viewportFit"])
            || plan
                .handlers
                .iter()
                .any(|h| h.event == exact_plan::EventKind::Navigate))
}
pub fn hrefs(plan: &exact_plan::Plan) -> bool {
    native_property(plan, &["href"])
}
pub fn viewport(plan: &exact_plan::Plan) -> bool {
    native_property(plan, &["viewportFit"])
}

/// Opt-in foldable posture & layout-region sampling selection (`LLP 1245.000` S1, `P9`).
///
/// Selects `FoldHost.swift` and the `exact_session_resize_with_sample` C ABI only when the plan:
/// 1. declares `route_splits`, OR
/// 2. reads `exactViewport()` fold/segment/region/safe-area/keyboard fields, OR
/// 3. binds any style expression containing `env(viewport-segment-*)` or `env(-exact-*)`.
///
/// Returns `false` for `apps/hello` and ordinary non-fold apps (`0 B` delta).
pub fn fold_env(plan: &exact_plan::Plan) -> bool {
    if !plan.route_splits.is_empty() {
        return true;
    }
    let reads_viewport_fold = plan.resources.iter().any(|res| {
        if plan.str(res.source) != "exactViewport" {
            return false;
        }
        let ty = plan.type_(res.ty);
        if ty.kind != exact_plan::TypeKind::Record {
            return false;
        }
        ty.fields.iter().any(|field_id| {
            matches!(
                plan.str(plan.field(field_id).name),
                "devicePosture"
                    | "horizontalViewportSegments"
                    | "verticalViewportSegments"
                    | "segments"
                    | "safeAreaTop"
                    | "safeAreaRight"
                    | "safeAreaBottom"
                    | "safeAreaLeft"
                    | "keyboardHeight"
            )
        })
    });
    if reads_viewport_fold {
        return true;
    }
    plan.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Style && code_pushes_env_or_fold_token(plan, b.expr)
    })
}

fn code_pushes_env_or_fold_token(plan: &exact_plan::Plan, code: exact_plan::Code) -> bool {
    use exact_plan::{Opcode, Operand};
    let bytes = &plan.code[code.offset as usize..(code.offset + code.len) as usize];
    let mut at = 0;
    while at < bytes.len() {
        let Some(op) = Opcode::from_wire(bytes[at]) else {
            return false;
        };
        at += 1;
        for operand in op.operands() {
            let width = match operand {
                Operand::U8 | Operand::Enum(_) => 1,
                Operand::U16 => 2,
                Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
                Operand::F64 => 8,
            };
            if let (Operand::Str, Some(word)) = (operand, bytes.get(at..at + 4)) {
                let text = plan.str(exact_plan::StrId(u32::from_le_bytes(
                    word.try_into().unwrap(),
                )));
                if text.contains("viewport-segment-")
                    || text.contains("env(-exact-")
                    || text.contains("-exact-safe-area-corners-inset-")
                    || text.contains("-exact-layout-margins-inset-")
                    || text.contains("-exact-layout-margins-corners-inset-")
                    || text.contains("-exact-readable-content-inset-")
                    || text.contains("-exact-readable-content-corners-inset-")
                {
                    return true;
                }
            }
            at = at.saturating_add(width);
        }
    }
    false
}
/// SVG admission belongs to the build-time lowering, including every descendant's bindings.
pub fn vector_sites(plan: &exact_plan::Plan) -> std::collections::BTreeSet<u32> {
    exact_apple_stamp::classify::vector_sites(plan)
}

/// UIKit selects the identifier reader from the plan's compiled property bindings.
pub fn test_identifiers(plan: &exact_plan::Plan) -> bool {
    plan.bindings.iter().any(|binding| {
        binding.kind == exact_plan::BindingKind::Prop
            && binding.id == exact_schema::PropId::TestId as u16
    })
}

/// Opt-in SDUI host bridge selection (`LLP 1210.000`, `P9`: 0 B on apps without SDUI surfaces).
pub(crate) fn sdui(plan: &exact_plan::Plan) -> bool {
    let has_x3rs_fetch = plan.fetches.iter().any(|fetch| {
        plan.fetch_parts(fetch.headers).any(|(name, value)| {
            name.eq_ignore_ascii_case("Accept") && value == "application/vnd.exact.x3rs+bin"
        })
    });
    if has_x3rs_fetch {
        return true;
    }
    let surfaces = ["remote-surface".into(), "widget-surface".into()];
    plan.bindings.iter().any(|binding| {
        binding.kind == exact_plan::BindingKind::Prop
            && binding.id == exact_schema::PropId::SemanticTag as u16
            && names_role(plan, binding.expr, &surfaces)
    })
}
