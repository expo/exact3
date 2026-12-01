//! Cold scalar regions and route templates share the existing emitted session.
use crate::{active, census::Census, plan::Plan, projection, resource};
use exact_plan::{Code, Opcode, RegionKind, Stdlib, Value};
use exact_runner::{vm, Runner};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
#[path = "literal_regions.rs"]
pub(crate) mod literal;
#[path = "local_delivery.rs"]
mod local_delivery;
#[path = "scalar_region.rs"]
mod scalar;

type Files = BTreeMap<String, Vec<u8>>;
pub(crate) struct Document {
    pub activation: std::ops::Range<usize>,
    pub shape_bytes: usize,
    pub view: std::ops::Range<usize>,
    pub edits: Vec<Edit>,
    pub sites: BTreeMap<exact_plan::NodesId, bool>,
    pub covered: bool,
    pub pattern_shell: bool,
    /// The page links early control activation. The kernel adopting the live
    /// document leaves early mode as a cold session does: each queued control
    /// records its model, and nothing is delivered.
    pub early_controls: bool,
}

pub(crate) struct Edit {
    range: std::ops::Range<usize>,
    source: String,
    body: Option<String>,
    covering: bool,
}

impl Edit {
    pub(crate) fn at(start: usize, source: &str, body: Option<String>) -> Self {
        Self {
            range: start..start + source.len(),
            source: source.into(),
            body,
            covering: false,
        }
    }

    pub(crate) fn covering(start: usize, source: &str) -> Self {
        let mut edit = Self::at(start, source, Some(String::new()));
        edit.covering = true;
        edit
    }

    pub(crate) fn template(
        start: usize,
        template: &str,
        source: &str,
        body: &str,
    ) -> Result<Self, String> {
        let mut matches = template.match_indices(source);
        let (offset, _) = matches
            .next()
            .filter(|_| matches.next().is_none())
            .ok_or_else(|| format!("Continuation template needs one {source:?} point"))?;
        Ok(Self::at(start + offset, source, Some(body.into())))
    }

    pub(crate) fn shift(&mut self, start: usize, bytes: usize) {
        if self.range.start >= start {
            self.range.start += bytes;
            self.range.end += bytes;
        }
    }
}

struct Handoff {
    literal_build: bool,
    redirects: bool,
    timers: bool,
    covering: bool,
    keep_covering: bool,
}

fn continuation(
    script: &str,
    document: &Document,
    view: &str,
    live: &str,
    handoff: Handoff,
    local: bool,
) -> Result<String, String> {
    let end = script
        .strip_suffix("})();</script>")
        .ok_or("Continuation activation end")?
        .len();
    let mut at = crate::expr::SCRIPT_START.len();
    if !script.starts_with(crate::expr::SCRIPT_START) {
        return Err("Continuation activation opening".into());
    }
    let mut edits = document
        .edits
        .iter()
        .filter(|edit| !edit.covering || !handoff.keep_covering)
        .collect::<Vec<_>>();
    let start = document
        .view
        .start
        .checked_sub("const view=".len())
        .ok_or("Continuation view start")?;
    let definition = script
        .get(start..document.view.end)
        .filter(|text| text.starts_with("const view="))
        .ok_or("Continuation view definition")?;
    let view = Edit::at(start, definition, Some(view.into()));
    edits.push(&view);
    edits.sort_by_key(|edit| edit.range.start);
    let Handoff {
        literal_build,
        redirects,
        timers,
        covering,
        keep_covering: _,
    } = handoff;
    let mut js = "(function(r,regionState,destination,regionInitial".to_owned();
    js.push_str(if redirects { ",regionHints" } else { ",signal" });
    js.push_str(concat!(
        "){",
        "let regionSetup=[];const regionListen=(target,...args)=>regionSetup?regionSetup.push(()=>target.addEventListener(...args)):target.addEventListener(...args),",
        "addEventListener=(...args)=>regionListen(window,...args);"
    ));
    for edit in edits {
        if script.get(edit.range.clone()) != Some(edit.source.as_str())
            || edit.range.start < at
            || edit.range.end > end
        {
            let point: String = edit.source.chars().take(64).collect();
            return Err(format!(
                "Continuation edit {point:?} is outside its emitted part at {}",
                edit.range.start
            ));
        }
        js.push_str(&script[at..edit.range.start]);
        match &edit.body {
            Some(body) => js.push_str(body),
            None => js.push_str(live),
        }
        at = edit.range.end;
    }
    js.push_str(&script[at..end]);
    if redirects {
        js.push_str(include_str!("region-navigation.js"));
    }
    js.push_str(concat!(
        "regionViews.set(routeTop()[1],regionFactory(regionInitial[1]));",
        "regionViews.set(routeURL(destination).row.name,regionFactory(regionInitial[0]));",
        "const source=view();",
    ));
    if literal_build {
        js.push_str(literal::PREPARE_CONTINUATION);
        js.push_str("signal.throwIfAborted();");
    } else if redirects {
        js.push_str(concat!(
            "return async (signal,fetchCode)=>{const {apply,url}=await regionPrepare(destination,regionOwner(source),signal,fetchCode);",
            "return controller=>{signal.throwIfAborted();if(url!==destination)controller.redirect(url);"
        ));
    } else {
        js.push_str("signal.throwIfAborted();");
    }
    js.push_str("regionState.retire?.();");
    if timers {
        js.push_str(
            "if(regionState.clock){regionState.clock(T,clockKeys(),c.now());tick(T.map(t=>t.k));}",
        );
    }
    js.push_str(concat!(
        "const setup=regionSetup;regionSetup=null;for(const start of setup)start();",
        "published=nav;routeCapture();patch(r,source);",
    ));
    if document.early_controls {
        js.push_str(crate::control::COLD_MODELS);
    }
    if literal_build {
        // The full literal session scopes its record at the first stamp.
        // Carry the focus and scroll just captured in that same write.
        js.push_str("writeRecord({...record,scope:routeScope,router:nav});");
    } else {
        js.push_str("stamp();");
    }
    js.push_str("return ()=>{traversing='link';try{");
    js.push_str(if literal_build {
        "paint();"
    } else if redirects {
        "turn(apply);"
    } else {
        "routeInput(destination,r.querySelector('[data-route-navigate]'));"
    });
    if covering {
        js.push_str("if(verdict==='Accepted'&&regionState.needsCover)");
        js.push_str(&crate::output::covering_script_if(true));
    }
    js.push_str(if redirects {
        "}finally{traversing=false;}};};};})"
    } else {
        "}finally{traversing=false;}};})"
    });
    if local {
        local_delivery::check(&js)?;
    }
    Ok(js)
}

