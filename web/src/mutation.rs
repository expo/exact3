//! Transactional mutation lowering, compared with the runner (LLP 1172.011 E10).
use crate::plan::Plan;
use crate::{
    census::Census,
    projection::Page,
    resource::{decode, expr, quote, slots, view},
    window_mode,
};
use exact_plan::bytecode::instructions;
use exact_plan::{Opcode, TypeKind};
type Checked<T> = Result<T, String>;

const COLD_TRANSPORT_MIN_VIEW_ROWS: usize = 1200;

pub(crate) fn script(
    plan: &Plan,
    page: &mut Page,
    census: &mut Census,
    development: bool,
    authored: Option<&Plan>,
) -> Checked<()> {
    use crate::active::events;
    crate::commands::share_dialog_copies(plan, authored)?;
    plan.facts
        .length_stops
        .get_or_init(|| census.length_stops.clone());
    let plan_hover = events::hover(authored.unwrap_or(plan));
    let popovers = crate::commands::popovers(authored.unwrap_or(plan), census.fragment.is_some());
    let cold = plan.facts.cold_region.is_some();
    let detached = census.literal_regions && !census.split_regions;
    let kinds = if cold {
        crate::regions::handlers(plan)
    } else {
        events::kinds(plan)
    };
    let hover = kinds.contains(&exact_plan::EventKind::Hover);
    let retire = if cold { hover } else { plan_hover };
    let no_requests =
        plan.fetches.is_empty() && plan.resources.is_empty() && plan.mutations.is_empty();
    if let Some(why) = crate::admission::auth::refusal(plan, census, true) {
        return Err(why.into());
    }
    let deferred_local = census.split_regions && !cold && no_requests;
    let local = deferred_local
        || crate::list_window::enabled(plan) && no_requests && plan.timers.is_empty() && !cold
        || ((!development || crate::window_mode::enabled(plan) && plan.axes.len() == 1)
            && (crate::projection::nodes::controlled(plan)
                || plan.facts.local_style_turn()
                || crate::mode::retained(plan))
            && !crate::commands::enabled(plan)
            && plan.router.is_none_or(|router| {
                plan.facts.local_style_turn()
                    && !crate::routes::enabled(plan)
                    && unread_router(plan, router)
            })
            || crate::commands::selected(plan).scheme && !crate::commands::browser(plan)
            || plan_hover)
            && no_requests
            && (plan.timers.is_empty() || plan_hover)
            && !cold;
    if census.split_regions && local {
        local_request_rows(plan)?;
    }
    if !development
        && plan.router.is_some()
        && !crate::routes::stateful(plan)
        && !crate::resource::sources::platforms(plan)
        && !local
    {
        return Err("mutation routes".into());
    }
    let mut reply_source = false;
    for action in &plan.actions {
        let ops = instructions(plan.code(action.body))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("{e:?}"))?;
        let sends = ops.iter().any(|i| i.op == Opcode::Send);
        reply_source |= sends;
        if sends
            && ops.iter().any(|i| {
                i.op == Opcode::StoreSlot
                    && plan.mutations.iter().any(|m| m.slot.0 == i.args[0] as u32)
            })
        {
            return Err(
                "mutation actions cannot mix sends and mutation assignments; put the assignment in a separate action"
                    .into(),
            );
        }
    }
    let (derives, bindings) = crate::bindings::selection(plan);
    plan.facts.derive_cache.set(derives);
    plan.facts
        .binding_graph
        .set(bindings || crate::resource::sources::platforms(plan) || crate::mode::retained(plan));
    let instances = crate::bindings::scoped(plan)
        || authored.map_or_else(
            || {
                plan.slots
                    .iter()
                    .any(|s| s.owner.is_some() && crate::resource::sources::delayed(plan, s))
            },
            crate::routes::expanded,
        );
    let instance_slots = crate::routes::InstanceSlots::select(plan, development, instances)?;
    let flat = plan.facts.cold_region.is_none()
        && !crate::regions::eligible(plan)
        && plan.regions.iter().any(|r| {
            crate::regions::included(plan, r.parent, r.arm)
                && (r.kind != exact_plan::RegionKind::When
                    || crate::routes::joined(plan)
                    || plan.facts.binding_graph.get())
        });
    plan.facts.flat_view.set(flat);
    let reached = slots(plan);
    if let Some(continuation) = authored.filter(|original| original.facts.cold_region.is_some()) {
        if reached != slots(continuation) {
            return Err("Cold entry and continuation have different slot layouts".into());
        }
    }
    let emitted_start = census.emitted_handlers;
    let mut controls = crate::control::Hooks::for_plan(
        authored.unwrap_or(plan),
        plan,
        retire,
        census.fragment.is_some(),
    );
    controls.continuation = census.split_regions;
    controls.presses = page.cold.ordered();
    controls.cold_ime = page.cold.reader;
    if !census.split_regions {
        controls.fresh_only(page.cold_control.is_some(), page.cold);
    }
    controls.adopt_discrete = page.cold.discrete && !controls.activates_early();
    use crate::regions::Edit;
    let mut js = crate::expr::SCRIPT_START.to_owned();
    const ROOT: &str = "const r=document.currentScript.parentElement;";
    // A data split activation runs as a module, which has no current script.
    let data_module = census.data_regions && !cold;
    let module_url = data_module
        || plan
            .facts
            .cold_region
            .as_ref()
            .is_some_and(|cold| cold.module_url);
    let remove = if module_url {
        "regionScript.remove();"
    } else {
        "document.currentScript.remove();"
    };
    if census.split_regions {
        page.region_edits
            .push(Edit::at(js.len(), ROOT, Some(String::new())));
    }
    js.push_str(if module_url {
        "const r=regionScript.parentElement;"
    } else {
        ROOT
    });
    if let Some(drag) = crate::height_drag::selected(plan) {
        page.drag_style = drag.style()?;
        drag.script(&mut js);
    }
    let launch = !page.request_head.sources.is_empty();
    let routed = plan.router.is_some()
        && (development || crate::routes::enabled(plan))
        && plan.facts.cold_region.is_none();
    let kept_windows = if routed {
        crate::list_window::kept_ports(
            plan,
            crate::resource::repeat_keys_qualified(plan, instances),
        )
    } else {
        None
    };
    // Count the authored view before launch sharing and mode-specific lowering.
    let shell = authored.unwrap_or(plan);
    let startup = routed
        && page.initial_read
        && !crate::resource::sources::platforms(plan)
        && shell.nodes.len()
            + shell.regions.len()
            + shell.arms.len()
            + shell
                .bindings
                .iter()
                .filter(|b| !crate::projection::props::hatch(b))
                .count()
            >= COLD_TRANSPORT_MIN_VIEW_ROWS;
    page.startup_boundary = startup;
    if launch {
        js.push_str(&crate::routes::requests::attach_launch(startup));
        if development {
            js.push_str("r.routeRequestWork=launch.work;");
        }
    }
    js.push_str(&page.cold.activation());
    let restore_controls = startup && controls.restores_at_startup();
    controls.startup_restore = restore_controls;
    let bootstrap = controls.bootstrap(startup, page.cold.actions() && page.cold.choice_reader)?;
    if census.split_regions && !controls.retire().is_empty() {
        page.region_edits.push(Edit::template(
            js.len(),
            &bootstrap,
            "r.addEventListener('input',controlObserve,true);",
            "regionListen(r,'input',controlObserve,true);",
        )?);
    }
    if census.split_regions && controls.change {
        page.region_edits.push(Edit::template(
            js.len(), &bootstrap, "const controlOffers=r._controlOffers??=new Set();",
            "const controlOffers=r._controlOffers??new Set();regionSetup.push(()=>{r._controlOffers??=controlOffers;});",
        )?);
    }
    js.push_str(&bootstrap);
    let shape_start = js.len();
    let shapes = plan
        .facts
        .shapes
        .get_or_init(|| crate::shapes::Shapes::select(plan, census));
    let remove_script = page.cold.actions() || crate::projection::nodes::controlled(plan);
    if remove_script {
        if census.split_regions {
            page.region_edits
                .push(Edit::at(js.len(), remove, Some(String::new())));
        }
        js.push_str(remove);
    }
    if development {
        js.push_str(if crate::resource::sources::platforms(plan) {
            "const $work={derives:{},bindings:0,writes:0,parses:0,turns:0,leafWork:0,rowVisits:0,patchRows:0,domScans:0};r.turnWork=$work;"
        } else {
            "const $work={derives:{},bindings:0,writes:0,parses:0,turns:0,leafWork:0};r.turnWork=$work;"
        });
    }
    let maximum_start = js.len();
    let visit = routed && crate::routes::visit_state(plan);
    let excluded = if visit {
        crate::visit_writes::indices(authored.unwrap_or(plan), reached, &census.visit_excluded)?
    } else {
        Vec::new()
    };
    let visit_bounds = if visit && !plan.list_maxima.is_empty() {
        crate::list_maximum::visit(plan, reached, &excluded)
    } else {
        String::new()
    };
    if visit {
        plan.facts.visit_restored_slots.replace(
            reached
                .iter()
                .copied()
                .enumerate()
                .filter_map(|(index, slot)| excluded.binary_search(&index).is_err().then_some(slot))
                .collect(),
        );
    }
    if let Some(cold) = &plan.facts.cold_region {
        js.push_str(&cold.prelude);
    }
    if routed {
        let split_active = crate::routes::split::active(plan, census);
        let cover = crate::output::covering_script_if(
            crate::routes::joined(plan) && !page.covered && !split_active,
        );
        if census.split_regions && !cover.is_empty() {
            page.region_edits.push(Edit::covering(js.len(), &cover));
        }
        js.push_str(&cover);
        if !launch && !census.region_template {
            if census.shared_region_url {
                page.region_edits.push(Edit::route_url(js.len()));
            } else {
                js.push_str(&crate::routes::prelude(plan, true, split_active));
            }
        }
        plan.facts.embed_non_doc.set(
            census
                .embed
                .as_ref()
                .is_some_and(|e| e.history != crate::route_embed::HistoryMode::Document),
        );
        let session = crate::routes::session(
            plan,
            deferred_local,
            false,
            startup,
            kept_windows.unwrap_or_default(),
        )?;
        if census.split_regions {
            let continuation = crate::routes::session(
                plan,
                deferred_local,
                true,
                false,
                kept_windows.unwrap_or_default(),
            )?;
            page.region_edits
                .push(Edit::at(js.len(), &session, Some(continuation)));
        }
        js.push_str(&session);
    }
    for (i, id) in reached.iter().enumerate() {
        census.record(format!("slot {id}"), "script");
        let init = crate::resource::sources::initial(plan, *id, census);
        let declaration = format!("let s{i}={init};");
        if census.split_regions && excluded.binary_search(&i).is_err() {
            page.region_edits.push(Edit::at(
                js.len(),
                &declaration,
                Some(format!(
                    "let s{i}=Object.hasOwn(regionState.slots,{i})?regionState.slots[{i}]:{init};"
                )),
            ));
        }
        js.push_str(&declaration);
    }
    let initializers = crate::resource::sources::root_initializers(plan, census);
    let late = initializers.is_some();
    if let Some(initializers) = initializers {
        js.push_str(&initializers);
    }
    let values = (0..reached.len())
        .map(|i| format!("s{i}"))
        .collect::<Vec<_>>()
        .join(",");
    js.push_str(&format!(
        "const read=()=>[{values}],restore=v=>{{[{values}]=v}},writes=[{}];",
        reached
            .iter()
            .map(|id| plan
                .mutations
                .iter()
                .position(|m| m.slot.0 == *id)
                .map_or("-1".into(), |i| i.to_string()))
            .collect::<Vec<_>>()
            .join(",")
    ));
    if crate::resource::sources::extended(plan) {
        js.push_str(&crate::resource::sources::helpers(plan));
    }
    js.push_str("function applyWrite(i,v){const a=read();a[i]=v;restore(a);if(writes[i]>=0){const m=mutations[writes[i]];m.failure=null;if(m.mode==='newest'){if(m.active.length)ended.add(writes[i]);m.active=[];}}}");
    if visit {
        js.push_str(&crate::routes::visit_runtime(
            &excluded,
            reached.len(),
            development,
            &visit_bounds,
        ));
    }
    js.push_str("const sources=[");
    for (index, f) in plan.fetches.iter().enumerate() {
        if page.request_head.sources.contains(&index) {
            js.push_str(&format!("formatters[{index}]"));
        } else {
            js.push_str(&crate::admission::auth::factory(plan, f, request(plan, f)?));
        }
        js.push(',');
    }
    js.push_str("],resources=[");
    for (i, row) in plan.resources.iter().enumerate() {
        if crate::resource::sources::platform(plan, row) {
            js.push_str(&crate::resource::sources::platform_row(plan, row)?);
            js.push(',');
            census.record(format!("resource {i}"), "script");
            continue;
        }
        if crate::world::resource(plan, row) {
            js.push_str(&crate::world::resource_row(plan, row)?);
            js.push(',');
            census.record(format!("resource {i}"), "script");
            continue;
        }
        reply_source = true;
        if crate::resource::sources::keyed(plan) {
            js.push_str(&crate::resource::sources::keyed_row(plan, row)?);
            js.push(',');
            census.record(format!("resource {i}"), "script");
            continue;
        }
        let initial = crate::resource::sources::resource(plan, row)?;
        let source = plan
            .fetches
            .iter()
            .position(|f| plan.str(plan.sources[f.source.0 as usize].name) == plan.str(row.source))
            .ok_or("mutation refresh needs a declared source")?;
        let args = crate::resource::sources::arguments(plan, row)?;
        let gates = row
            .gate
            .iter()
            .map(|a| expr(plan, plan.arg(a).expr))
            .collect::<Checked<Vec<_>>>()?;
        js.push_str(&format!("{{value:{},pending:false,failed:false,failure:null,active:null,gate:{},request:()=>requestFor({source},[{args}]),decode:v=>{},source:{},origin:{}}},",initial,resource_gate(&gates,&initial),crate::admission::auth::seen(plan,row,decode(plan,row.ty,&crate::resource::sources::selected(plan,plan.fetches[source].pointer,"v"),Some(plan.str(row.name)))?),quote(plan.str(row.source)),quote(plan.str(plan.fetches[source].origin))));
        let key = format!("resource {i}");
        if !census.drops(&key) {
            census.record(key, "script");
        }
    }
    js.push_str("],mutations=[");
    for (mutation_id, row) in plan.mutations.iter().enumerate() {
        let slot = reached
            .binary_search(&row.slot.0)
            .map_err(|_| "mutation slot")?;
        let refresh = &plan.mutation_refreshes
            [row.refreshes.start as usize..(row.refreshes.start + row.refreshes.len) as usize];
        js.push_str(&format!("{{get value(){{return s{slot}}},set value(v){{s{slot}=v}},mode:{},pending:false,failure:null,active:[],waiting:[],then:{},due:Infinity,next:Infinity,stalled:null,concluded:0,refresh:[{}],decode:v=>{}}},",quote(match row.mode {exact_plan::MutationMode::Newest=>"newest",exact_plan::MutationMode::Queue=>"queue",_=>"parallel"}),row.then.map(|id| { let body=census.expression(plan,plan.action(id).body,&crate::expr::Scope::default(),&format!("mutation:{mutation_id}")); format!("({})=>{{{body}}}", crate::window_mode::argument(plan)) }).unwrap_or("null".into()),refresh.iter().map(|r|r.resource.0.to_string()).collect::<Vec<_>>().join(","),decode(plan,row.ty,"v",Some(plan.str(row.name)))?));
    }
    if crate::routes::joined(plan) {
        js.push_str(if crate::expr::indexed(plan) {
            "];const k='';const items=[];const indices=[];"
        } else {
            "];const k='';const items=[];"
        });
    } else {
        js.push_str("];const k='';");
    }
    if routed && !plan.route_guards.is_empty() {
        js.push_str(&crate::routes::emit_guards(plan, &reached)?);
        if !startup {
            js.push_str("routeGuardEnforce();");
        }
    }
    plan.facts.view_each.set(false);
    plan.facts.covered_regions.set(false);
    plan.facts.member_collection.set(false);
    plan.facts.member_version.set(false);
    plan.facts.visit_resource_inputs.set(false);
    let head_helpers = plan.facts.expr_helpers.take();
    census.mode_children = false;
    census.list_windows = Default::default();
    let view = view(plan, None, None, census, instances);
    page.view_helpers = plan.facts.expr_helpers.get();
    plan.facts
        .expr_helpers
        .set(head_helpers.union(page.view_helpers));
    census.emitted_component_defs.clear();
    let view_functions = census.view_functions.take();
    let mut view = view?;
    let mut head = std::mem::take(&mut js);
    if !startup || !plan.mutations.is_empty() {
        js.push_str(&format!(
            "const sourceNames=[{}],origins=[{}];",
            plan.fetches
                .iter()
                .map(|f| quote(plan.str(plan.sources[f.source.0 as usize].name)))
                .collect::<Vec<_>>()
                .join(","),
            plan.fetches
                .iter()
                .map(|f| quote(plan.str(f.origin)))
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    let (range_validation, derive_validation, boot_validation) = if plan.facts.derive_cache.get() {
        crate::derive::validation(plan)?
    } else {
        Default::default()
    };
    js.push_str(&range_validation);
    // The resident browser helper reads the cause on the host wire.
    let reply_cause = development && census.session_selection && reply_source;
    let runtime = if plan.facts.cold_region.is_some() {
        include_str!("region-turn.js").to_owned()
    } else {
        let template = reply_recovery(include_str!("mutation.js"), reply_source, reply_cause)?;
        let template = crate::resource::request_mount(&template, plan)?;
        let template = crate::commands::turn_template(plan, &template, popovers)?;
        let template = late_checkpoint(&template, late)?;
        transaction_with_requests(
            &template,
            local,
            launch,
            startup.then_some(crate::routes::requests::Startup {
                development,
                mutations: !plan.mutations.is_empty(),
            }),
            crate::resource::sources::extended(plan),
            crate::resource::sources::keyed(plan),
            plan.facts
                .drawings
                .enabled()
                .then(|| crate::drawing::runtime(&plan.facts.drawings))
                .as_deref()
                .map(|runtime| (runtime, crate::viewport_list::enabled(plan))),
        )?
    };
    let runtime = crate::bindings::cache_turn(plan, &runtime, instances && !cold)?;
    let focus = crate::commands::selected(plan).focus;
    let shaped = plan
        .view_nodes()
        .any(|(site, _)| shapes.site(site).is_some());
    let mut adopt_site = page.cold.bind_action(plan, shaped);
    if !controls.ordinary && controls.activates_early() {
        crate::control::admission::writer();
        adopt_site.push_str("if(row.control)controlRow(node,row,false,true);");
    } else if !controls.ordinary && controls.adopt_discrete {
        crate::control::admission::writer();
        adopt_site.push_str("if(row.control===1)controlRow(node,row,false);");
    }
    if focus {
        adopt_site.push_str("rememberFocusRow(node,row);");
    }
    if plan.facts.worlds.enabled() {
        adopt_site.push_str("if(row.world)worldMount(node,row.world);");
    }
    if controls.ordinary && restore_controls {
        adopt_site.push_str(
            "if(controlRestored&&row.control)controlRestored.set(node,controlRead(node));",
        );
    }
    adopt_site.push_str(if census.session_selection {
        concat!(
            "if(node.localName!==row.tag||node.dataset.testid!==row.attrs['data-testid'])hostAdoptionAgrees=false;",
            "if(row.attrs['data-site']!==undefined){",
            "if(hostAdoptionAgrees)node.dataset.site=row.attrs['data-site'];",
            "if(node._hostStyleOwner===undefined)node._hostStyleOwner=hostStyleOwner;}"
        )
    } else if development {
        concat!(
            "if(node.localName!==row.tag||node.dataset.testid!==row.attrs['data-testid'])hostAdoptionAgrees=false;",
            "if(hostAdoptionAgrees){if(row.attrs['data-site']!==undefined)node.dataset.site=row.attrs['data-site'];}"
        )
    } else {
        ""
    });
    let adopt_rows = crate::viewport_list::adopt_rows(plan, development, startup);
    // Metadata lives in the document head. It has no cold child in the keyed pane.
    let adopt_rows = if (page.cold_control == Some(true) || page.cold.actions())
        && crate::head::enabled(plan)
    {
        format!("if(parent.children.length!==rows.length)rows=rows.filter(row=>!row.attrs?.['data-head']);{adopt_rows}")
    } else {
        adopt_rows.into()
    };
    let runtime = crate::control_emission::parts(
        &runtime,
        &[
            ("adopt-rows", &adopt_rows),
            (
                "window-adopt",
                if page.window_baked {
                    "&&row.windowPitch===undefined"
                } else {
                    ""
                },
            ),
            ("adopt-site", &adopt_site),
        ],
    )?;
    let runtime = runtime.replace(
        "/*finite*/",
        if crate::resource::guarded(plan, None) {
            include_str!("finite.js")
        } else {
            ""
        },
    );
    let runtime = if routed {
        route_turn(plan, runtime, visit, local)?
    } else {
        runtime
    };
    let has_guards = routed && !plan.route_guards.is_empty();
    let has_settled_guards = has_guards && plan.route_hold_slot().is_some();
    let has_split_push = routed && !plan.route_splits.is_empty();
    let runtime = runtime
        .replace(
            "/*guard.enforce*/",
            if has_guards {
                "routeGuardEnforce();"
            } else {
                ""
            },
        )
        .replace(
            "/*guard.settled*/",
            if has_settled_guards {
                "routeSettled.add(entry.resource);"
            } else {
                ""
            },
        )
        .replace(
            "/*split-push.save*/",
            if has_split_push {
                "splitPush:routeSplitPush,"
            } else {
                ""
            },
        )
        .replace(
            "/*split-push.restore*/",
            if has_split_push {
                "routeSplitPush=saved.splitPush;"
            } else {
                ""
            },
        );
    let runtime = runtime.replace("/*route.prepare*/", "");
    let window_pins = census.mode_children && crate::window_mode::managed_pins(plan);
    let runtime = crate::window_mode::turn(plan, runtime, window_pins)?;
    let runtime = crate::leaf_updates::turn(plan, runtime)?;
    let runtime =
        crate::active::events::replace_once(&runtime, "/*turn.validate*/", &derive_validation)?;
    let runtime = if development {
        crate::turn_work::instrument(&runtime)?
    } else {
        runtime.replace(",capabilities=[],work=[],cancelled=[],deliveries=[]", "")
            .replace("capabilities.push(capability);", "")
            .replace("cancelled.push(entry.capability.ticket);", "")
            .replace("work.push({ticket,forced,method:request.method,url:request.url,body:request.body,headers:request.headers});", "")
            .replace("deliveries.push({ticket:capability.ticket,kind:reply.kind||'Response',verdict:result});", "")
            .replace("function complete(capability,reply){const result=deliver(capability,reply);return result;}", "const complete=deliver;")
            .replace("defer=false,", "").replace("defer?'Accepted':", "").replace("hidden||defer||pumping", "hidden||pumping")
    };
    let numeric = plan.fetches.iter().any(|f| {
        plan.sources[f.source.0 as usize]
            .params
            .iter()
            .any(|p| plan.type_(plan.source_params[p.0 as usize].ty).kind == TypeKind::Number)
    });
    let runtime = if crate::resource::guarded(plan, None) && numeric {
        runtime
    } else {
        runtime.replace("args.forEach(finite);", "")
    };
    let blur = retire && kinds.contains(&exact_plan::EventKind::Blur);
    let runtime = crate::active::events::retirement_turn(
        runtime,
        hover,
        blur,
        crate::commands::transactional(plan),
    )?;
    let runtime = crate::commands::scheme_turn(plan, runtime, census.scheme_cookie.as_ref())?;
    let runtime = crate::number_rows::wire(plan, runtime, true)?;
    let runtime = crate::commands::wire(plan, runtime, development, popovers)?;
    let delivery = !cold && !local;
    let runtime = if delivery {
        crate::resource::sources::wire(plan, runtime, &instance_slots, late)?
    } else {
        runtime
    };
    let runtime = crate::world::wire(plan, runtime, delivery)?;
    let runtime =
        crate::admission::clock::wire(plan, runtime, delivery, census.split_regions && !cold)?;
    let runtime =
        if !plan.facts.derive_functions.borrow().is_empty() && plan.facts.cold_region.is_none() {
            crate::active::events::replace_once(&runtime, crate::derive::equality(), "")?
        } else {
            runtime
        };
    let definitions = if plan.facts.derive_functions.borrow().is_empty() {
        String::new()
    } else {
        format!(
            "{}{}{}",
            crate::derive::equality(),
            crate::derive::runtime(
                crate::bindings::scoped(plan),
                plan.facts.covered_regions.get()
            )?,
            plan.facts
                .derive_functions
                .borrow()
                .values()
                .cloned()
                .collect::<String>()
        )
    };
    if plan.facts.binding_graph.get() {
        if flat {
            js.push_str("const cacheEqual=(a,b)=>Object.is(a,b)||(Array.isArray(a)&&Array.isArray(b)&&shapeSameInputs(a,b));");
        } else {
            js.push_str(crate::bindings::EQUALITY);
        }
        let scoped = crate::bindings::scoped(plan);
        let bindings = crate::shapes::kept(plan, crate::bindings::runtime(scoped)?, scoped)?;
        let bindings = crate::bindings::cache_runtime(plan, bindings)?;
        js.push_str(&crate::leaf_updates::runtime(plan, bindings)?);
    }
    let runtime = if plan.facts.binding_graph.get() {
        crate::bindings::rollback(&runtime, plan.facts.cold_region.is_some())?
    } else {
        runtime
    };
    js.push_str(&crate::world::runtime(plan));
    js.push_str(&crate::modules::runtime(plan));
    js.push_str(&crate::motion::runtime(plan));
    js.push_str(&runtime);
    if plan.facts.cold_region.is_none() || plan.facts.view_each.get() {
        let each = crate::resource::RUNTIME
            .lines()
            .find(|s| s.starts_with("function each("))
            .ok_or("Restore the keyed row runtime")?;
        let named = flat && (plan.facts.view_each.get() || crate::viewport_list::enabled(plan));
        js.push_str(&crate::resource::each_runtime(plan, each, named)?);
        js.push('\n');
    }
    let viewport_lists = crate::viewport_list::enabled(plan);
    let mode_sheet = census.fragment.is_some() && !census.mode_css.is_empty() && !viewport_lists;
    if mode_sheet {
        js.push_str("const modeSheet=Array.from(r.children).findLast(n=>n.matches('style[data-exact-mode-sheet]'));");
    }
    let count_platform = development && crate::resource::sources::platforms(plan);
    let count_scans = count_platform && !viewport_lists;
    let pins = match (census.mode_children, window_pins) {
        (false, _) => "",
        (true, true) => "if(row.pins||row.mode)pinChildren(node,row);",
        (true, false) => "if(row.pins)pinChildren(node,row);",
    };
    let inert = if crate::routes::joined(plan) {
        if controls.change {
            "if(row.inert!==undefined){const inert=!!row.inert||row.attrs.inert==='';if(node.inert!==inert){node.inert=inert;if(node.inert)controlInside(node,controlEnd);}}"
        } else if plan.facts.binding_graph.get() {
            "if(row.inert!==undefined){const inert=!!row.inert||row.attrs.inert==='';if(node.inert!==inert)node.inert=inert;}"
        } else {
            "if(row.inert!==undefined)node.inert=!!row.inert||row.attrs.inert==='';"
        }
    } else {
        ""
    };
    // Retained hover targets keep their listener table when the full session takes over.
    let multi = if cold && !plan_hover {
        census.events_multiple
    } else {
        events::multiple(plan)
    };
    let retire_events = if retire { "retireEvents(node);" } else { "" };
    let retire_pins = if window_pins { "dropPins(node);" } else { "" };
    let retire_worlds = if plan.facts.worlds.enabled() {
        "worldUnmount(node);"
    } else {
        ""
    };
    let drawing = plan.facts.drawings.enabled();
    let retire_row = format!("{retire_pins}{retire_events}{retire_worlds}");
    let retire_window = if census.list_windows.enabled() {
        "windowDropTree(node);"
    } else {
        ""
    };
    let remove_tree = format!("{retire_window}{retire_row}");
    let conditional = plan.regions.iter().any(|region| {
        region.kind == exact_plan::RegionKind::When
            && crate::active::reads_state(plan, region.subject)
    });
    // A viewport list places rows through its own cursor, which the stable
    // placement of a focused row does not know.
    let stable = conditional && !crate::viewport_list::enabled(plan);
    let mut row_hooks = controls.rows(&remove_tree, stable);
    if focus {
        row_hooks.record.push_str("rememberFocusRow(node,row);");
    }
    row_hooks.window_rows = census.list_windows.enabled();
    row_hooks.window_items = census.list_windows.patch_items;
    row_hooks.window_reach = census.list_windows.reach;
    row_hooks.window_measured_reach = (
        census.list_windows.measured_reach,
        census.list_windows.measured_end,
    );
    row_hooks.window_scroll = census.list_windows.scroll;
    row_hooks.window_margin = (census.list_windows.edge_margin, census.list_windows.margin);
    row_hooks.contained_reach =
        !row_hooks.window_reach || crate::list_window::unwindowed_reach(plan);
    if row_hooks.window_rows
        && row_hooks.control_dispatch.is_none()
        && !plan.nodes.iter().any(|n| {
            crate::projection::nodes::plan_element(plan, &n).is_ok_and(|(tag, _)| {
                matches!(tag.as_str(), "input" | "select" | "textarea" | "option")
            })
        })
    {
        row_hooks.row_input = false;
        row_hooks.attrs.clear();
    }
    if cold
        && !plan.view_nodes().any(|(_, node)| {
            controls.ordinary
                || crate::regions::included(plan, node.parent, node.arm)
                    && crate::projection::nodes::plan_element(plan, &node)
                        .is_ok_and(|(tag, _)| tag == "input")
        })
    {
        row_hooks.row_input = false;
        row_hooks.click = "";
    }
    row_hooks.retain_events = plan.facts.visit_resource_inputs.get()
        && !(development && crate::window_mode::bare(plan).is_some());
    if development {
        row_hooks.attrs.insert_str(
            0,
            "if(name==='style'){hostBindStyle(node,row.attrs['data-site'],value);continue;}",
        );
    }
    if drawing {
        row_hooks
            .record
            .push_str("if(row.draw){if(fresh)node.hidden=true;drawBatch.push([node,row.draw]);}");
    }
    if plan.facts.worlds.enabled() {
        row_hooks
            .record
            .push_str("if(row.world)worldMount(node,row.world);");
    }
    row_hooks.after_patch = crate::head::patch_end(authored.unwrap_or(plan), census);
    let retained_scroll = routed && crate::route_scroll::enabled(plan);
    if retained_scroll {
        crate::route_scroll::wire_mount(&mut row_hooks);
    }
    let split = routed && crate::routes::split::active(plan, census);
    if routed {
        let win_runtime = crate::route_window::runtime(
            plan,
            census.app_id.as_deref(),
            census.webpage_origin.as_deref(),
        );
        if !win_runtime.is_empty() {
            if census.split_regions {
                head.push_str(&win_runtime);
            } else {
                js.push_str(&win_runtime);
            }
        }
    }
    let split_inert;
    let inert = if split {
        row_hooks.record.push_str("routeSplitRemember(node,row);");
        row_hooks.after_patch = if row_hooks.after_patch.is_empty() {
            "if(parent===r)routeSplitCommit();"
        } else {
            "if(parent===r){routeSplitCommit();documentHead();}"
        };
        let runtime = crate::routes::split::runtime_for(
            plan,
            development,
            controls.change,
            census.embed.is_some(),
            census.app_id.as_deref(),
        );
        if census.split_regions {
            page.region_edits.push(Edit::template(
                head.len(),
                &runtime,
                "routeSplitMedia.addEventListener(",
                "regionListen(routeSplitMedia,",
            )?);
            head.push_str(&runtime);
        } else {
            js.push_str(&runtime);
        }
        split_inert = format!("if(!row.split){{{inert}}}");
        &split_inert
    } else {
        inert
    };
    row_hooks
        .attrs
        .insert_str(0, crate::bindings::data_attr_step(plan));
    row_hooks.settle_cancelled_input = !routed;
    row_hooks.route_blur = crate::routes::commit_blurs(plan);
    row_hooks.unbound_multi_input = !routed
        && multi
        && plan.view_nodes().any(|(_, node)| {
            node.node_type == exact_kernel::NodeType::TextInput as u8
                && node
                    .handlers
                    .iter()
                    .any(|id| plan.handler(id).event == exact_plan::EventKind::Input)
                && !crate::projection::nodes::supplies_value(plan, &node)
        });
    let (mut event_helpers, dom) = events::row_wire(
        &kinds,
        cold,
        multi,
        row_hooks.row_input && (!cold || census.input),
        &row_hooks,
        inert,
        routed,
    )?;
    let dom = if development && crate::window_mode::bare(plan).is_some() {
        events::replace_once(&dom, "node.onclick=row.press?node._door:null;", "if(row.press&&!node._modePress)node.addEventListener('click',node._modePress=node._door);")?
    } else {
        dom
    };
    if census.split_regions && kinds.contains(&exact_plan::EventKind::Submit) {
        // Keep the registration separate from the row writer's later transformations.
        const START: &str = "r.addEventListener('submit',";
        const END: &str = "function attachEvent(";
        let (prefix, rest) = event_helpers
            .split_once(START)
            .ok_or("Submit registration")?;
        if rest.contains(START) {
            return Err("Submit registration occurs more than once".into());
        }
        let (listener, functions) = rest.split_once(END).ok_or("Submit registration end")?;
        let registration = format!("{START}{listener}");
        page.region_edits.push(Edit::at(
            head.len(),
            &registration,
            Some(format!("regionListen(r,'submit',{listener}")),
        ));
        head.push_str(&registration);
        event_helpers = format!("{prefix}{END}{functions}");
    }
    let dom = event_helpers + &dom;
    let dom = if plan.facts.binding_graph.get() || mode_sheet {
        crate::bindings::dom(&dom, mode_sheet, pins, count_scans, row_hooks.placement())?
    } else {
        dom
    };
    let dom = if split && crate::routes::split::has_resizable(plan) {
        let dom = if dom.contains("old.set(old.has(n.dataset.k)?Symbol():n.dataset.k,n);") {
            events::replace_once(
                &dom,
                "old.set(old.has(n.dataset.k)?Symbol():n.dataset.k,n);",
                "if(n.dataset.routeSplitRail===undefined)old.set(old.has(n.dataset.k)?Symbol():n.dataset.k,n);",
            )?
        } else {
            events::replace_once(
                &dom,
                "const old=new Map(Array.from(parent.children,n=>[n.dataset.k,n]));",
                "const old=new Map(Array.from(parent.children).filter(n=>n.dataset.routeSplitRail===undefined).map(n=>[n.dataset.k,n]));",
            )?
        };
        events::replace_once(
            &dom,
            "for(const row of rows){",
            "for(const row of rows){while(cursor&&cursor.dataset.routeSplitRail!==undefined)cursor=cursor.nextElementSibling;",
        )?
    } else {
        dom
    };
    let shared_door = row_hooks.text_input && row_hooks.control_dispatch == Some(true);
    let dom = if shared_door {
        events::replace_once(
            &dom,
            "r.contains(node)&&node._press?controlRun(node,e,node._press):'Dropped'",
            "controlRun(node,e,node._press)",
        )?
    } else if retire {
        events::replace_once(
            &dom,
            "r.contains(node)&&node._press?",
            "r.contains(node)&&!node._retired&&node._press?",
        )?
    } else {
        dom
    };
    let dom = if retire {
        let anchor = "if(row.text!==undefined){";
        let drop_child = row_hooks.drop_child();
        events::replace_once(
            &dom,
            anchor,
            &format!(
                "{anchor}if(node.firstElementChild){{for(const child of node.children){{{drop_child}retireEvents(child);}}node.textContent='';node._text=null;node._rows=null;}}"
            ),
        )?
    } else {
        dom
    };
    let dom = crate::viewport_list::dom(plan, dom, &format!("{retire_window}{retire_pins}"))?;
    let mut dom = crate::viewport_list::preserve(
        plan,
        dom,
        &format!("{retire_window}{retire_events}{retire_pins}"),
        census.list_windows.enabled(),
    )?;
    if count_platform {
        const ROWS: &str = "for(const row of rows){";
        let hook = crate::active::events::replace_once;
        dom = hook(&dom, ROWS, &format!("{ROWS}$work.patchRows++;"))?;
    }
    if let Some(rebind) = row_hooks.rebind.take() {
        page.region_edits
            .push(Edit::at(head.len(), &row_hooks.binding, Some(rebind)));
        page.rebind_controls = true;
    }
    head.push_str(&row_hooks.binding);
    js.push_str(&dom);
    js.push_str(&row_hooks.listeners);
    if census.list_windows.enabled() {
        js.push_str(&crate::list_window::runtime(
            development,
            (routed, routed && kept_windows.is_some()),
            routed
                && authored.is_some_and(|plan| {
                    crate::routes::input(plan) && plan.facts.cold_region.is_none()
                }),
            census.list_windows,
            page.window_baked,
            viewport_lists,
            kinds.contains(&exact_plan::EventKind::Intersect),
            (
                crate::bindings::scoped(plan),
                crate::resource::repeat_keys_qualified(plan, instances),
                crate::projection::nodes::scoped_ids(plan),
            ),
        )?);
    }

    js = crate::leaf_updates::wire(plan, js)?;
    if census.mode_children {
        js.push_str(&crate::mode::child_runtime(window_pins));
    }

    js.push_str(&window_mode::runtime(
        plan,
        &page.root_mode,
        census,
        window_pins,
    ));
    if development {
        if local {
            js.push_str("const work=[],cancelled=[],capabilities=[],deliveries=[],book=new Map(),wake=null,complete=()=>'UnknownCapability',land=()=>verdict='Accepted',schedule=()=>{};let sample=()=>performance.now();");
        }
        js.push_str(include_str!("mutation-dev.js"));
    }
    if routed && development {
        js.push_str(&crate::routes::development(plan));
    }
    if routed && crate::routes::joined(plan) && development {
        if let Some(detail) = plan
            .resources
            .iter()
            .position(|r| plan.type_(r.ty).kind == TypeKind::Record)
        {
            js.push_str(&format!("const routeFrame=r.routeCheck.frame;r.routeCheck.frame=()=>({{...routeFrame(),detail:resources[{detail}].value}});"));
        }
    }
    if census.refusals.is_empty() && instances {
        let authored = authored.unwrap_or(plan);
        view = crate::routes::instances(
            plan,
            authored,
            (&mut head, &mut js),
            view,
            census,
            startup,
            &instance_slots,
        )?;
    }
    let mut tail_remove = None;
    if !remove_script
        && crate::routes::joined(plan)
        && plan
            .nodes
            .iter()
            .enumerate()
            .any(|(id, _)| crate::resource::navigation_shell(plan, exact_plan::NodesId(id as u32)))
    {
        tail_remove = Some(js.len());
        js.push_str(remove);
    }
    let mut edit_tables = None;
    if development {
        let targets = serde_json::json!([
            plan.resources
                .iter()
                .map(|r| plan.str(r.name))
                .collect::<Vec<_>>(),
            plan.mutations
                .iter()
                .map(|m| plan.str(m.name))
                .collect::<Vec<_>>()
        ]);
        let held = reached
            .iter()
            .map(|id| plan.str(plan.slots[*id as usize].name))
            .collect::<Vec<_>>();
        let state_schema = exact_plan_observe::state_schema(plan)?;
        let (sites, styles) = if census.edit_only {
            ("[]".into(), "{}".into())
        } else {
            (
                crate::sanitize::escape_inline_script(
                    &serde_json::to_string(&census.sites).unwrap(),
                ),
                crate::sanitize::escape_inline_script(
                    &serde_json::to_string(&census.styles).unwrap(),
                ),
            )
        };
        let targets = crate::sanitize::escape_inline_script(&targets.to_string());
        let state_schema =
            crate::sanitize::escape_inline_script(&serde_json::to_string(&state_schema).unwrap());
        js.push_str(&format!(
            "const hostSlots={},hostTargets={targets},hostStateSchema={state_schema};",
            crate::sanitize::escape_inline_script(&serde_json::to_string(&held).unwrap()),
        ));
        let start = js.len();
        js.push_str(&format!("let hostSites={sites};const hostStyles={styles};"));
        if census.edit_scripts.is_some() {
            edit_tables = Some(start..js.len());
        }
        let css_names: std::collections::BTreeMap<_, _> = crate::projection::STYLES
            .iter()
            .filter(|(id, ..)| match id {
                exact_kernel::StyleId::BoxShadow => false,
                exact_kernel::StyleId::Transition => plan.facts.transition_css.get(),
                _ => true,
            })
            .map(|(id, css, _)| (id.name(), *css))
            .collect();
        let defaults = exact_kernel::StyleProps::default();
        let schema = exact_kernel::StyleId::ALL
            .into_iter()
            .map(|id| {
                let mut value = String::new();
                exact_kernel::row_json::row_json(id, defaults.get(id), &mut value);
                let value: serde_json::Value =
                    serde_json::from_str(&value).expect("the schema default prints JSON");
                let css = css_names.get(id.name());
                let schema = match (css, id.inherited()) {
                    (None, false) => serde_json::json!([value]),
                    (Some(css), false) => serde_json::json!([value, css]),
                    (css, true) => serde_json::json!([value, css, true]),
                };
                (id.name(), schema)
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        js.push_str(&format!(
            "const hostStyleSchema={};",
            crate::sanitize::escape_inline_script(&serde_json::json!(schema).to_string())
        ));
        js.push_str(if routed {
            "const hostURL=()=>routeTop()[2];function hostOpen(raw){let url;try{url=routeURL(raw,true).url;}catch(error){return {Err:error};}const result=turn(()=>{nav=routeMove(hostApplied?'go':'open',nav,url);});if(result==='CommitRefused')throw turn.error;return {Ok:url};}"
        } else {
            "const hostURL=()=>'/';function hostOpen(raw){if(raw!=='/')return {Err:{reason:'UnknownRoute',detail:raw,fix:'This app declares no routes; open /'}};if(!hostApplied&&turn(()=>{})==='CommitRefused')throw turn.error;return {Ok:'/'};}"
        });
        js.push_str(&crate::shapes::arguments(
            plan,
            host_runtime(plan, visit, census, reply_cause)?,
            crate::shapes::HOST,
        )?);
        if routed {
            js.push_str("r.routeCheck.open=raw=>{const result=hostOpen(raw);if(result.Err)throw result.Err;return verdict;};");
        }
    }
    if drawing && delivery {
        js.push_str(concat!(
            "const drawCommit=commitView;commitView=(...args)=>{",
            "const n=drawBatch.length;try{drawCommit(...args);}catch(e){drawBatch.length=n;throw e;}",
            "finishDraw();};",
        ));
    }
    let platform = crate::resource::sources::platforms(plan);
    if platform && (controls.ordinary || !remove_script) {
        js.push_str(remove);
    }
    let adopt = js.len();
    if startup {
        crate::routes::requests::startup_activation(
            &mut js,
            launch,
            development,
            !crate::route_scroll::scroll_kinds(plan).is_empty(),
            restore_controls,
            page.cold.actions(),
            !plan.route_guards.is_empty(),
            &controls,
        );
    } else {
        if !boot_validation.is_empty() {
            js.push_str(&format!(
                "try{{{boot_validation}}}catch(error){{verdict='CommitRefused';turn.error=error;return;}}"
            ));
        }
        // A quiet action-only opening already has its keyed markup.
        if page.cold.actions()
            && !page.deferred_href
            && !crate::projection::nodes::controlled(plan)
            && !focus
            && !platform
            && !crate::world::active_surface_runtime(plan)
            && !routed
        {
            js.push_str(if development {
                "if(r._log?.length||globalThis.exactSessionCold)"
            } else {
                "if(r._log?.length)"
            });
        }
        js.push_str("adopt(r,view());");
        if plan.facts.worlds.enabled() {
            js.push_str("worldStart();");
        }
        controls.boot_turn(&mut js, development, platform, page.cold.actions());
        js.push_str("})();</script>");
    }
    let tail_length = js.len();
    page.viewport_activation = platform;
    census.handler_count(plan, census.emitted_handlers - emitted_start)?;
    let maximum_code =
        crate::list_maximum::runtime(plan, development, crate::list_maximum::Carrier::Transaction);
    head.insert_str(maximum_start, &maximum_code);
    for edit in &mut page.region_edits {
        edit.shift(maximum_start, maximum_code.len());
    }
    let view_code = shapes.runtime(reached.len(), detached || module_url) + &view_functions;
    let view_start = shape_start + definitions.len();
    let shape_code = definitions + &view_code;
    head.insert_str(shape_start, &shape_code);
    for edit in &mut page.region_edits {
        edit.shift(shape_start, shape_code.len());
    }
    if census.literal_regions {
        if census.split_regions && !view_code.is_empty() {
            page.region_edits
                .push(Edit::at(view_start, &view_code, Some(String::new())));
        } else if detached && !cold {
            census.region_view_code = view_code;
        }
    }
    if let Some(cold) = &plan.facts.cold_region {
        if plan.facts.route_href.get() {
            if !cold.has_url {
                let split_active = crate::routes::split::active(plan, census);
                head.push_str(&crate::routes::prelude(plan, false, split_active));
            }
            head.push_str(&crate::routes::href_helper(plan)?);
        }
    }
    let equality =
        plan.facts.cold_region.is_none() || !plan.facts.derive_functions.borrow().is_empty();
    // A launch script shares its encoder (`attach_launch`); a URL prelude has one where it reads.
    let encodes = launch
        || (routed
            || (plan.facts.cold_region.as_ref())
                .is_some_and(|cold| cold.has_url || plan.facts.route_href.get()))
            && crate::routes::prelude_encodes(plan);
    let head_length = head.len();
    let mut activation = crate::expr::script(plan, head, equality, encodes, census)?;
    for edit in &mut page.region_edits {
        edit.shift(0, activation.len() - head_length);
    }
    activation.push_str("const view=");
    let start = activation.len();
    activation.push_str("()=>");
    activation.push_str(&view);
    page.activation_view = Some(start..activation.len());
    activation.push(';');
    if census.split_regions {
        let end = activation.len() + js.len();
        if let Some(offset) = tail_remove {
            page.region_edits.push(Edit::at(
                end - (tail_length - offset),
                remove,
                Some(String::new()),
            ));
        }
        page.region_edits.push(Edit::at(
            end - (tail_length - adopt),
            &js[adopt..tail_length - "})();</script>".len()],
            None,
        ));
    }
    page.edit_activation = edit_tables.map(|tables| {
        let mut script = activation.clone();
        script.push_str(&js[..tables.start]);
        script.push_str(&js[tables.end..]);
        script
    });
    activation.push_str(&js);
    crate::admission::auth::runtime(plan, census.web_auth.as_ref(), &mut activation)?;
    #[cfg(test)]
    {
        let bytes = &census.publication_work.activation_bytes;
        bytes.set(bytes.get() + activation.len());
    }
    page.activation = activation;
    page.control_hooks = Some(controls);
    if !detached && !data_module {
        page.shape_data = shapes.data();
    }
    page.activation_module = data_module;
    Ok(())
}

pub(crate) fn request(plan: &Plan, f: &exact_plan::FetchesRow) -> Checked<String> {
    if crate::resource::sources::carried(plan, f) {
        return crate::resource::sources::request(plan, f);
    }
    let params = plan
        .fetch_parts(f.params)
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    let body = if plan.str(f.body).is_empty() {
        "''".into()
    } else {
        format!(
            "JSON.stringify({{{}}})",
            params
                .iter()
                .enumerate()
                .map(|(i, name)| format!("{}:args[{i}]", quote(name)))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    Ok(format!(
        "args=>({{method:{},url:{},body:{body},headers:{}}})",
        quote(plan.str(f.method)),
        params
            .iter()
            .enumerate()
            .fold(quote(plan.str(f.url)), |url, (i, name)| format!(
                "{url}.replaceAll({},encode(args[{i}]))",
                quote(&format!("{{{name}}}"))
            )),
        if plan.str(f.body).is_empty() {
            "[['Accept','application/json']]"
        } else {
            "[['Accept','application/json'],['Content-Type','application/json']]"
        }
    ))
}

#[path = "mutation_gates.rs"]
mod gates;
pub(crate) use gates::{can_cycle_gates, guard_gates, guarded, keyed_gate, resource_gate};

fn late_checkpoint(template: &str, late: bool) -> Checked<String> {
    let (save, restore) = if late {
        ("initialized,", "initialized=saved.initialized;")
    } else {
        ("", "")
    };
    crate::control_emission::parts(template, &[("late-save", save), ("late-restore", restore)])
}

fn route_turn(plan: &Plan, mut runtime: String, visit: bool, local: bool) -> Checked<String> {
    let gates = if crate::resource::sources::keyed(plan) {
        "sync();gates();"
    } else {
        "sync();routeGates();"
    };
    let prepare = if visit {
        format!("const visit=routeState();{gates}")
    } else {
        gates.into()
    };
    let commit = crate::routes::commit_call(true, visit);
    let prepare_hook = if local {
        "/*route.prepare*/"
    } else {
        "sync();gates();"
    };
    let prepare = if local {
        if visit {
            "const visit=routeState();"
        } else {
            ""
        }
    } else {
        &prepare
    };
    runtime = crate::active::events::replace_once(&runtime, prepare_hook, prepare)?;
    for (anchor, replacement) in [
        (
            "commitView();",
            if visit {
                "commitView(visit);"
            } else {
                "commitView();"
            },
        ),
        (
            "function commitView(){patch(r,prepared);}",
            &format!("function commitView(){{patch(r,prepared);{commit}}}"),
        ),
        (
            "return {slots:read(),",
            "return {navigation:nav,slots:read(),",
        ),
        (
            "restore(saved.slots);",
            "restore(saved.slots);nav=saved.navigation;",
        ),
    ] {
        runtime = crate::active::events::replace_once(&runtime, anchor, replacement)?;
    }
    Ok(runtime)
}

fn local_request_rows(plan: &Plan) -> Checked<()> {
    let source = plan
        .fetches
        .first()
        .map(|row| plan.sources[row.source.0 as usize].name)
        .or_else(|| plan.resources.first().map(|row| row.name))
        .or_else(|| {
            plan.mutations
                .first()
                .map(|row| plan.slots[row.slot.0 as usize].name)
        });
    if let Some(name) = source {
        return Err(format!(
            "Local continuation omits request delivery for {}; select the request delivery template",
            plan.str(name)
        ));
    }
    Ok(())
}

#[path = "mutation_host.rs"]
mod host;
#[cfg(test)]
use host::host_reply;
use host::host_runtime;

fn unread_router(plan: &Plan, router: exact_plan::SlotsId) -> bool {
    let mut codes = crate::regions::codes(plan);
    codes.extend(
        plan.slots
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != router.0 as usize)
            .map(|(_, slot)| slot.init),
    );
    codes.extend(
        plan.derives
            .iter()
            .filter(|derive| derive.owner.is_none())
            .map(|derive| derive.body),
    );
    !crate::active::walk(plan, codes).iter().any(|i| {
        matches!(i.op, Opcode::LoadSlot | Opcode::StoreSlot) && i.args[0] == u64::from(router.0)
    })
}

fn reply_recovery(template: &str, reply_source: bool, reply_cause: bool) -> Checked<String> {
    let recovery = "turn(apply({failure:['error',turn.error.message,'']}))";
    let observe = if reply_cause {
        "reply.refused?.(turn.error),"
    } else {
        ""
    };
    let with_verdict = format!("({observe}{recovery},verdict=result)");
    crate::active::events::replace_once(
        template,
        "/*reply.recovery*/",
        if reply_source {
            &with_verdict
        } else {
            recovery
        },
    )
}

// Local turns omit delivery and scheduling from the same turn template.
const DELIVERY_MARKERS: [&str; 3] = ["/*delivery{*/", "/*}else{*/", "/*}delivery*/"];
#[cfg(test)]
pub(crate) fn transaction_template(source: &str, local: bool) -> Checked<String> {
    transaction_with_requests(
        &reply_recovery(source, true, false)?,
        local,
        false,
        None,
        false,
        false,
        None,
    )
}

fn transaction_with_requests(
    source: &str,
    local: bool,
    launch: bool,
    startup: Option<crate::routes::requests::Startup>,
    normalized: bool,
    keyed: bool,
    drawing_runtime: Option<(&str, bool)>,
) -> Checked<String> {
    if DELIVERY_MARKERS
        .iter()
        .any(|marker| source.matches(marker).count() != 30)
    {
        return Err("Restore the delivery alternatives in the transaction template".into());
    }
    let source = crate::drawing::turn(source, drawing_runtime)?;
    let source =
        crate::routes::requests::wire_transport(&source, launch, startup, normalized, keyed)?;
    let source = if local {
        crate::active::events::replace_once(&source, crate::resource::sources::GATES_END, "")?
    } else {
        source
    };
    Ok(crate::routes::select_template(&source, "delivery", !local))
}

#[cfg(test)]
pub(crate) fn full_transaction() -> String {
    transaction_template(include_str!("mutation.js"), false).unwrap()
}

#[cfg(test)]
#[path = "mutation_template_tests.rs"]
mod template_tests;
