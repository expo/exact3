//! The plan's tables → one ES module.
//! Module shape:
//! slots `s_i = sig(init)`, settled derives `d_i = memo(body)`, resources
//! `r_i = res(source, args, compiled value, compiled args)`, actions
//! `a_i = act(body)` (writes land at commit, as the VM's `StoreSlot`
//! collects them), then the view as nested statements: a node is `h(…)` with
//! its static class, a dynamic binding is an effect, a region is
//! `when`/`match`/`each` over closures that build an arm or a row. Timers
//! last. Everything reactive is lazy, so declaration order is free.

use crate::code::{self, Scope, Uses};
use crate::style;
use exact_kernel::{NodeType, PropId};
use exact_plan::{BindingKind, EventKind, NodesId, Plan, RegionKind, Value};
use exact_web::host::template::Parts;
use std::collections::HashMap;
use std::fmt::Write as _;

#[path = "answers.rs"]
mod answers;
#[path = "commands.rs"]
mod commands;
#[path = "each.rs"]
mod each;
#[path = "list_options.rs"]
mod list_options;
#[path = "lower.rs"]
pub(crate) mod lower;
#[path = "markdown.rs"]
mod markdown;
#[path = "motion.rs"]
mod motion;
#[path = "named_records.rs"]
mod named_records;
#[path = "pages.rs"]
mod pages;
#[path = "regions.rs"]
mod regions;
#[path = "rows.rs"]
mod rows;
#[path = "said.rs"]
mod said;
#[path = "sides.rs"]
mod sides;
#[path = "sites.rs"]
mod sites;
#[path = "surfaces.rs"]
mod surfaces;
#[path = "timers.rs"]
mod timers;
#[path = "trapped.rs"]
mod trapped;
#[path = "type_descriptors.rs"]
mod type_descriptors;
use regions::root_slot;
pub use sites::{Site, Sites};
use type_descriptors::type_code;
pub(crate) use type_descriptors::{
    surface_type_json, type_code_numeric, type_code_wire, type_json,
};

pub struct Output {
    pub js: String,
    /// Whether a node is a dialog, an alertdialog, a menu or a popover (the
    /// page adds prompt-glue.js, alert-message.js and menu-rows.js).
    pub dialogs: bool,
    pub paint: String,
    pub names: String,
    /// Build routes as JSON: locations (including the not-found page), or
    /// enumeration records with the route's name, pattern, source and arguments.
    pub pages: String,
    /// Whether a node renders Markdown (the page fetches `markdown.wasm`).
    pub markdown: bool,
    /// The Canvas 2D surfaces nodes name (the page loads their engine,
    /// `canvas2d.js`, and the data module draws them).
    pub canvas2d: std::collections::BTreeSet<String>,
    /// Whether the plan uses motion (the page fetches `motion.wasm`).
    pub motion: bool,
    /// Whether a text field is a Markdown editor (`markup-editor.wasm`).
    pub editor: bool,
    /// Whether a node has a `wrap-flow` row (`textflow.wasm`).
    pub flow: bool,
    /// The declared faces' preloads, for the page's head.
    pub preloads: String,
    pub css: String,
    pub viewport: Option<String>,
    pub warnings: Vec<String>,
}

/// A plan value as a JavaScript literal (records and lists are arrays,
/// `none` is `null`, `some(x)` is `x`).
pub fn value_js(v: &Value) -> String {
    match v {
        Value::Number(n) => code::number(*n),
        Value::Bool(b) => if *b { "!0" } else { "!1" }.into(),
        text @ exact_plan::str_value!() => serde_json::to_string(text.text()).unwrap(),
        Value::Unit => "null".into(),
        Value::Option(None) => "null".into(),
        Value::Option(Some(x)) => value_js(x),
        Value::List(items) | Value::Record(items) => {
            format!(
                "[{}]",
                items.iter().map(value_js).collect::<Vec<_>>().join(",")
            )
        }
    }
}

struct Em<'a> {
    plan: &'a Plan,
    sites: &'a Sites,
    /// What its rows and arms ask of the whole plan, each answered once.
    answers: answers::Answers<'a>,
    parts: Vec<Option<Parts>>,
    uses: Uses,
    out: String,
    classes: Vec<String>,
    /// Each distinct set of state looks (LLP 1121 D8), `data-exact-looks` index plus one.
    looks: Vec<Vec<(u8, String)>>,
    /// Where each class and each set of looks is in `classes` and `looks`.
    class_at: HashMap<String, usize>,
    looks_at: HashMap<Vec<(u8, String)>, usize>,
    /// The root node's class, whose background the page's canvas takes (canvas.rs).
    root_class: Option<usize>,

    paint: bool,
    warnings: Vec<String>,
    row_actions: std::collections::BTreeSet<usize>,
    markdown: bool,
    dialogs: bool,
    canvas2d: std::collections::BTreeSet<String>,
    motion: bool,
    editor: bool,
    flow: bool,
    /// Whether a virtualized list is in the plan (`list.js` is imported).
    list: bool,
    /// Whether an ordinary scroller takes `scrollFollowEnd` (`follow.js` is imported).
    follow: bool,
    /// Whether a `video` or `audio` is in the plan (`media.js` is installed).
    media: bool,
    /// Whether an image draws a symbol (`symbols.js`), and whether a
    /// binding names one (its roles are then the plan's strings).
    symbols: (bool, bool),
    /// Possible height and transform owners whose motion values must be observed.
    heights: std::collections::BTreeSet<u32>,
    transforms: std::collections::BTreeSet<u32>,
    /// Whether a node can declare a drag timeline (`rows::drag_timelines`).
    drag_timelines: bool,
    /// The `@keyframes` that animate `scale` (a pressed node plays their `-exact-press` copies).
    press_keyframes: Vec<String>,
    /// Whether a dynamic row can reference an element (`url(#…)`): nodes
    /// with an `id` then name it (`data-exact-id`, rt.js `Sr`).
    refs: bool,
    /// A development build's `data-site`, each element's plan node (LLP 1012.001.000 D6).
    site_attrs: bool,
    /// The JS dev loop's state checkpoint. Ordinary builds emit none of it.
    dev_reload: bool,
    /// The tab panels whose contents wait for their first selection
    /// (`exact_runner::instance::panel_sites`; tabs.js).
    panels: Vec<exact_plan::NodesId>,
}

/// The runner's reserved sources the JS runtime answers itself: the page's
/// facts, never the build's (`exactTime` in the entry, by its readers'
/// fields from facts.js; the rest in facts.js). `exactDelivery` answers
/// what the build baked (facts.js).
const HOST_FACTS: &[&str] = &[
    "exactViewport",
    "exactTime",
    "exactPage",
    "exactSurface",
    "exactCanvasPerformance",
    "exactTransport",
    "exactMIDI",
    "exactActivities",
];