fn chunk(files: &mut Files, source: &str) -> String {
    let path = format!("regions/{:x}.js", Sha256::digest(source.as_bytes()));
    files.insert(path.clone(), source.as_bytes().to_vec());
    format!("/{path}")
}

pub(crate) fn can_defer(plan: &Plan) -> bool {
    // A local route move or stack expression can use earlier entries.
    crate::routes::input(plan)
        && !active::walk(plan, codes_for(plan, true, &stack_views(plan)))
            .iter()
            .any(|op| router_operation(plan, op))
}

// The continuation uses the existing route session unchanged. Owned visits,
// stored values and asynchronous sources retain their existing lowering.
pub(crate) fn eligible(plan: &Plan) -> bool {
    supports_deferred_regions(plan)
        && plan
            .routes
            .iter()
            .any(|r| r.render == exact_plan::RenderPolicy::Request)
}

fn supports_deferred_regions(plan: &Plan) -> bool {
    plan.router.is_some()
        && plan.resources.is_empty()
        && plan.mutations.is_empty()
        && !crate::commands::browser(plan)
        && !crate::window_mode::enabled(plan)
        && plan.slots.iter().all(|s| s.owner.is_none() && !s.persist)
        && plan.slots.iter().enumerate().all(|(i, s)| {
            plan.router == Some(exact_plan::SlotsId(i as u32))
                || matches!(
                    plan.type_(s.ty).kind,
                    exact_plan::TypeKind::Number
                        | exact_plan::TypeKind::String
                        | exact_plan::TypeKind::Bool
                ) && exact_runner::vm::is_literal(plan, plan.code(s.init))
        })
}

// The cold scalar view uses the baked markup for keyed stack views.
pub(crate) fn stack_views(plan: &Plan) -> BTreeSet<usize> {
    (0..plan.regions.len())
        .filter_map(|id| {
            let id = exact_plan::RegionsId(id as u32);
            let subject = crate::route_scroll::entry_tabs(plan, id)?.unwrap_or(id);
            let region = plan.region(subject);
            included(plan, region.parent, region.arm).then_some(subject.0 as usize)
        })
        .collect()
}

pub(crate) fn admit_stack_entry(plan: &Plan) -> Result<(), Box<exact_diag::Diagnostic>> {
    let views = stack_views(plan);
    if views.is_empty() {
        return Ok(());
    }
    let codes = node_codes(plan, true, &views);
    let (why, fix) = if reads_entry_fragment(plan, codes.clone()) {
        (
            "A keyed stack view needs fragment-aware route sessions",
            "Remove the fragment read or use a literal fragment link",
        )
    } else if !crate::routes::stateful(plan)
        && codes
            .iter()
            .any(|&code| crate::url_inputs::reads(plan, code, false).is_some())
    {
        (
            "A keyed stack view that reads the opening URL needs a route session",
            "Add a navigate handler that forwards the URL to the router",
        )
    } else {
        return Ok(());
    };
    Err(crate::diagnostic::refusal(crate::diagnostic::STATIC, why, fix).into())
}

fn reads_entry_fragment(plan: &Plan, codes: Vec<Code>) -> bool {
    let Some((entry, ty)) = plan
        .types
        .iter()
        .enumerate()
        .find(|(_, ty)| plan.str(ty.name) == "Entry")
    else {
        return false;
    };
    let Some(fragment) = ty
        .fields
        .iter()
        .position(|id| plan.str(plan.fields[id.0 as usize].name) == "fragment")
    else {
        return false;
    };
    // An unrelated record can use the same field position.
    let unique = plan
        .types
        .iter()
        .enumerate()
        .all(|(id, ty)| id == entry || ty.fields.len as usize <= fragment);
    let ops = active::walk(plan, codes);
    std::iter::once(None)
        .chain(ops.iter().map(Some))
        .zip(&ops)
        .any(|(from, op)| {
            op.op == Opcode::Call && op.args[0] == Stdlib::Fragment as u64
                || op.op == Opcode::Field
                    && op.args[0] as usize == fragment
                    && (unique
                        || from.is_some_and(|from| {
                            from.pc < op.pc
                                && (from.op == Opcode::Call && from.args[0] == Stdlib::Top as u64
                                    || from.op == Opcode::LoadDerive
                                        && plan.derives[from.args[0] as usize].ty.0 as usize
                                            == entry)
                        }))
        })
}

// A cold entry has the current route projection only.
fn needs_router(plan: &Plan, timers: &[usize], stack_views: &BTreeSet<usize>) -> bool {
    let mut codes = node_codes(plan, true, stack_views);
    codes.extend(
        timers
            .iter()
            .flat_map(|&i| timer_codes(plan, &plan.timers[i])),
    );
    if !stack_views.is_empty()
        && codes
            .iter()
            .any(|&code| crate::url_inputs::reads(plan, code, false).is_some())
    {
        return true;
    }
    let ops = active::walk(plan, codes);
    if uses_router_value(plan, &ops) {
        return true;
    }
    let writes = written_slots(&ops);
    plan.derives
        .iter()
        .filter(|d| d.owner.is_none() && !d.unsettled)
        .any(|d| {
            crate::derive::validation_candidate(plan, d.body)
                && !active::access(plan, d.body, Opcode::LoadSlot).is_disjoint(&writes)
                && uses_router_value(plan, &active::walk(plan, vec![d.body]))
        })
}

fn uses_router_value(plan: &Plan, ops: &[vm::Instruction]) -> bool {
    ops.iter().enumerate().any(|(index, op)| {
        router_operation(plan, op)
            || op.op == Opcode::LoadSlot
                && plan.router.is_some_and(|id| u64::from(id.0) == op.args[0])
                // The emitter lowers a direct top(nav) to the cold projection.
                // The walk starts each new body at offset zero.
                && !ops.get(index + 1).is_some_and(|next| {
                    next.pc > op.pc
                        && next.op == Opcode::Call
                        && next.args[0] == Stdlib::Top as u64
                })
    })
}

fn router_operation(plan: &Plan, op: &vm::Instruction) -> bool {
    writes_router(plan, op)
        || op.op == Opcode::Call
            && matches!(
                Stdlib::from_wire(op.args[0] as u8),
                Some(
                    Stdlib::Stack
                        | Stdlib::Push
                        | Stdlib::Replace
                        | Stdlib::Go
                        | Stdlib::Open
                        | Stdlib::Select
                        | Stdlib::Back
                )
            )
}

fn writes_router(plan: &Plan, op: &vm::Instruction) -> bool {
    op.op == Opcode::StoreSlot && plan.router.is_some_and(|id| u64::from(id.0) == op.args[0])
}

/// One cold document owns a region; the continuation owns navigation thereafter.
pub(crate) fn split(
    plan: &Plan,
    literal_build: bool,
    documents: &[(String, String)],
    links: &BTreeMap<String, Vec<String>>,
    scripts: &BTreeMap<String, Document>,
    files: &mut Files,
    census: &mut Census,
) -> Result<Vec<String>, String> {
    let mut shells = Vec::new();
    let Some((filename, document)) = documents
        .iter()
        .find_map(|(_, filename)| scripts.get(filename).map(|document| (filename, document)))
    else {
        return Ok(shells);
    };
    let script = std::str::from_utf8(
        files[filename]
            .get(document.activation.clone())
            .ok_or("Document activation range")?,
    )
    .map_err(|e| e.to_string())?
    .to_owned();
    let script = script.as_str();
    let full_view = script
        .get(document.view.clone())
        .ok_or("Document view range")?;
    let mut region_files = Files::new();
    let mut templates = BTreeMap::new();
    let mut selections = BTreeMap::new();
    let table = plan.route_table();
    for row in &plan.routes {
        let name = plan.str(row.name).to_string();
        let sample = documents
            .iter()
            .find(|(url, _)| table.matches(url).is_some_and(|r| r.name == name))
            .ok_or_else(|| format!("No cold sample for route {name}"))?;
        let runner =
            projection::boot(exact_plan::Plan::clone(plan), &sample.0).map_err(|d| d.message)?;
        let selected = selection(plan, &runner);
        let mut selected_plan = Plan::new(plan);
        let mut template_arms = selected.clone();
        if !literal_build {
            // Preserve the delivered request template addresses.
            for &(id, short_circuit) in name_guards(plan) {
                if short_circuit {
                    template_arms.remove(&(id as u32));
                }
            }
        }
        selected_plan.facts.route_arms = Some(template_arms);
        // Continuation templates need a target for every declared route-frame marker.
        if selected_plan.nodes.iter().any(|node| {
            crate::routes::entry_frame(&selected_plan, &node)
                && !included(&selected_plan, node.parent, node.arm)
        }) {
            return Ok(shells);
        }
        selected_plan
            .facts
            .authored_tab_keys
            .clone_from(&plan.facts.authored_tab_keys);
        let mut local = Census::default();
        local.length_stops = census.length_stops.clone();
        local.literal_regions = literal_build;
        local.member_tables = (!literal_build).then(String::new);
        local.row_markup.clone_from(&census.row_markup);
        local.mixed = true;
        local.scheme_cookie = census.scheme_cookie.clone();
        let mut page = projection::Page::default();
        crate::routes::script(&selected_plan, &mut page, &mut local)?;
        if !local.refusals.is_empty() {
            return Err(format!("Route {name} region: {:?}", local.refusals));
        }
        let view = &page.activation[page.activation_view.ok_or("selected route view")?];
        let helpers = page.view_helpers.definitions(false, false)?;
        let row_tables = crate::markup::row::tables(&mut local);
        let tables = local.member_tables.as_deref().unwrap_or_default();
        let code = &local.region_view_code;
        let view = format!("(()=>{{{tables}{row_tables}{helpers}{code}return ({view});}})()");
        templates.insert(name.clone(), chunk(&mut region_files, &view));
        selections.insert(name, selected);
    }
    let paths = if literal_build {
        let entries: Vec<_> = templates.iter().collect();
        format!("new Map({})", serde_json::to_string(&entries).unwrap())
    } else {
        serde_json::to_string(&templates).unwrap()
    };
    let mut hints = BTreeSet::new();
    let redirects = navigation(plan, &mut hints);
    let hints = if hints.is_empty() {
        BTreeSet::new()
    } else {
        crate::routes::hint_routes(plan, hints)?
    };
    let factory =
        crate::routes::select_template(include_str!("region-factory.js"), "redirect", redirects);
    let factory = crate::routes::select_template(&factory, "literal", literal_build);
    let factory: String = factory.lines().map(str::trim).collect();
    let view = if literal_build {
        literal::continuation_view(&paths, &factory)
    } else {
        let view = if active::walk(plan, codes_for(plan, true, &BTreeSet::new()))
            .iter()
            .any(|op| writes_router(plan, op))
        {
            // A routed press can reach a view that a link has not requested.
            format!("()=>{{const local=regionViews.get(routeTop()[1]);return local?local():({full_view})();}}")
        } else {
            "()=>{const name=routeTop()[1];if(!regionViews.has(name))throw Error('Region not loaded: '+name);return regionViews.get(name)();}".into()
        };
        format!("const regionPaths={paths},regionViews=new Map(),regionLoads=new Map();{factory}const view={view}")
    };
    let slots = resource::slots(plan);
    let excluded = if crate::routes::visit_state(plan) {
        crate::visit_writes::indices(plan, slots, &census.visit_excluded)?
    } else {
        Vec::new()
    };
    let mut live = String::new();
    for index in excluded {
        // The visit snapshot must still see the declaration.
        live.push_str(&format!("s{index}=regionState.slots[{index}]??s{index};"));
    }
    let rows = plan
        .routes
        .iter()
        .map(|r| {
            [
                serde_json::json!(plan.str(r.name)),
                serde_json::json!(plan.str(r.pattern)),
                serde_json::json!(r.notfound),
            ]
        })
        .collect::<Vec<_>>();
    let full_manifest = format!(
        "const regionPaths={paths},regionRows={};",
        quote_rows(&rows)
    );
    let mut press_manifest = None;
    let hints = hints
        .iter()
        .map(|name| &templates[name])
        .collect::<Vec<_>>();
    let hint_setup = if redirects && !hints.is_empty() {
        format!(
            "const hints=new Map();for(const path of {})if(path!==clickPath&&path!==sourcePath){{const hint=get(path);hint.catch(()=>{{}});hints.set(path,hint);}}",
            serde_json::to_string(&hints).unwrap()
        )
    } else {
        String::new()
    };
    let fallback = plan.routes.iter().any(|route| route.notfound);
    let mut cold_documents = Vec::new();
    let mut carries_timers = false;
    let joined = crate::routes::joined(plan);
    for (url, file) in documents {
        let Some(document) = scripts.get(file) else {
            continue;
        };
        let original = String::from_utf8(files[file].clone()).map_err(|e| e.to_string())?;
        let start = document
            .activation
            .start
            .checked_sub(document.shape_bytes)
            .ok_or("Document shape table range")?;
        let activation = start..document.activation.end;
        let before = &original[..start];
        let after = &original[document.activation.end..];
        let runner = projection::boot(exact_plan::Plan::clone(plan), url).map_err(|d| d.message)?;
        let Value::Record(fields) = top(plan, &runner)? else {
            return Err("region entry".into());
        };
        let name = fields
            .get(1)
            .and_then(Value::as_str)
            .ok_or("region name")?
            .to_string();
        let mut selected_plan = Plan::new(plan);
        selected_plan.facts.route_arms = Some(selections[&name].clone());
        selected_plan
            .facts
            .authored_tab_keys
            .clone_from(&plan.facts.authored_tab_keys);
        let dynamic_url = document.pattern_shell;
        let timers = cold_timers(&selected_plan, &runner, dynamic_url);
        let stack_views = stack_views(&selected_plan);
        // A shared address can settle a different entry than the baked panes.
        if !stack_views.is_empty() && (dynamic_url || !plan.query_params.is_empty()) {
            continue;
        }
        let needs_entry = needs_router(&selected_plan, &timers, &stack_views);
        if literal_build && (dynamic_url || needs_entry) {
            return Err("The document needs the full route entry".into());
        }
        if needs_entry {
            continue;
        }
        let press = links.get(file).is_some_and(|hrefs| {
            hrefs.iter().any(|href| {
                table
                    .matches_pattern(href)
                    .is_some_and(|route| route.name != name)
            })
        });
        let source = press.then(|| {
            press_manifest
                .get_or_insert_with(|| press_rows(plan, &templates, redirects))
                .sources[&name]
        });
        let emit_dynamic =
            |dynamic_url| dynamic(&selected_plan, &runner, dynamic_url, &timers, census, press);
        let cold = if dynamic_url {
            None
        } else {
            scalar::script(
                &selected_plan,
                &runner,
                !timers.is_empty(),
                Some(&document.sites),
                literal_build,
            )?
        };
        if cold.is_none() && !stack_views.is_empty() {
            continue;
        }
        if literal_build && cold.as_ref().is_some_and(String::is_empty) {
            return Err(format!(
                "A cold activation must keep the navigation door on route {name}"
            ));
        }
        let entry = cold_entry(press);
        let script = match cold {
            Some(js) if js.is_empty() && (stack_views.is_empty() || !press) => None,
            Some(js) => {
                let origin = crate::admission::clock::cold_origin(&selected_plan, &timers);
                Some(format!(
                    "<script>(()=>{{const r=document.currentScript.parentElement,regionState={{slots:[]{entry}}};{origin}{js}"
                ))
            }
            None => Some(emit_dynamic(dynamic_url)?),
        };
        if !literal_build
            && script.is_none()
            && !url.contains('?')
            && !plan.query_params.is_empty()
            && plan.routes.iter().any(|r| plan.str(r.pattern) == url)
        {
            let index = plan
                .routes
                .iter()
                .position(|r| plan.str(r.name) == name)
                .unwrap();
            let shell = format!("routes/{index}.html");
            let code = emit_dynamic(true)?;
            carries_timers |= !timers.is_empty();
            shells.push(shell.clone());
            files.insert(shell.clone(), original.clone().into_bytes());
            cold_documents.push((shell.clone(), activation.clone(), code, source, false));
            let mut rows: Vec<serde_json::Value> =
                serde_json::from_slice(&files["routes.json"]).map_err(|e| e.to_string())?;
            for row in rows
                .iter_mut()
                .filter(|r| r["pattern"] == *url && r["redirect"].is_null())
            {
                row["document"] = serde_json::json!(shell);
                row["sample_url"] = serde_json::json!(format!(
                    "{url}?{}=__exact_unpublished",
                    plan.str(plan.query_params[0].name)
                ));
            }
            rows.insert(
                0,
                serde_json::json!({"url":url,"document":file,"head_path":false}),
            );
            files.insert("routes.json".into(), serde_json::to_vec(&rows).unwrap());
        }
        if let Some(code) = script {
            carries_timers |= !timers.is_empty();
            // A dynamic URL prelude or split paint sheet already installs pane visibility rules.
            let needs_cover = joined
                && !document.covered
                && !dynamic_url
                && !(census.fragment.is_none() && crate::routes::split::selected(plan));
            cold_documents.push((file.clone(), activation, code, source, needs_cover));
        } else {
            files.insert(file.clone(), format!("{before}{after}").into_bytes());
        }
    }
    if !cold_documents.is_empty() {
        // Keep the original prelude when it serves every cold document.
        let keep_covering = document.edits.iter().any(|edit| edit.covering)
            && cold_documents.iter().all(|(_, _, _, _, needs)| *needs);
        let covering = !keep_covering && cold_documents.iter().any(|(_, _, _, _, needs)| *needs);
        let continuation = continuation(
            script,
            document,
            &view,
            &live,
            Handoff {
                literal_build,
                redirects,
                timers: carries_timers,
                covering,
                keep_covering,
            },
            plan.fetches.is_empty(),
        )?;
        let kernel = chunk(&mut region_files, &continuation);
        if literal_build && literal::overlaps(&region_files, files) {
            return Err("A generated region overlaps an authored artifact".into());
        }
        for (file, activation, mut code, source, needs_cover) in cold_documents {
            if covering && needs_cover {
                code.push_str("regionState.needsCover=true;");
            }
            let press = source.map(|row| (press_manifest.as_ref().unwrap(), row));
            let loader = loader(
                &kernel,
                &full_manifest,
                &hint_setup,
                press,
                fallback,
                redirects,
                literal_build,
            )?;
            let html = &mut files.get_mut(&file).ok_or("Missing cold document")?;
            html.splice(activation, format!("{code}{loader}}})();</script>").bytes());
        }
        census.regions = Some(serde_json::json!({"templates":&templates,"continuation":&kernel}));
        files.append(&mut region_files);
    }
    Ok(shells)
}