pub fn emit(plan: &Plan, site_attrs: bool, dev_reload: bool) -> Result<Output, String> {
    // A development build makes every token a property (LLP 1121).
    let _every = crate::modes::every_for(plan, dev_reload);
    // And every overridden role its sheet's property.
    let _live = exact_kernel::style::roles::live_properties(dev_reload);
    // @ref LLP 1095 D4 — the roles the theme replaces, as the runner sets them.
    let _roles = exact_runner::bridge::set_role_overrides(plan);
    let fonts = crate::faces::fonts(plan)?;
    let sites = Sites::new(plan)?;
    let mut warnings = Vec::new();
    let mut modes = crate::modes::Modes::new(plan);
    let parts = match modes.as_mut() {
        Some(m) => m.project(plan, &sites, &mut warnings)?,
        None => style::project(plan, &sites, &mut warnings)?,
    };
    let paint = crate::paint::needed(plan, &parts);
    // A look's colour needs rules for the boundaries below only where one
    // takes a colour (`data-x-b` without its colour bit; an accent-only part
    // sets every bit).
    let boundaries = (parts.iter().flatten()).any(|p| {
        (p.props.get("data-x-b"))
            .is_some_and(|own| own.parse::<u32>().is_ok_and(|own| own & 1 == 0))
    });
    let mut parts = parts;
    if !paint {
        for p in parts.iter_mut().flatten() {
            let bits: u32 = p.props.remove("data-exact-f").unwrap().parse().unwrap();
            if bits & 128 != 0 && bits & 2 == 0 {
                p.css.push_str("isolation:isolate;");
                p.props.insert("data-exact-policy".into(), String::new());
            }
        }
    }
    let links = commands::links(plan, &parts);
    let iframes = commands::iframes(&parts);
    let lists = commands::lists(plan);
    let button_fills = commands::button_fills(plan, &parts);
    let mut em = Em {
        plan,
        sites: &sites,
        answers: answers::Answers::new(plan, &sites),
        parts,
        uses: Uses::default(),
        out: String::new(),
        classes: Vec::new(),
        looks: Vec::new(),
        class_at: HashMap::new(),
        looks_at: HashMap::new(),
        root_class: None,
        paint,
        warnings,
        row_actions: Default::default(),
        markdown: false,
        dialogs: false,
        canvas2d: Default::default(),
        motion: false,
        editor: false,
        flow: false,
        list: false,
        follow: false,
        media: false,
        symbols: (false, false),
        heights: Default::default(),
        transforms: Default::default(),
        drag_timelines: crate::timelines::drag_timelines(plan),
        press_keyframes: rows::press_keyframes(plan),
        refs: rows::can_refer(plan),
        site_attrs,
        dev_reload,
        panels: exact_runner::instance::tabs::panel_sites(plan),
    };
    em.heights = em.drag_targets(PropId::HeightDragFor);
    em.transforms = em.drag_targets(PropId::TransformDragFor);
    let top = Scope::default();
    let action = Scope {
        action: true,
        ..Scope::default()
    };
    let mut body = String::new();
    // The route table, and the router slot filled from the location before
    // any initializer (LLP 1038 D5).
    if let Some(slot) = plan.router {
        let rows: Vec<String> = plan
            .routes
            .iter()
            .map(|r| {
                format!(
                    "[{},{},{},{},{}]",
                    serde_json::to_string(plan.str(r.name)).unwrap(),
                    serde_json::to_string(plan.str(r.pattern)).unwrap(),
                    r.parent.map_or(-1, |p| p.0 as i64),
                    r.tab as u8,
                    r.notfound as u8
                )
            })
            .collect();
        let (routes, launch, here) = (
            em.uses.rt("routes"),
            em.uses.rt("launch"),
            em.uses.rt("launchLocation"),
        );
        let row = plan.slot(slot);
        let signal = if dev_reload {
            format!(
                "$devSig({},{launch}({here}()),{},{},1)",
                serde_json::to_string(plan.str(row.name)).unwrap(),
                serde_json::to_string(&type_code(plan, row.ty)).unwrap(),
                type_json(plan, row.ty)
            )
        } else {
            format!("{}({launch}({here}()))", em.uses.rt("sig"))
        };
        let _ = write!(
            body,
            "{routes}([{}]);const s_{}={signal};",
            rows.join(","),
            slot.0
        );
    }
    // Localized strings (LLP 1060): select the launch locale before any
    // initializer, which may call `t`; `language` publishes it after mount.
    if let Some(slot) = plan.locale {
        let tables: Vec<String> = plan
            .locales
            .iter()
            .map(|row| {
                let texts: Vec<String> = plan.texts[row.texts.start as usize..]
                    [..row.texts.len as usize]
                    .iter()
                    .map(|t| {
                        format!(
                            "{}:{}",
                            serde_json::to_string(plan.str(t.key)).unwrap(),
                            serde_json::to_string(plan.str(t.text)).unwrap()
                        )
                    })
                    .collect();
                format!(
                    "[{},{},{{{}}}]",
                    serde_json::to_string(plan.str(row.name)).unwrap(),
                    row.rtl as u8,
                    texts.join(",")
                )
            })
            .collect();
        let locale = em.uses.rt("locale");
        let strings = em.uses.rt("strings");
        let row = plan.slot(slot);
        let signal = if dev_reload {
            format!(
                "$devSig({},{locale}(),\"s\",{})",
                serde_json::to_string(plan.str(row.name)).unwrap(),
                type_json(plan, row.ty)
            )
        } else {
            format!("{}({locale}(),\"s\")", em.uses.rt("sig"))
        };
        let _ = write!(
            body,
            "{strings}([{}]);const s_{}={signal};",
            tables.join(","),
            slot.0
        );
        commands::locale_slot(plan, &mut body, slot.0);
        commands::format_slot(plan, &mut body, slot.0);
    }
    // Slots, in order: an initializer reads only earlier slots.
    for (i, r) in plan.slots.iter().enumerate() {
        if r.owner.is_some()
            || r.late
            || plan.router == Some(exact_plan::SlotsId(i as u32))
            || plan.locale == Some(exact_plan::SlotsId(i as u32))
            || plan.format == Some(exact_plan::SlotsId(i as u32))
        {
            continue; // an owned slot lives on its instance; a late one, the router, locale and format elsewhere
        }
        root_slot(plan, i, &top, dev_reload, &mut em.uses, &mut body)?;
    }
    body.push_str(&em.declare_derives(&top, site_attrs)?);
    // The reserved sources facts.js, midi.js and transport.js answer, their declared fields filled by name:
    // installed before any resource, since the boot's settlement asks them (the runner answers them itself).
    let facts = crate::facts::reserved(plan, &mut body)?;
    let midi = timers::midi(&mut em, &mut body)?;
    let transport = timers::transport(&mut em, &mut body)?;
    // An answer that can be one account's never enters the page's
    // checkpoint (checkpoint.js `answers`) and is never seeded from one: its
    // kept answers, a list's elements' too, leave before any resource is made.
    let sources = plan.resource_sources();
    let scoped = |i: usize| sources.get(i).is_some_and(|s| s.account_scoped());
    for (i, r) in plan.resources.iter().enumerate() {
        if scoped(i) {
            let checkpoint = em.uses.rt("checkpoint");
            let name = serde_json::to_string(plan.str(r.name)).unwrap();
            let _ = write!(body, "{checkpoint}().kept?.delete({name});");
        }
    }
    for (i, r) in plan.resources.iter().enumerate() {
        let mut args = Vec::new();
        for (k, a) in r.args.iter().enumerate() {
            let f = code::expression(
                plan,
                plan.code(plan.arg(a).expr),
                &code::evaluation(
                    &top,
                    format!("resource {:?} argument {}", plan.str(r.name), k + 1),
                    false,
                ),
                &mut em.uses,
            )
            .map_err(|e| format!("resource {}: {e}", plan.str(r.name)))?;
            args.push(f);
        }
        if let Some(each) = each::resource(plan, i, &args, &top, &mut em.uses)? {
            body.push_str(&each);
            if scoped(i) {
                let _ = write!(body, "r_{i}.r.account=true;");
            }
            continue;
        }
        // What it shows while it waits with nothing kept (LLP 1048.003 D6,
        // 1054.000.002): an `else source()` row's value, a declared
        // `else empty(…)`, or the type's zero; a placeholder row has none.
        let is_placeholder = plan
            .resources
            .iter()
            .any(|o| o.placeholder.map(|p| p.0 as usize) == Some(i));
        let placeholder = match (r.placeholder, plan.bytes(r.placeholder_value)) {
            (Some(p), _) => format!("()=>r_{}()", p.0),
            (None, b) if !b.is_empty() => {
                value_js(&Value::from_bytes(b).map_err(|e| e.to_string())?)
            }
            _ if is_placeholder => "void 0".into(),
            _ => pages::zero(plan, r.ty),
        };
        // Host facts and store readers are asked at launch (LLP 1027 D4).
        let fact = HOST_FACTS.contains(&plan.str(r.source));
        let initial = plan.bytes(r.initial);
        let initial = if initial.is_empty() || fact {
            "void 0".to_string()
        } else {
            value_js(&Value::from_bytes(initial).map_err(|e| e.to_string())?)
        };
        let initial_args = plan.bytes(r.initial_args);
        let initial_args = if initial_args.is_empty() || fact || r.reader {
            "void 0".to_string()
        } else {
            value_js(&Value::from_bytes(initial_args).map_err(|e| e.to_string())?)
        };
        let res = if dev_reload {
            "$devRes".to_string()
        } else {
            em.uses.rt("res")
        };
        let res = each::constructor(r, res);
        // An `else` row's compiled answer is the bake's for every launch,
        // never asked again (each was a worker turn; the runner's
        // `is_placeholder_row`): it is settled, not a bake.
        let kept = if is_placeholder { ",1" } else { "" };
        // A development reload carries no answer that can be one account's
        // (checkpoint.js `devResource`): another account may have signed in.
        let carry = match (dev_reload, scoped(i)) {
            (true, true) => format!(",{},{},1", type_json(plan, r.ty), u8::from(is_placeholder)),
            (true, false) => format!(",{}{kept}", type_json(plan, r.ty)),
            (false, _) => kept.to_string(),
        };
        // Its last `context` arguments are its `with` context (LLP 1027.005
        // D6), which identify no upload it asks (uploads.js, LLP 1016.000 D10).
        let args = each::arguments(plan, r, &args, &top, &mut em.uses)?;
        let _ = write!(
            body,
            "const r_{i}={res}({},{},{args},{initial},{initial_args},{},{placeholder}{carry});",
            serde_json::to_string(plan.str(r.name)).unwrap(),
            serde_json::to_string(plan.str(r.source)).unwrap(),
            serde_json::to_string(&type_code(plan, r.ty)).unwrap()
        );
        // Host-owned resources show their facts without an optimistic overlay.
        let source = plan.str(r.source);
        if exact_plan::host_owned_source(source) {
            let _ = write!(body, "r_{i}.r.owned=true;");
        }
        if scoped(i) {
            let _ = write!(body, "r_{i}.r.account=true;");
        }
    }
    for (i, m) in plan.mutations.iter().enumerate() {
        let refreshes: Vec<String> = m
            .refreshes
            .iter()
            .map(|x| format!("r_{}", plan.mutation_refreshes[x.0 as usize].resource.0))
            .collect();
        let mt = em.uses.rt("mut");
        // A queue's sends wait their turn (LLP 1092 D6; schedule.js); a
        // parallel one's run together (LLP 1161.000 D6).
        let _ = write!(
            body,
            "const m_{i}={mt}({},s_{},[{}],{}{});",
            serde_json::to_string(plan.str(m.name)).unwrap(),
            m.slot.0,
            refreshes.join(","),
            serde_json::to_string(&type_code(plan, m.ty)).unwrap(),
            match m.mode {
                exact_plan::MutationMode::Newest => "",
                exact_plan::MutationMode::Queue => ",1",
                exact_plan::MutationMode::Parallel => ",2",
            }
        );
    }
    // A child's state used outside every region: initialized as the root
    // instance renders, after the derives and resources (LLP 1017 P4c).
    for (i, r) in plan.slots.iter().enumerate() {
        if r.late {
            root_slot(plan, i, &top, dev_reload, &mut em.uses, &mut body)?;
        }
    }
    for (i, r) in plan.actions.iter().enumerate() {
        // An action that touches row slots takes the row in force first.
        let rows = code::touches_rows(plan, plan.code(r.body));
        let scope = Scope {
            rows: rows.then(|| "$r".to_string()),
            ..action.clone()
        };
        let mut f = code::function(
            plan,
            plan.code(r.body),
            &code::evaluation(&scope, format!("action {:?}", plan.str(r.name)), false),
            r.params.len as usize,
            &mut em.uses,
        )
        .map_err(|e| format!("action {}: {e}", plan.str(r.name)))?;
        if rows {
            em.row_actions.insert(i);
            f = f.replacen('(', "($r,", 1).replace("($r,)", "($r)");
        }
        // The parameters' types: an argument outside its type is refused,
        // as the runner refuses it (ArgumentType), before the body runs. A
        // hidden parameter (`@capture:…`, a child's captured prop) is the
        // compiler's argument: its numbers need not be finite.
        let types: Vec<String> = r
            .params
            .iter()
            .map(|p| {
                let param = plan.param(p);
                let code = type_code_numeric(plan, param.ty, plan.str(param.name).starts_with('@'));
                serde_json::to_string(&code).unwrap()
            })
            .collect();
        // A string parameter's name, which an argument past MAX_STRING
        // names (the runner's StringTooLong, LLP 1090 D6).
        let names: Vec<String> = r
            .params
            .iter()
            .map(|p| match type_code(plan, plan.param(p).ty).as_str() {
                "s" => serde_json::to_string(plan.str(plan.param(p).name)).unwrap(),
                _ => "0".into(),
            })
            .collect();
        let act = em.uses.rt("act");
        if types.is_empty() {
            let _ = write!(body, "const a_{i}={act}({f});");
        } else {
            let tail = if names.iter().any(|n| n != "0") {
                format!(",{},[{}]", rows as u8, names.join(","))
            } else if rows {
                ",1".into()
            } else {
                String::new()
            };
            let _ = write!(body, "const a_{i}={act}({f},[{}]{tail});", types.join(","));
        }
    }
    for (i, m) in plan.mutations.iter().enumerate() {
        if let Some(a) = m.then {
            let _ = write!(body, "m_{i}.then=a_{};", a.0);
        }
    }
    em.out.clear();
    em.node(sites.root, "$R", &top)?;
    let view = std::mem::take(&mut em.out);
    if let Some(m) = &modes {
        body.push_str(&m.js(plan, &em.classes));
    }
    // Symbols (symbols.js): a bound source picks its role, or an icon token
    // (LLP 1121 D10), from the plan's own table.
    if em.symbols.0 {
        let _ = write!(
            body,
            "$symbols({});",
            crate::symbols::table(plan, em.symbols.1)
        );
    }
    if paint {
        let painting = em.uses.rt("usePaint");
        let _ = write!(body, "{painting}($paint());");
    }
    em.presence_bindings(&mut body);
    if em.media {
        let media = em.uses.rt("useMedia");
        let _ = write!(body, "{media}($media());");
    }
    if links {
        let use_links = em.uses.rt("useLinks");
        let _ = write!(body, "{use_links}($links());");
    }
    // The host commands the actions name, each commands.js's export imported
    // by that name (commands.rs).
    let commands = commands::linked(&em.uses);
    if !commands.is_empty() {
        let use_commands = em.uses.rt("useCommands");
        body.push_str(&commands::install(&use_commands, &commands));
    }
    // The session's modules are told the element it mounts in (`$mounted`, facts.rs).
    let has_modules = crate::facts::has_modules(plan);
    let mount = em.uses.rt("mount");
    if has_modules {
        let _ = write!(body, "{mount}($R=>{{$mounted($R);{view}}},$root);");
    } else {
        let _ = write!(body, "{mount}($R=>{{{view}}});");
    }
    // A plan whose actions read geometry fetches the page's reader after
    // first paint, as the wasm host does for an artifact that imports it.
    if [
        "x_frame",
        "x_measure",
        "x_rangeFrame",
        "x_elementFromPoint",
        "x_elementsFromPoint",
    ]
    .iter()
    .any(|name| em.uses.names.contains(*name))
    {
        let geo = em.uses.rt("geo");
        let _ = write!(body, "{geo}();");
    }
    if let Some(slot) = plan.locale {
        let language = em.uses.rt("language");
        let _ = write!(body, "{language}(s_{});", slot.0);
    }
    // A navigation root (an element with `navigationBack`) is projected
    // with a router or without one, as the web host projects every batch.
    let roots = plan.router.is_some()
        || plan.nodes.iter().any(|n| {
            n.bindings
                .iter()
                .map(|b| plan.binding(b))
                .any(|b| b.kind == BindingKind::Prop && b.id == PropId::NavigationBack as u16)
        });
    // A root that can present a sheet (a route whose `navigationPresentation` is, or may be,
    // `modal`) hands the projection the sheet's frame (navigation/routes.js `sheetFrame`), which a plan
    // without one never links (LLP 1047.002 D1).
    let sheets = roots
        && plan.nodes.iter().any(|n| {
            n.bindings.iter().map(|b| plan.binding(b)).any(|b| {
                b.kind == BindingKind::Prop
                    && b.id == PropId::NavigationPresentation as u16
                    && style::literal(plan, plan.code(b.expr))
                        .is_none_or(|v| v.as_str() == Some("modal"))
            })
        });
    if sheets {
        body.push_str("$useSheets($sheetFrame);");
    }
    if let Some(slot) = plan.router {
        let router = em.uses.rt("router");
        let _ = write!(body, "{router}(s_{},$navigation);", slot.0);
    } else if roots {
        let project = em.uses.rt("navigationRoots");
        let _ = write!(body, "{project}($navigation);");
    }
    let list = |p: &str, n: usize| {
        (0..n)
            .map(|i| format!("{p}_{i}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let _ = write!(
        body,
        "const $state=[[{}],[{}],[{}]];",
        plan.slots
            .iter()
            .enumerate()
            .filter(|(_, r)| r.owner.is_none())
            .map(|(i, _)| format!("s_{i}"))
            .collect::<Vec<_>>()
            .join(","),
        plan.derives
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.unsettled)
            .map(|(i, _)| format!("d_{i}"))
            .collect::<Vec<_>>()
            .join(","),
        list("r", plan.resources.len())
    );
    if (plan.mutations.iter()).any(|m| m.mode == exact_plan::MutationMode::Queue) {
        let queues = em.uses.rt("queues");
        let _ = write!(body, "{queues}($state);");
    }
    timers::timers(&mut em, &mut body)?;
    timers::sequences(&mut em, &mut body)?;
    let viewport = em.parts[sites.root as usize].as_ref().and_then(|p| {
        let fit = p.props.get("viewportFit");
        let widget = p.props.get("interactiveWidget");
        (fit.is_some() || widget.is_some()).then(|| {
            let mut m = String::from("width=device-width, initial-scale=1");
            if let Some(f) = fit {
                let _ = write!(m, ", viewport-fit={f}");
            }
            if let Some(w) = widget {
                let _ = write!(m, ", interactive-widget={w}");
            }
            m
        })
    });
    // The sources' parameter types, then `|` and the answer's type, for a
    // data module that needs values encoded by type (records and lists are
    // both arrays here).
    let mut sources = Vec::new();
    for r in plan.sources.iter() {
        let params: Vec<String> = r
            .params
            .iter()
            .map(|p| type_code_wire(plan, plan.source_params[p.0 as usize].ty))
            .collect();
        sources.push(format!(
            "{}:{}",
            serde_json::to_string(plan.str(r.name)).unwrap(),
            serde_json::to_string(&format!(
                "{}|{}",
                params.concat(),
                type_code_wire(plan, r.ty)
            ))
            .unwrap()
        ));
    }
    let names = |v: Vec<&str>| serde_json::to_string(&v).unwrap();
    let types = |v: Vec<exact_plan::TypesId>| {
        format!(
            "[{}]",
            v.into_iter()
                .map(|t| type_json(plan, t))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    let names_js = format!(
        "export default[{},{},{}];export const types=[{},{},{}];\n",
        names(
            plan.slots
                .iter()
                .filter(|r| r.owner.is_none())
                .map(|r| plan.str(r.name))
                .collect()
        ),
        names(
            plan.derives
                .iter()
                .filter(|r| !r.unsettled)
                .map(|r| plan.str(r.name))
                .collect()
        ),
        names(plan.resources.iter().map(|r| plan.str(r.name)).collect()),
        types(
            plan.slots
                .iter()
                .filter(|r| r.owner.is_none())
                .map(|r| r.ty)
                .collect()
        ),
        types(
            plan.derives
                .iter()
                .filter(|r| !r.unsettled)
                .map(|r| r.ty)
                .collect()
        ),
        types(plan.resources.iter().map(|r| r.ty).collect())
    );
    // Each source's parameter and result types, by field name, for a
    // TypeScript module (records are objects there).
    let source_types: Vec<String> = plan
        .sources
        .iter()
        .map(|r| {
            let params: Vec<String> = r
                .params
                .iter()
                .map(|p| type_json(plan, plan.source_params[p.0 as usize].ty))
                .collect();
            format!(
                "{}:[[{}],{}]",
                serde_json::to_string(plan.str(r.name)).unwrap(),
                params.join(","),
                type_json(plan, r.ty)
            )
        })
        .collect();
    // Each route's render and activation policy, for the renderers (LLP 1048.003 D5).
    let pages: Vec<String> = plan
        .routes
        .iter()
        .map(|r| {
            format!(
                "[\"{}\",\"{}\",{}]",
                r.render.name(),
                r.activate.name(),
                r.notfound as u8
            )
        })
        .collect();
    let names_js = format!(
        "{names_js}export const sourceTypes={{{}}};export const pages=[{}];export const viewportMedia={};export const activation={};export const markdownPaths={};\n",
        source_types.join(","),
        pages.join(","),
        crate::facts::viewport_media(plan),
        crate::facts::activation(plan),
        serde_json::to_string(&em.uses.markdown_paths).unwrap()
    );
    let imports: Vec<String> = em.uses.names.iter().cloned().collect();
    let commands_import = commands::import(&commands);
    let budget: Vec<String> = em.uses.budget.iter().cloned().collect();
    // What many sites share, built once (LLP 1071 §7, generated code at
    // scale): after `sources`, which build.mjs reads as the first match.
    let consts: String = em
        .uses
        .consts
        .iter()
        .map(|(n, v)| format!("const {n}={v};\n"))
        .collect();
    let (fetch_import, prepare, prepared) = crate::facts::prepared_sources(plan);
    let entry_arg = if has_modules { "$root" } else { "" };
    let js = format!(
        "// Generated by exact-web-js from the app's plan. Do not edit.\nimport{{{}}}from\"./rt.js\";{}{}{}{}{fetch_import}\nexport const sources={{{}}};export const wait={};{consts}{prepare}export default function({entry_arg}){{{prepared}{body}return $state}}\n",
        imports.join(","),
        if budget.is_empty() {
            String::new()
        } else {
            format!("import{{{}}}from\"./budget.js\";", budget.join(","))
        },
        match (roots, sheets) {
            (true, true) => "import{navigation as $navigation,useSheets as $useSheets,sheetFrame as $sheetFrame}from\"./navigation.js\";",
            (true, false) => "import{navigation as $navigation}from\"./navigation.js\";",
            _ => "",
        },
        if dev_reload { "import{devResource as $devRes,devSignal as $devSig}from\"./checkpoint.js\";" } else { "" },
        // Loaded pieces, imported only where the plan uses them.
        [
            (!commands.is_empty(), commands_import.as_str()),
            (paint, "import{paintUse as $paint}from\"./paint.js\";"),
            (em.list, "import{vl as $vl}from\"./list.js\";"),
            (each::readers(plan), "import{reader as $reader}from\"./store-reader.js\";"),
            (em.follow, "import\"./follow.js\";"),
            (em.media, "import{mediaUse as $media}from\"./media.js\";"),
            (links, "import{linkUse as $links}from\"./links.js\";"),
            (iframes, "import\"./iframes.js\";"),
            (lists, "import\"./list-items.js\";"),
            (button_fills, "import\"./button-fill.js\";"),
            (midi, "import{midi as $midi}from\"./midi.js\";"),
            (transport, "import{sequence as $sequence,transport as $transport}from\"./transport.js\";"),
            (!facts.is_empty(), facts.as_str()),
            (em.symbols.0, "import{symbols as $symbols}from\"./symbols.js\";"),
            (modes.is_some(), "import{modes as $modes,Sx}from\"./modes.js\";"),
            (plan.slots.iter().any(|s| s.persist), "import{stored as $stored,keep as $keep}from\"./persist.js\";"),
            (exact_runner::uses::chooses_locale(plan), "import{localeSlot as $localeSlot,setLocale as $setLocale}from\"./chosen.js\";"),
            (plan.format.is_some(), "import{formats as $formats,formatSlot as $formatSlot}from\"./format-locale.js\";"),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, i)| *i)
        .collect::<String>(),
        sources.join(","),
        // A resource with no compiled value: the page waits for its source.
        false
    );
    // Canvas text names a declared family by its declared name (LLP 1056 D8).
    let js = if !em.canvas2d.is_empty() && !fonts.aliases.is_empty() {
        format!(
            "{js}(globalThis.exact??={{}}).fontAliases={};\n",
            fonts.aliases
        )
    } else {
        js
    };
    let mut css = fonts.css.clone();
    // @ref LLP 1095 D4 — the theme's reach into the host's own sheet.
    css.push_str(&(exact_kernel::style::roles::theme_css() + &crate::base_scale::css(plan)));
    css.push_str("#exact-root#exact-root{");
    for (i, c) in em.classes.iter().enumerate() {
        let _ = write!(css, ".c{}{{{c}}}", i + 1);
    }
    css.push('}');
    if let Some(at) = em.root_class {
        css.push_str(&crate::canvas::rule(&em.classes[at]));
    }
    for (i, looks) in em.looks.iter().enumerate() {
        let at = format!("[data-exact-looks=\"{}\"]", i + 1);
        css.push_str(&exact_web::host::template::look_rules(&at, looks));
        // A boundary below that its colour reaches says so (modes.js `data-x-lc`).
        if boundaries {
            css.push_str(&exact_web::host::template::look_colour_below(
                &at,
                looks,
                exact_web::host::template::look_marks(i + 1),
            ));
        }
    }
    // The classes that set a scheme read the theme's text on it.
    css.push_str(&exact_kernel::style::roles::scheme_classes(&em.classes));
    css.push_str(&modes.as_ref().map_or(String::new(), |m| m.css(plan)));
    // The plan's `@keyframes` (LLP 1055 D5, D7), as the document's head
    // carries them: the browser runs `animation` rows.
    for row in &plan.keyframes {
        if let Ok(frames) = exact_motion::Keyframes::parse(plan.str(row.css)) {
            let text = frames.css();
            let _ = write!(css, "@keyframes {}{{{text}}}", plan.str(row.name));
            // A pressable node plays the copy that also animates
            // `--exact-scale` (exact_web::css::keyframes_name).
            if text.contains("scale:") {
                let mut press = String::new();
                let mut rest = text.as_str();
                while let Some(at) = rest.find("scale:") {
                    let Some(end) = rest[at..].find(';').map(|e| at + e) else {
                        break;
                    };
                    press.push_str(&rest[..=end]);
                    press.push_str("--exact-");
                    press.push_str(&rest[at..=end]);
                    rest = &rest[end + 1..];
                }
                press.push_str(rest);
                let _ = write!(
                    css,
                    "@keyframes {}-exact-press{{{press}}}",
                    plan.str(row.name)
                );
            }
        }
    }
    Ok(Output {
        js,
        paint: crate::paint::runtime(plan),
        css,
        names: names_js,
        pages: pages::build_pages(plan),
        markdown: em.markdown,
        dialogs: em.dialogs,
        canvas2d: em.canvas2d,
        motion: em.motion,
        editor: em.editor,
        flow: em.flow,
        preloads: fonts.preloads,
        viewport,
        warnings: em.warnings,
    })
}

impl Em<'_> {
    fn class(&mut self, css: &str) -> usize {
        match self.class_at.get(css) {
            Some(i) => *i,
            None => {
                self.classes.push(css.to_string());
                self.class_at
                    .insert(css.to_string(), self.classes.len() - 1);
                self.classes.len() - 1
            }
        }
    }

    fn children(&mut self, list: &[Site], parent: &str, scope: &Scope) -> Result<(), String> {
        for s in list.iter().copied() {
            match s {
                Site::Node(n) => self.node(n, parent, scope)?,
                Site::Region(r) => self.region(r, parent, scope)?,
            }
        }
        Ok(())
    }

    fn node(&mut self, i: u32, parent: &str, scope: &Scope) -> Result<(), String> {
        let plan = self.plan;
        let row = &plan.node(NodesId(i));
        let node_type = NodeType::from_wire(row.node_type).ok_or("unknown node type")?;

        if node_type == NodeType::Head {
            let mut fields = Vec::new();
            for b in row.bindings.iter() {
                let b = plan.binding(b);
                let prop = PropId::from_wire(b.id).ok_or("unknown prop")?;
                match style::literal(plan, plan.code(b.expr)) {
                    Some(text @ exact_plan::str_value!()) => fields.push(format!(
                        "{}:{}",
                        serde_json::to_string(prop.name()).unwrap(),
                        serde_json::to_string(text.text()).unwrap()
                    )),
                    _ => {
                        let f = self.bound(i, parent, &b, scope)?;
                        fields.push(format!(
                            "{}:{f}",
                            serde_json::to_string(prop.name()).unwrap()
                        ));
                    }
                }
            }
            let hd = self.uses.rt("hd");
            let _ = write!(self.out, "{hd}({parent},{{{}}});", fields.join(","));
            return Ok(());
        }
        let parts = self.parts[i as usize].clone().ok_or("no parts")?;
        let mut virtualized = false;
        for b in row.bindings.iter().map(|b| plan.binding(b)) {
            if b.kind == BindingKind::Prop && b.id == PropId::Virtualized as u16 {
                match style::literal(plan, plan.code(b.expr)) {
                    Some(Value::Bool(v)) => virtualized = v,
                    _ => {
                        return Err(format!(
                            "node {i}: a dynamic `virtualized` is not in the JS target"
                        ))
                    }
                }
            }
        }
        let element = if parts.tag == "canvas" {
            "div"
        } else {
            parts.tag.as_str()
        };
        if let Some(bound) = (element == "img")
            .then(|| self.image_piece(i, &parts))
            .flatten()
        {
            self.symbols.0 = true;
            self.symbols.1 |= bound;
        }
        let (mut attrs, content, extra) = rows::attributes(element, &parts.props);
        crate::symbols::path_in_source(&mut attrs);
        if element == "img" && exact_runner::rows::repeated(plan, exact_plan::NodesId(i)) {
            attrs.push(("loading".into(), "lazy".into()));
        }
        let mut css = parts.css.clone();
        css.push_str(&extra);
        if !self.drag_timelines {
            crate::timelines::css_timelines(&mut css);
        }
        // @ref LLP 1063 — `-exact-layout-transition` and `-exact-exit-animation` are custom
        // properties the web host's presence-glue.js reads from the element's
        // own declaration: inline, as the live host writes every row, not
        // the class (a class's custom property would be inherited).
        let presence = rows::presence_decls(&mut css);
        // Press feedback, a press haptic, or a native button's highlight: the input piece shows it,
        // and gives a radio group its arrow keys and one Tab stop (LLP 1116.004 D5.2), and a
        // tablist and a menu theirs (LLP 1115.000 D4.5).
        if commands::dialog_glue(plan, &parts.tag, &attrs, NodesId(i)) {
            self.dialogs = true;
        }
        if presence.contains("--exact-press:")
            || presence.contains("--exact-press-haptic:")
            || presence.contains("--exact-press-opacity:")
            || presence.contains("--exact-press-opacity-to:")
            || presence.contains("--exact-press-background-color:")
            || presence.contains("--exact-press-color:")
            || attrs.iter().any(|a| {
                a.0 == "data-button-style"
                    || (a.0 == "role" && ["radiogroup", "tablist", "menu"].contains(&a.1.as_str()))
            })
        {
            let press = self.uses.rt("pressFeedback");
            let _ = write!(self.out, "{press}();");
        }
        self.clocks_in(&presence);
        // A fitted text (LLP 1116.001 D1.4): the runtime scales it after each tree update.
        if presence.contains("--exact-fit:") {
            let fit = self.uses.rt("fitTexts");
            let _ = write!(self.out, "{fit}();");
        }
        if element == "a" {
            attrs.push(("data-view".into(), String::new()));
        }
        // Its state looks, by the rules the sheet carries for their set.
        if !parts.looks.is_empty() {
            let at = match self.looks_at.get(&parts.looks) {
                Some(at) => *at,
                None => {
                    self.looks.push(parts.looks.clone());
                    self.looks_at
                        .insert(parts.looks.clone(), self.looks.len() - 1);
                    self.looks.len() - 1
                }
            };
            attrs.push(("data-exact-looks".into(), (at + 1).to_string()));
        }
        if let Some(id) = self.exact_id(i) {
            attrs.push(("data-exact-id".into(), id));
        }
        attrs.extend(self.site_attrs.then(|| ("data-site".into(), i.to_string())));
        attrs.extend(
            self.dev_reload
                .then(|| ("data-carry-type".into(), format!("{node_type:?}"))),
        );
        let kinds: Vec<EventKind> = row.handlers.iter().map(|h| plan.handler(h).event).collect();
        if !kinds.is_empty() {
            attrs.push((
                "data-exact-on".into(),
                kinds.iter().map(|k| k.name()).collect::<Vec<_>>().join(" "),
            ));
        }
        // A pressable is focusable too, as natively,
        // and so is a clipboard listener: the clipboard's events go to the focus.
        let on = kinds.iter().any(|k| {
            matches!(
                k.name(),
                "focus" | "blur" | "key" | "keyup" | "press" | "copy" | "cut" | "paste"
            )
        });
        // An authored `tabindex` is explicit and wins, a negative one
        // included (LLP 1088 D7.3); a bound one `P` sets over this.
        if on
            && !["input", "button", "select", "textarea", "a", "summary"].contains(&element)
            && !attrs.iter().any(|(k, _)| k == "tabindex")
        {
            attrs.push(("tabindex".into(), "0".into()));
        }
        // A `symbol`'s content is drawn as `use`'s clones, which Chrome
        // styles from their own attributes, not the page's class rules: its
        // static rows go inline too (the live host writes every row inline).
        if !css.is_empty() && self.in_symbol(i) {
            attrs.push(("style".into(), format!("{css}{presence}")));
        } else if !presence.is_empty() {
            attrs.push(("style".into(), presence.clone()));
        }
        if parts.tag == "canvas" {
            attrs.extend(style::canvas_bitmap(plan, row)?);
        }
        let class = if css.is_empty() {
            "0".to_string()
        } else {
            let at = self.class(&css);
            if i == self.sites.root {
                self.root_class = Some(at);
            }
            format!("{}", at + 1)
        };
        let attrs_js = if attrs.is_empty() {
            "0".to_string()
        } else {
            format!(
                "{{{}}}",
                attrs
                    .iter()
                    .map(|(k, v)| format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap(),
                        serde_json::to_string(v).unwrap()
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        };
        let text = content
            .map(|t| serde_json::to_string(&t).unwrap())
            .unwrap_or("0".into());
        // An SVG node's element is in SVG's namespace (element.rs's tag).
        let h = self
            .uses
            .rt(if format!("{node_type:?}").starts_with("Svg") {
                "hs"
            } else {
                "h"
            });
        let e = format!("e{i}");
        let _ = write!(
            self.out,
            "const {e}={h}({parent},\"{element}\",{class},{attrs_js},{text});"
        );
        if let Some(register) = self.presence_registration(i, !presence.is_empty()) {
            let register = self.uses.rt(register);
            let _ = write!(self.out, "{register}({e});");
        }
        self.element_extras(&parts.tag, &e, &attrs, &parts.props);
        if !virtualized {
            self.end_follow(i, &e, parts.props.get("scrollFollowEnd"));
        }
        self.surface(i, &e, scope)?;
        self.media |= element == "video" || element == "audio";
        if (element == "video" || element == "audio")
            && parts.props.get("muted").map(String::as_str) == Some("true")
        {
            let _ = write!(self.out, "{e}.muted=!0;");
        }
        // A literal `checked` is the model's as a bound one is (rt.js `P`): the
        // box keeps it when clicked, and the agent tree reports it.
        if let (true, Some(v)) = (element == "input", parts.props.get("checked")) {
            let v = if v == "true" { "!0" } else { "!1" };
            let _ = write!(self.out, "{e}.checked={e}.$checked={v};");
        }
        // A `markup="markdown"` text builds its pieces (LLP 1045 D3).
        let markdown = node_type == NodeType::Text
            && row.bindings.iter().any(|b| {
                let b = plan.binding(b);
                b.kind == BindingKind::Prop
                    && b.id == PropId::Markup as u16
                    && matches!(style::literal(plan, plan.code(b.expr)), Some(v) if v.as_str() == Some("markdown"))
            });
        if markdown {
            self.markdown = true;
        }
        self.editor(i, element, &e)?;
        let (lowers, mut seen) = (
            self.lower_candidate(i, &parts, element, !kinds.is_empty(), markdown),
            Vec::new(),
        );
        for (k, b) in row.bindings.iter().enumerate() {
            let b = plan.binding(b);
            if self.named_record(i, &b, &e, scope)? {
                continue;
            }
            // tvOS's focus guide has no DOM property, whether literal or bound.
            if b.kind == BindingKind::Prop && b.id == PropId::FocusGuide as u16 {
                continue;
            }
            // Nor have the system bars (LLP 1105 D7), interactive glass,
            // a menu's order or a tip (LLP 1035.006.000 D4).
            if b.kind == BindingKind::Prop
                && (b.id == PropId::StatusBarStyle as u16
                    || b.id == PropId::StatusBarAnimation as u16
                    || b.id == PropId::SystemBarsHidden as u16
                    || b.id == PropId::GlassInteractive as u16
                    || b.id == PropId::MenuOrder as u16
                    || b.id == PropId::Tip as u16
                    || b.id == PropId::TipMessage as u16
                    || b.id == PropId::TipImage as u16
                    || b.id == PropId::TipDone as u16)
            {
                continue;
            }
            if let Some(v) = style::literal(plan, plan.code(b.expr)) {
                if markdown && b.kind == BindingKind::Prop && b.id == PropId::Text as u16 {
                    let source = serde_json::to_string(v.as_str().unwrap_or_default()).unwrap();
                    self.markdown(i, &e, &format!("()=>{source}"), plan.code(b.expr));
                }
                // Refused SVG literals still run their binding to journal the refusal.
                if b.kind != BindingKind::Prop
                    || !exact_runner::bridge::prop_value(b.id, &v)
                        .is_err_and(|e| crate::svg_lengths::refused(&e))
                {
                    continue;
                }
            }
            let f = self
                .bound(i, &e, &b, scope)
                .map_err(|x| format!("node {i}: {x}"))?;
            let at = self.out.len();
            let f = self.counted(i, k, f);
            self.paint_binding(node_type, &b, &e, &f);
            match b.kind {
                BindingKind::Prop if markdown && b.id == PropId::Text as u16 => {
                    self.markdown(i, &e, &f, plan.code(b.expr))
                }
                BindingKind::Prop if b.id == PropId::Dataset as u16 => self.dataset(&e, &f),
                BindingKind::Prop => {
                    let prop = PropId::from_wire(b.id).ok_or("unknown prop")?;
                    let name = style::prop_name(node_type, prop)?;
                    // The plan stores editable; HTML exposes the inverse, readonly.
                    // `glassGroup`'s reserved `-1` is `auto` (LLP 1053.000.000.000 D3).
                    let f = if prop == PropId::Editable {
                        format!("()=>{{const v=({f})();return v==null?v:!v}}")
                    } else if prop == PropId::GlassGroup {
                        format!("()=>{{const v=({f})();return v===-1?\"auto\":v}}")
                    } else if let Some(value) =
                        crate::svg_lengths::binding(&mut self.uses, prop, &f, &e)
                    {
                        value
                    } else if matches!(prop, PropId::Wakelock | PropId::Orientationlock) {
                        // The value as computed, which wakelock.js and orientationlock.js journal.
                        let k = ["wake", "orient"][usize::from(prop == PropId::Orientationlock)];
                        format!("()=>{{const v=({f})();{e}.${k}=v;return v}}")
                    } else {
                        f.clone()
                    };
                    let p = self.uses.rt("P");
                    let _ = write!(
                        self.out,
                        "{p}({e},{},{f});",
                        serde_json::to_string(&name).unwrap()
                    );
                    // A bound context menu popover (LLP 1021 §5.1): read at the event.
                    if prop == PropId::ContextPopover {
                        let _ = write!(self.out, "{}({e});", self.uses.rt("cp"));
                    }
                }
                BindingKind::Style => self.style_row(i, &b, &parts, &e, &f, scope)?,
            }
            let raw = (lowers && b.kind == BindingKind::Style).then(|| self.out[at..].to_string());
            // Include dependencies added by lowering, such as a text row's shorthand.
            if let Some(m) = crate::reads::field_mask(&self.out[at..]) {
                let (fm, stmt) = (self.uses.rt("fm"), self.out.split_off(at));
                let _ = write!(self.out, "{fm}({m},()=>{{{stmt}}});");
            }
            let end = self.out.len();
            seen.extend(raw.map(|raw| lower::Seen { b, f, raw, at, end }));
        }
        if !seen.is_empty() {
            self.lower(&e, &class, &parts, scope, seen)?;
        }
        self.motion_node(i, &e, scope)?;
        self.height_owner(i, &e, scope)?;
        if self.reorder_handle(i) {
            self.motion = true;
            let on = self.uses.rt("onReorder");
            let _ = write!(self.out, "{on}({e});");
        }
        self.wrap_flow(i, &e, scope)?;
        let mut edges = ["0".to_string(), "0".to_string()];
        for h in row.handlers.iter() {
            let h = plan.handler(h);
            if let Some((name, types)) = crate::events::declared(plan, h) {
                let (on, ve) = (self.uses.rt("on"), self.uses.rt("viewEvent"));
                let message = self.uses.rt("onMessage");
                let name = serde_json::to_string(&name).unwrap_or_default();
                let types = types.join(",");
                let a = h.action.0;
                let _ = write!(
                    self.out,
                    "{on}({e},\"message\",{ve}({name},[{types}],a_{a}),{message});"
                );
                continue;
            }
            let mut args = Vec::new();
            for (k, a) in h.args.iter().enumerate() {
                let f = code::expression(
                    plan,
                    plan.code(plan.arg(a).expr),
                    &code::evaluation(
                        scope,
                        format!("site {i} {} argument {}", h.event.name(), k + 1),
                        false,
                    ),
                    &mut self.uses,
                )?;
                args.push(f);
            }
            match h.event {
                EventKind::Navigate
                | EventKind::Press
                | EventKind::Change
                | EventKind::Input
                | EventKind::Hover
                | EventKind::Focus
                | EventKind::Blur
                | EventKind::Focusin
                | EventKind::Focusout
                | EventKind::Key
                | EventKind::Keycapture
                | EventKind::Keyup
                | EventKind::Submit
                | EventKind::Load
                | EventKind::Message
                | EventKind::Contextmenu
                | EventKind::Dblclick
                | EventKind::Pointerdown
                | EventKind::Pointerup
                | EventKind::Pointermove
                | EventKind::Copy
                | EventKind::Cut
                | EventKind::Paste
                | EventKind::Selectionchange
                | EventKind::Beforeinput
                | EventKind::Beforeunload
                // @ref LLP 1125 D8 — midi.js's listeners, through `onMIDI`.
                | EventKind::Midimessage
                | EventKind::Wheel
                | EventKind::Drop
                | EventKind::Dragenter
                | EventKind::Dragleave
                | EventKind::Atompress // LLP 1045.000 D7: the Markdown editor's and reader's.
                | EventKind::Play
                | EventKind::Playing
                | EventKind::Pause
                | EventKind::Ended
                | EventKind::Error
                | EventKind::Timeupdate
                | EventKind::Durationchange
                | EventKind::Loadedmetadata
                | EventKind::Canplay
                | EventKind::Waiting
                | EventKind::Seeking
                | EventKind::Seeked
                | EventKind::Ratechange
                | EventKind::Volumechange
                | EventKind::Fullscreenchange // @ref LLP 1042: through `media.js`, a bool payload
                // @ref LLP 1042 §9 — an image's, which picture-in-picture.js dispatches on it.
                | EventKind::Enterpictureinpicture
                | EventKind::Leavepictureinpicture
                | EventKind::Pictureinpictureerror
                // @ref LLP 1098 D6 — the media session's, through `media.js`.
                | EventKind::Seekbackward
                | EventKind::Seekforward
                | EventKind::Seekto
                | EventKind::Previoustrack
                | EventKind::Nexttrack
                | EventKind::Stop
                | EventKind::Scroll
                | EventKind::Refresh
                | EventKind::Pan
                | EventKind::Toggle
                | EventKind::Cancel
                | EventKind::Close
                | EventKind::Scrollend
                | EventKind::Scrolldragstart
                | EventKind::Scrolldragend
                | EventKind::Resize
                | EventKind::Intersect
                | EventKind::Currententrychange
                | EventKind::Navigatesuccess
                | EventKind::Navigateerror
                | EventKind::Newwindow // @ref LLP 1020.002 D5, D7: nothing fires them,
                | EventKind::Download // the browser opening its own and downloading,
                | EventKind::Capture // and the runtime refusing a capture (`onFrameCapture`)
                | EventKind::Userpromptopened // @ref LLP 1020.002 D9: the browser's own dialogs
                | EventKind::Historyswipe // @ref LLP 1115.000 D5.5: the browser shows its own arrow
                | EventKind::Select => {}
                // The motion piece's: the swipe's holds, a pan's velocity.
                EventKind::Swiperight
                | EventKind::Swipeleft
                | EventKind::Detentrelease
                | EventKind::Longpress
                | EventKind::Panrelease
                | EventKind::Heightrelease
                | EventKind::Transformgeometry
                | EventKind::Transformrelease => self.motion = true,
                EventKind::Reachstart | EventKind::Reachend if virtualized => {}
                EventKind::Reachstart | EventKind::Reachend => {
                    return Err(contract::collection_edge_refusal(h.event.name()))
                }
                EventKind::Reorderdrop if virtualized => self.motion = true,
                k => {
                    return Err(format!(
                        "node {i}: the `{}` event is not in the JS target",
                        k.name()
                    ))
                }
            }
            let on = self.uses.rt("on");
            if self.row_actions.contains(&(h.action.0 as usize)) {
                args.insert(0, scope.rows.clone().unwrap_or_else(|| "{}".into()));
            }
            // Its arguments are evaluated in the action's commit (`.t`): one
            // that traps refuses it, as the runner's handler evaluation does
            // (LLP 1090 D1).
            let handler = if args.is_empty() {
                format!("a_{}", h.action.0)
            } else {
                format!("a_{}.t(()=>[{}])", h.action.0, args.join(","))
            };
            // The motion and input pieces' events (rt.js), only where used.
            let piece = if h.event == EventKind::Dblclick && self.gesture_dsl(i).is_some() {
                Some("onGestureDblclick")
            } else {
                crate::events::piece(h.event)
            };
            if let Some(piece) = piece {
                let f = self.uses.rt(piece);
                let callback = if h.event == EventKind::Reorderdrop {
                    // The reorder transaction dispatches this action after it claims the drop.
                    handler
                } else {
                    let input = self.uses.rt("inputHandler");
                    let name = h.event.name();
                    format!("{input}({e},\"{name}\",{handler})")
                };
                let _ = write!(self.out, "{f}({e},{callback});");
                continue;
            }
            if h.event == EventKind::Navigate && node_type != NodeType::WebView {
                let nav = self.uses.rt("navigateTo");
                let input = self.uses.rt("inputHandler");
                let _ = write!(self.out, "{nav}({input}({e},\"navigate\",{handler}));");
                continue;
            }
            // A list's edges are the runner's, from its window (list.js).
            if matches!(h.event, EventKind::Reachstart | EventKind::Reachend) {
                edges[(h.event == EventKind::Reachend) as usize] = handler;
                continue;
            }
            // The event family's binder (rt.js), imported only where a plan binds it.
            let bind = crate::events::binder(h.event).map(|b| format!(",{}", self.uses.rt(b)));
            let (bind, name) = (bind.unwrap_or_default(), h.event.name());
            let _ = write!(self.out, "{on}({e},\"{name}\",{handler}{bind});");
        }
        // @ref LLP 1075.003 §3.7 — a tab's contents are made when it is first
        // selected: a virtualized list's rows as well.
        let panel = self.panels.binary_search(&exact_plan::NodesId(i)).is_ok();
        if panel {
            let tp = self.uses.rt("tp");
            let _ = write!(self.out, "{tp}({e},()=>{{");
        }
        if virtualized {
            let opts = self.list_options(i, scope, &edges)?;
            let &[Site::Region(r)] = self.sites.of_node(i) else {
                return Err(format!(
                    "node {i}: a virtualized list needs one direct `for`"
                ));
            };
            if plan.regions[r as usize].kind != RegionKind::Each {
                return Err(format!(
                    "node {i}: a virtualized list needs one direct `for`"
                ));
            }
            self.list = true;
            self.each(r, &e, scope, Some(opts))?;
        } else {
            self.children(self.sites.of_node(i), &e, scope)?;
        }
        self.live_time(i, element, &e, scope)?;
        if panel {
            self.out.push_str("});");
        }
        Ok(())
    }
}