fn navigate_handlers<'a>(
    plan: &'a Plan<'_>,
) -> impl Iterator<Item = &'a exact_plan::HandlersRow> + 'a {
    plan.handlers
        .iter()
        .filter(|h| h.event == exact_plan::EventKind::Navigate)
}

pub(super) fn forwards_link(plan: &Plan, handler: &exact_plan::HandlersRow) -> bool {
    crate::expr::navigation_hints(
        &Plan::new(plan),
        plan.action(handler.action).body,
        handler.args.len,
        &mut BTreeSet::new(),
    )
}

fn navigation(plan: &Plan, hints: &mut BTreeSet<String>) -> bool {
    let scope = Plan::new(plan);
    let mut redirects = false;
    for handler in navigate_handlers(plan) {
        let body = plan.action(handler.action).body;
        if vm::instructions(plan.code(body))
            .flatten()
            .any(|op| writes_router(plan, &op))
        {
            redirects |= !crate::expr::navigation_hints(&scope, body, handler.args.len, hints);
        }
    }
    redirects
}

pub(crate) fn redirects(plan: &Plan) -> bool {
    navigation(plan, &mut BTreeSet::new())
}

pub(crate) fn continues(plan: &Plan, runner: &Runner<()>) -> Result<bool, String> {
    let mut selected = Plan::new(plan);
    selected.facts.route_arms = Some(selection(plan, runner));
    let timers = cold_timers(&selected, runner, false);
    let stack_views = stack_views(&selected);
    Ok(!stack_views.is_empty()
        || needs_router(&selected, &timers, &stack_views)
        || !scalar::script(&selected, runner, !timers.is_empty(), None, false)?
            .is_some_and(|js| js.is_empty()))
}

pub(crate) fn top(plan: &Plan, runner: &Runner<()>) -> Result<Value, String> {
    let routing = exact_runner::runner::routing(plan)
        .map_err(|e| format!("{e:?}"))?
        .ok_or("region router")?;
    let value = runner
        .slot(plan.str(plan.slots[routing.slot().0 as usize].name))
        .ok_or("region router value")?;
    routing
        .call(plan, Stdlib::Top, std::slice::from_ref(value))
        .ok_or("region top".into())
}

fn name_guards<'a>(plan: &'a Plan<'_>) -> &'a [(usize, bool)] {
    plan.facts.name_guards.get_or_init(|| {
        plan.regions
            .iter()
            .enumerate()
            .filter_map(|(id, r)| {
                if r.kind != RegionKind::When {
                    return None;
                }
                route_name_guard(plan, r.subject).map(|short_circuit| (id, short_circuit))
            })
            .collect()
    })
}

pub(crate) fn route_name_guard(plan: &Plan, code: Code) -> Option<bool> {
    // Route-name comparisons, booleans and their branches are invariant until
    // the cold session retires. Short-circuit and/or save an operand in a local.
    // Transitive derive reads must prove the same property.
    let ops = active::walk(plan, vec![code]);
    ops.iter()
        .all(|i| match i.op {
            Opcode::LoadSlot => plan.router.is_some_and(|r| r.0 == i.args[0] as u32),
            Opcode::Field => i.args[0] == 1,
            Opcode::Call => i.args[0] == Stdlib::Top as u64,
            Opcode::Str
            | Opcode::Bool
            | Opcode::LoadDerive
            | Opcode::Eq
            | Opcode::Ne
            | Opcode::Not
            | Opcode::BindLocal
            | Opcode::LoadLocal
            | Opcode::DropLocal
            | Opcode::Jump
            | Opcode::JumpIfFalse
            | Opcode::Return => true,
            _ => false,
        })
        .then(|| ops.iter().any(|i| i.op == Opcode::BindLocal))
}

pub(crate) fn selection(plan: &Plan, runner: &Runner<()>) -> BTreeMap<u32, usize> {
    let mut selected = BTreeMap::new();
    for &(id, _) in name_guards(plan) {
        // The cold entry has no component frames. Select only what it can prove.
        if let Ok(Value::Bool(value)) = evaluate(plan, runner, plan.regions[id].subject) {
            selected.insert(id as u32, usize::from(!value));
        }
    }
    selected
}
pub(crate) fn evaluate(plan: &Plan, runner: &Runner<()>, code: Code) -> Result<Value, String> {
    evaluate_with(plan, runner, code, None).map(|v| v.value)
}

fn evaluate_with(
    plan: &Plan,
    runner: &Runner<()>,
    code: Code,
    demand: Option<&dyn vm::Demand>,
) -> Result<vm::Outcome, String> {
    let slots = plan
        .slots
        .iter()
        .map(|s| {
            runner
                .slot(plan.str(s.name))
                .cloned()
                .ok_or("Region root state is absent")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let strings = vm::intern(plan);
    let derives = plan
        .derives
        .iter()
        .map(|d| runner.derive(plan.str(d.name)).cloned())
        .collect::<Vec<_>>();
    let routing = exact_runner::runner::routing(plan).map_err(|e| format!("{e:?}"))?;
    let env = vm::Env {
        demand,
        plan,
        strings: &strings,
        router: routing.as_deref(),
        lists: None,
        format: None,
        geometry: None,
        slots: &slots,
        derives: &derives,
        resources: (&[][..]).into(),
        params: &[],
        frames: &[],
        now_ms: 0.,
        pending_resources: (&[][..]).into(),
        current_resources: (&[][..]).into(),
        failed_resources: (&[][..]).into(),
        failed_why: (&[][..]).into(),
        pending_mutations: &[],
        failed_mutations: &[],
        store_dependent_derives: &[],
        store_dependent_resources: (&[][..]).into(),
    };
    vm::eval(plan.code(code), &env, &[]).map_err(|e| format!("Region evaluation: {e:?}"))
}

struct TimerReads;

impl vm::Demand for TimerReads {
    fn read(&self, _: vm::Read, _: &vm::Env<'_>) {}

    fn derive(&self, id: u32, env: &vm::Env<'_>, pc: usize) -> Result<vm::Outcome, vm::Trap> {
        let value = env.derives[id as usize]
            .clone()
            .ok_or(vm::Trap::Malformed { pc })?;
        Ok(vm::Outcome {
            value,
            ..Default::default()
        })
    }
}

// A pattern document knows its route name even when its parameters and query
// are supplied by the URL that opens it.
fn only_route_names(plan: &Plan, gate: Code, router: u64) -> bool {
    let is_top = |op: vm::Instruction| op.op == Opcode::Call && op.args[0] == Stdlib::Top as u64;
    let is_router = |op: vm::Instruction| op.op == Opcode::LoadSlot && op.args[0] == router;
    let is_name = |op: vm::Instruction| op.op == Opcode::Field && op.args[0] == 1;
    let instructions = |code| vm::instructions(plan.code(code)).map(Result::unwrap);
    let mut pending = vec![gate];
    let mut seen = BTreeSet::new();
    while let Some(body) = pending.pop() {
        if !seen.insert((body.offset, body.len)) {
            continue;
        }
        let mut ops = instructions(body).peekable();
        while let Some(op) = ops.next() {
            if is_router(op) && !(ops.next().is_some_and(is_top) && ops.next().is_some_and(is_name))
            {
                return false;
            }
            if op.op == Opcode::LoadDerive {
                let body = plan.derives[op.args[0] as usize].body;
                let mut derive = instructions(body);
                let projects_name = ops.peek().copied().is_some_and(is_name)
                    && derive.next().is_some_and(is_router)
                    && derive.next().is_some_and(is_top)
                    && derive.next().is_some_and(|op| op.op == Opcode::Return);
                if !projects_name {
                    pending.push(body);
                }
            }
        }
    }
    true
}

fn cold_timers(plan: &Plan, runner: &Runner<()>, dynamic_url: bool) -> Vec<usize> {
    if plan.timers.is_empty() {
        return Vec::new();
    }
    let varying_url = dynamic_url || !plan.query_params.is_empty();
    let mut waiting = plan
        .timers
        .iter()
        .enumerate()
        .map(|(i, t)| (i, false_gate_slots(plan, runner, t.gate, varying_url)))
        .collect::<Vec<_>>();
    let mut writers = written_slots(&active::walk(
        plan,
        node_codes(plan, true, &BTreeSet::new()),
    ));
    let mut live = vec![false; waiting.len()];
    // Only a timer reached from a true or unknown gate can write a slot.
    loop {
        let before = waiting.len();
        waiting.retain(|(i, reads)| {
            if reads
                .as_ref()
                .is_some_and(|reads| reads.is_disjoint(&writers))
            {
                return true;
            }
            let action = plan.action(plan.timers[*i].action);
            writers.extend(active::access(plan, action.body, Opcode::StoreSlot));
            live[*i] = true;
            false
        });
        if waiting.len() == before {
            break;
        }
    }
    live.into_iter()
        .enumerate()
        .filter_map(|(i, enabled)| enabled.then_some(i))
        .collect()
}

fn written_slots(ops: &[vm::Instruction]) -> BTreeSet<u32> {
    ops.iter()
        .filter(|op| op.op == Opcode::StoreSlot)
        .map(|op| op.args[0] as u32)
        .collect()
}

fn false_gate_slots(
    plan: &Plan,
    runner: &Runner<()>,
    gate: Code,
    varying_url: bool,
) -> Option<BTreeSet<u32>> {
    let result = evaluate_with(plan, runner, gate, Some(&TimerReads)).ok()?;
    if result.value != Value::Bool(false) {
        return None;
    }
    let router = plan.router.map(|id| u64::from(id.0));
    let stable_route = !varying_url || router.is_some_and(|id| only_route_names(plan, gate, id));
    let mut reads = BTreeSet::new();
    let mut track = |id| {
        if Some(id) == router {
            return stable_route;
        }
        reads.insert(id as u32);
        true
    };
    // Follow the loads the VM actually took through the guard. Settled derives
    // supply their values as usual and contribute their transitive dependencies.
    let known = result.reads.iter().all(|&(op, id)| match op {
        Opcode::LoadSlot => track(id),
        Opcode::LoadDerive => active::walk(plan, vec![plan.derives[id as usize].body])
            .iter()
            .all(|op| match op.op {
                Opcode::LoadSlot => track(op.args[0]),
                Opcode::LoadItem | Opcode::LoadIndex | Opcode::LoadBound | Opcode::LoadParam => {
                    false
                }
                Opcode::Call => op.args[0] != Stdlib::PerformanceNow as u64,
                _ => true,
            }),
        _ => false,
    });
    known.then_some(reads)
}

const LOADER: &str = include_str!("region-loader.js");
const PRESS_LOADER: &str = include_str!("region-press.js");
fn quote_rows(rows: &[[serde_json::Value; 3]]) -> String {
    crate::sanitize::escape_inline_script(&serde_json::to_string(rows).unwrap())
}

struct PressRows {
    manifest: String,
    sources: BTreeMap<String, usize>,
    aliases: bool,
    single: bool,
}

fn press_rows(plan: &Plan, templates: &BTreeMap<String, String>, redirects: bool) -> PressRows {
    let mut rows = Vec::new();
    let mut sources = BTreeMap::new();
    let mut addresses = BTreeMap::new();
    let routes = plan.routes.iter();
    let matching = routes.clone().filter(|route| !route.notfound);
    let fallback = routes.filter(|route| route.notfound).take(1);
    // Matching retains the declared order. Aliases share the first row for their address.
    for route in matching.chain(fallback) {
        let name = plan.str(route.name);
        let path = &templates[name];
        let parts = if route.notfound {
            serde_json::Value::Null
        } else {
            let parts: Vec<_> = plan
                .str(route.pattern)
                .split('/')
                .map(|part| (!part.starts_with(':')).then_some(part))
                .collect();
            serde_json::json!(parts)
        };
        let index = *addresses.entry(path).or_insert(rows.len());
        let address = if index == rows.len() {
            serde_json::json!(path)
        } else {
            serde_json::json!(index)
        };
        sources.insert(name.to_string(), index);
        rows.push([parts, address]);
    }
    let aliases = rows.len() > addresses.len();
    let rows = crate::sanitize::escape_inline_script(&serde_json::to_string(&rows).unwrap());
    PressRows {
        manifest: format!("{} rows={rows};", if redirects { "let" } else { "const" }),
        sources,
        aliases,
        single: addresses.len() == 1,
    }
}

fn loader_from(
    source: &str,
    kernel: &str,
    data: &str,
    hints: &str,
    source_row: Option<usize>,
    redirects: bool,
) -> Result<String, String> {
    let mut js = String::new();
    let mut rest = source;
    let kernel = resource::quote(kernel);
    let index = source_row.map(|i| i.to_string());
    let entry = index.as_deref().map(|i| ("/*region.source*/", i));
    let redirect_slots = [
        ("/*region.redirects*/", hints),
        (
            "/*region.hints*/",
            if hints.is_empty() { "" } else { ",hints" },
        ),
    ];
    for (slot, value) in std::iter::once(("/*region.data*/", data))
        .chain(entry.filter(|_| redirects))
        .chain(std::iter::once(("/*region.kernel*/", kernel.as_str())))
        .chain(entry.filter(|_| !redirects))
        .chain(redirects.then_some(redirect_slots).into_iter().flatten())
    {
        let (head, tail) = rest
            .split_once(slot)
            .filter(|_| source.matches(slot).count() == 1)
            .ok_or_else(|| format!("Region loader needs one {slot} slot in order"))?;
        js.push_str(head);
        js.push_str(value);
        rest = tail;
    }
    js.push_str(rest);
    Ok(js)
}

fn loader(
    kernel: &str,
    full_manifest: &str,
    hints: &str,
    press: Option<(&PressRows, usize)>,
    fallback: bool,
    redirects: bool,
    literal_build: bool,
) -> Result<String, String> {
    let single = !redirects && press.is_some_and(|(rows, _)| rows.single);
    let (template, manifest, source_row, aliases) = match press {
        Some((rows, index)) => (
            PRESS_LOADER,
            rows.manifest.as_str(),
            (!single).then_some(index),
            rows.aliases,
        ),
        None => (LOADER, full_manifest, None, false),
    };
    let source = loader_template(template, fallback, aliases, single, redirects);
    let source = crate::routes::select_template(&source, "literal", literal_build);
    let source: String = source.lines().map(str::trim).collect();
    let guard = if literal_build {
        literal::DOOR_GUARD
    } else {
        "if(!window.navigation)return;"
    };
    let mut js = guard.to_owned();
    if literal_build {
        js.extend(include_str!("literal-door.js").lines().map(str::trim));
    }
    js.push_str(&loader_from(
        &source, kernel, manifest, hints, source_row, redirects,
    )?);
    js.truncate(js.trim_end().len());
    if press.is_none() && literal_build {
        js.push_str(literal::DOOR_HANDLER);
    } else if press.is_none() {
        js.push_str("},handler(){if(!activate)throw Error('Region navigation needs precommit handlers');activate();}});};\nnavigation.addEventListener('navigate',regionDoor);");
    }
    js.push('\n');
    Ok(js)
}

fn loader_template(
    template: &str,
    fallback: bool,
    aliases: bool,
    single: bool,
    redirects: bool,
) -> String {
    let source = crate::routes::select_template(template, "fallback", fallback);
    let source = crate::routes::select_template(&source, "aliases", aliases);
    let source = crate::routes::select_template(&source, "single", single);
    crate::routes::select_template(&source, "redirect", redirects)
}

fn cold_entry(press: bool) -> &'static str {
    if press {
        ""
    } else {
        ",entry:location.pathname+location.search"
    }
}

fn dynamic(
    plan: &Plan,
    runner: &Runner<()>,
    dynamic_url: bool,
    timers: &[usize],
    census: &Census,
    press: bool,
) -> Result<String, String> {
    let mut cold_plan = exact_plan::Plan::clone(plan);
    cold_plan.timers = timers.iter().map(|&i| plan.timers[i].clone()).collect();
    let mut cold_plan = Plan::new(&cold_plan);
    cold_plan.facts.route_arms = plan.facts.route_arms.clone();
    cold_plan
        .facts
        .authored_tab_keys
        .clone_from(&plan.facts.authored_tab_keys);
    cold_plan.facts.cold_region = Some(crate::plan::ColdRegion {
        prelude: String::new(),
        has_url: dynamic_url || census.literal_regions,
        slots: Vec::new(),
    });
    let mut lowered = codes(&cold_plan);
    lowered.extend(resource::outlet_key(&cold_plan));
    // Validation can run an unread derive after a visible action writes one of its inputs.
    if crate::bindings::selection(&cold_plan).0 {
        for (id, derive) in cold_plan.derives.iter().enumerate() {
            if crate::derive::validates(&cold_plan, id as u32) {
                lowered.push(derive.body);
            }
        }
    }
    let has_url = dynamic_url
        || lowered
            .iter()
            .any(|&code| crate::url_inputs::reads(&cold_plan, code, false).is_some());
    // A literal region reads its address from its own opening, as its entry.
    let mut prelude = if dynamic_url || has_url && !census.literal_regions {
        format!(
            "{}let d;try{{d=routeURL(location.pathname+location.search,true);}}catch(refusal){{r.textContent=JSON.stringify(refusal);return;}}const routeTop=()=>[0,d.row.name,d.url,'',paramNames.map(n=>d.params[n]||''),''];let nav;",
            crate::routes::prelude(
                plan,
                false,
                census.fragment.is_none() && crate::routes::split::selected(plan),
            )
        )
    } else {
        let mut entry = String::new();
        exact_runner::instance::value_json(&top(plan, runner)?, &mut entry);
        let entry = crate::sanitize::escape_inline_script(&entry);
        if census.literal_regions {
            format!(
                "{}const routeEntry={entry};routeEntry[2]=coldAddress.url;const routeTop=()=>routeEntry;let nav;",
                literal::opening(plan)
            )
        } else {
            format!("const routeEntry={entry};const routeTop=()=>routeEntry;let nav;")
        }
    };
    prelude.push_str(&crate::admission::clock::cold_origin(plan, timers));
    let reached = active::walk(&cold_plan, lowered)
        .into_iter()
        .filter(|i| matches!(i.op, Opcode::LoadSlot | Opcode::StoreSlot))
        .map(|i| i.args[0] as u32)
        .filter(|id| Some(exact_plan::SlotsId(*id)) != plan.router)
        .collect::<BTreeSet<_>>();
    let cold = cold_plan.facts.cold_region.as_mut().unwrap();
    cold.prelude = prelude;
    cold.has_url = has_url || census.literal_regions;
    cold.slots = reached.into_iter().collect();
    let mut local = Census::default();
    local.length_stops = census.length_stops.clone();
    local.title.clone_from(&census.title);
    local.literal_regions = census.literal_regions;
    local.row_markup.clone_from(&census.row_markup);
    local.scheme_cookie.clone_from(&census.scheme_cookie);
    let mut page = projection::Page::default();
    crate::routes::script(&cold_plan, &mut page, &mut local)?;
    crate::control::activate(&cold_plan, &mut page)?;
    projection::nodes::runtime(&cold_plan, &mut page.activation, false)?;
    crate::markup::row::finish(&mut local, &mut page);
    if census.literal_regions && !local.refusals.is_empty() {
        return Err("A literal cold region did not emit".into());
    }
    let body = page
        .activation
        .strip_prefix("<script>(()=>{")
        .and_then(|s| s.strip_suffix("})();</script>"))
        .ok_or("cold region wrapper")?;
    let mut bridge = resource::slots(&cold_plan)
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let target = resource::slots(plan)
                .binary_search(id)
                .expect("cold slot belongs to the plan");
            format!("Object.defineProperty(regionState.slots,{target},{{get:()=>s{i}}});")
        })
        .collect::<String>();
    let mut retire = "hidden=true;".to_owned();
    if !timers.is_empty() {
        bridge.push_str(&crate::admission::clock::handoff(timers));
        retire.push_str("c.clear(h);");
    }
    if let Some(hooks) = &page.control_hooks {
        retire.push_str(hooks.retire());
    }
    let entry = cold_entry(press);
    Ok(format!(
        "<script>(()=>{{const regionState={{slots:[]{entry}}};{body}{bridge}regionState.retire=()=>{{{retire}r.removeEventListener('submit',regionState.submit);}};"
    ))
}

pub(crate) fn included(
    plan: &Plan,
    mut parent: Option<exact_plan::NodesId>,
    mut arm: Option<exact_plan::ArmsId>,
) -> bool {
    loop {
        while let Some(id) = arm {
            let region = plan.region(plan.arm(id).region);
            if !plan.baked_arm(id)
                || plan
                    .facts
                    .route_arms
                    .as_ref()
                    .and_then(|m| m.get(&plan.arm(id).region.0))
                    .is_some_and(|n| region.arms.iter().nth(*n) != Some(id))
            {
                return false;
            }
            arm = region.arm;
        }
        let Some(id) = parent else {
            return true;
        };
        let node = plan.node(id);
        parent = node.parent;
        arm = node.arm;
    }
}
pub(crate) fn handlers(plan: &Plan) -> Vec<exact_plan::EventKind> {
    plan.nodes
        .iter()
        .filter(|n| included(plan, n.parent, n.arm))
        .flat_map(|n| n.handlers.iter())
        .map(|h| plan.handler(h).event)
        .filter(|e| plan.facts.cold_region.is_none() || *e != exact_plan::EventKind::Navigate)
        .collect()
}
pub(crate) fn handler_count(plan: &Plan) -> usize {
    let count = &plan.facts.route_handlers;
    *count.get_or_init(|| handlers(plan).len())
}
pub(crate) fn codes(plan: &Plan) -> Vec<Code> {
    codes_for(plan, plan.facts.cold_region.is_some(), &BTreeSet::new())
}

fn codes_for(plan: &Plan, cold: bool, stack_views: &BTreeSet<usize>) -> Vec<Code> {
    let mut codes = node_codes(plan, cold, stack_views);
    if cold {
        codes.extend(
            plan.timers
                .iter()
                .flat_map(|timer| timer_codes(plan, timer)),
        );
    }
    codes
}

fn timer_codes(plan: &Plan, timer: &exact_plan::TimersRow) -> [Code; 3] {
    [timer.gate, timer.key, plan.action(timer.action).body]
}

fn node_codes(plan: &Plan, cold: bool, stack_views: &BTreeSet<usize>) -> Vec<Code> {
    let mut codes = Vec::new();
    for n in plan
        .nodes
        .iter()
        .filter(|n| included(plan, n.parent, n.arm))
    {
        codes.extend(n.bindings.iter().map(|b| plan.binding(b).expr));
        for h in n
            .handlers
            .iter()
            .map(|h| plan.handler(h))
            .filter(|h| !cold || h.event != exact_plan::EventKind::Navigate)
        {
            codes.push(plan.action(h.action).body);
            codes.extend(h.args.iter().map(|a| plan.arg(a).expr));
        }
    }
    for (id, region) in plan.regions.iter().enumerate() {
        if included(plan, region.parent, region.arm) {
            if !stack_views.contains(&id)
                && !plan
                    .baked_arms()
                    .contains_key(&exact_plan::RegionsId(id as u32))
            {
                codes.push(region.subject);
            }
            codes.push(region.key);
        }
    }
    codes
}

#[test]
fn seeded_continuation_template_refuses_missing_or_duplicate_points() {
    let point = "routeInput(destination,owner);";
    assert!(Edit::template(0, point, point, "elsewhere();").is_ok());
    for seed in [String::new(), point.repeat(2)] {
        let error = Edit::template(0, &seed, point, "elsewhere();")
            .err()
            .unwrap();
        assert!(error.contains(point));
    }
}

#[test]
fn seeded_region_loader_refuses_missing_and_duplicate_hooks() {
    for (press, single) in [(false, false), (true, false), (true, true)] {
        for redirects in [false, true] {
            let template = if press { PRESS_LOADER } else { LOADER };
            let single = single && !redirects;
            let source = loader_template(template, true, press, single, redirects);
            let author_text = "/*region.kernel*//*region.data*//*region.redirects*//*region.hints*//*region.source*/";
            let source_row = (press && !single).then_some(0);
            assert!(loader_from(
                &source,
                "/kernel.js",
                author_text,
                "",
                source_row,
                redirects
            )
            .unwrap()
            .contains(author_text));
            for marker in ["/*region.kernel*/", "/*region.data*/"]
                .into_iter()
                .chain(source_row.map(|_| "/*region.source*/"))
                .chain(
                    redirects
                        .then_some(["/*region.redirects*/", "/*region.hints*/"])
                        .into_iter()
                        .flatten(),
                )
            {
                for value in [String::new(), marker.repeat(2)] {
                    assert!(loader_from(
                        &source.replace(marker, &value),
                        "/kernel.js",
                        "",
                        "",
                        source_row,
                        redirects
                    )
                    .is_err());
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "regions_continuation_tests.rs"]
mod continuation_tests;

#[cfg(test)]
#[path = "regions_tests.rs"]
mod tests;
