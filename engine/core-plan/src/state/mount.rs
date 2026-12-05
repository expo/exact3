//! A stateful mount builds the graph and installs its first settled transaction.
use super::*;

#[inline(never)]
pub(super) fn stateful<const DATA: bool, const SELECT: u16>(
    mut session: Session<DATA, SELECT>,
    used: &crate::Counts,
    order: &[exact_plan::NodesId],
    marker: Option<(exact_plan::NodesId, usize)>,
    layout: &[u8],
    location: &str,
    points: [f32; 2],
    links: crate::Links,
) -> Result<Session<DATA, SELECT>, String> {
    let plan = session.plan.clone();
    let p = &*plan;
    let now_ms = session.now_ms;
    let core = &mut session.core;
    let (routes, router) = if p.router.is_some() {
        let link = links.routes.ok_or("link the declared router")?;
        let (routes, initial) = (link.launch)(p, location)?;
        // The launch router is installed by the check every later router passes.
        if !link.admits(p, &routes, &initial) {
            return Err("the route link refuses the launch router".into());
        }
        (Some((routes, link)), Some(initial))
    } else {
        (None, None)
    };
    let (routes, check) = routes.unzip();
    let mut journal: Vec<String> = routes
        .iter()
        .filter_map(|r| r.launch_refusal().map(String::from))
        .collect();
    let lower = links.body;
    let evaluator = links.run.ok_or("link the evaluator for a stateful plan")?;
    let failure_readers = if DATA && used.contains_key("opcode.FailureResource") {
        data::failure_readers(p)
    } else {
        Vec::new()
    };
    let resource_slots = if DATA {
        p.resources.len() * 3 + failure_readers.len()
    } else {
        0
    };
    let mutations = delivered::mutations::<DATA, SELECT>(p);
    let (root_order, dependent_joins) = crate::code::derive_order::<DATA>(
        p,
        DATA && links.data.is_some_and(|d| d.members)
            && used.get("resources.each").is_some_and(|&n| n > 1),
    )?;
    let mut state = State {
        settled_ms: now_ms,
        now_ms,
        routes,
        router: check,
        run: Some(evaluator),
        theme: links.theme,
        columns: links.selected_columns::<SELECT>(),
        derives: vec![None; p.derives.len()],
        mutation_start: p.slots.len() + resource_slots,
        graph: Bindings::new(p.slots.len() + p.derives.len() + resource_slots + mutations * 2),
        order_members: !dependent_joins.is_empty(),
        schedule: DATA && SELECT & crate::SCHEDULED != 0 && links.data.is_some_and(|d| d.schedule),
        data: if !DATA || !crate::uses_data(p, used) {
            None
        } else {
            Some((links.data.ok_or("link the declared sources")?.lower)(
                p,
                lower,
                links.fetches,
                failure_readers,
                &dependent_joins,
                links.data.and_then(|d| d.viewport).map(|p| (p, points)),
            )?)
        },
        ..State::default()
    };
    let changes = BTreeMap::new();
    for (i, row) in p.derives.iter().enumerate().filter(|(_, r)| r.unsettled) {
        state
            .executable
            .insert(i as u32, lower(p.code(row.body))?.into());
    }
    for (i, row) in p.slots.iter().enumerate() {
        if row.owner.is_some() {
            state.graph.slots.push(Source {
                cell: None,
                value: Value::Unit,
            });
            continue;
        }
        let mut scope = Image::<DATA>::new(&state, &changes);
        let value = if Some(SlotsId(i as u32)) == p.router {
            router.clone().ok_or("missing route table")?
        } else {
            evaluator(&lower(p.code(row.init))?, p, &mut scope)
                .map_err(|e| format!("slot {i}: {e:?}"))?
        };
        journal.append(&mut scope.journal);
        if !value.conforms(p, row.ty) {
            return Err(format!("slot {i} initializer violates its declared type"));
        }
        state
            .graph
            .source(core, value)
            .map_err(|e| format!("{e:?}"))?;
    }
    if DATA {
        data::sources(&mut state, core, mutations)?;
    }
    let mut questions = BTreeMap::new();
    for index in root_order {
        if DATA && index >= p.derives.len() {
            data::boot_question(
                p,
                &mut state,
                &changes,
                &mut questions,
                index - p.derives.len(),
            )?;
            continue;
        }
        let row = &p.derives[index];
        if row.unsettled {
            continue;
        }
        let derived = if let Some(slot) = direct(p.code(row.body), Opcode::LoadSlot).map(SlotsId) {
            lower(p.code(row.body))?;
            let cell = core
                .derive(Expr::Read(
                    state.graph.slots[slot.0 as usize]
                        .cell
                        .ok_or("root derive reads an owned slot")?,
                ))
                .map_err(|e| format!("{e:?}"))?;
            Derived {
                slot,
                alias: Some(cell),
            }
        } else {
            let name = p.str(row.name);
            let body = lower(p.code(row.body))?;
            let mut image = Image::<DATA>::new(&state, &changes);
            image.questions = Some(&questions);
            if state.order_members {
                image.deriving = index as u32;
            }
            let value =
                evaluator(&body, p, &mut image).map_err(|e| format!("derive {name}: {e:?}"))?;
            if !value.conforms(p, row.ty) {
                if value.typed(p, row.ty) {
                    return Err(format!("derive `{name}` holds a number that is not finite"));
                }
                return Err(format!("derive {name} violates its declared type"));
            }
            journal.append(&mut image.journal);
            let reads = image.reads;
            let slot = SlotsId(
                state
                    .graph
                    .source(core, value)
                    .map_err(|e| format!("{e:?}"))?,
            );
            state.graph.subscribe(Binding {
                target: Destination::Derive(slot, row.ty, DerivesId(index as u32)),
                body,
                reads,
            });
            Derived { slot, alias: None }
        };
        state.derives[index] = Some(derived);
    }
    for row in &p.actions {
        state.actions.push(lower(p.code(row.body))?);
    }
    let mut links = links;
    if SELECT & crate::LISTS != 0 {
        if let (Some((parent, _)), Some(link)) = (marker, links.selected_regions::<SELECT>(p)) {
            links.regions = Some(list::select(p, parent, link));
        }
    }
    let paint_rows = session.styles.as_ref().and_then(|s| s.paint());
    let publish_row =
        crate::field::repeated::<SELECT>(links.selected_columns::<SELECT>(), paint_rows);
    let mut region = if let Some((parent, cut)) = marker {
        let link = links.regions.ok_or("link the declared region")?;
        let program = (link.lower)(p, lower, links.styles, links.selected_columns::<SELECT>())?;
        let (link, program) =
            if SELECT & crate::LISTS != 0 && links.property_mask & crate::LISTS != 0 {
                crate::lists::cells::select(p, links.style_column.unwrap(), link, program)
            } else {
                (link, program)
            };
        links.regions = Some(link);
        let mut image = Image::<DATA>::new(&state, &changes);
        image.questions = Some(&questions);
        // The index scan runs only for a region that is kept.
        let keyed = link
            .kept
            .and_then(|k| Some((k, (k.rows)(program.as_ref())?)));
        let positions = keyed.is_some_and(|(k, _)| (k.fns.reads_index)(p));
        let (rows, live, kept) = match keyed {
            Some((kept_links, index)) => {
                let mut live = Instances::default();
                let program = rows::Program {
                    links: kept_links,
                    program: program.as_ref(),
                    theme: links.theme,
                    positions,
                    member_questions: None,
                    publish: &publish_row,
                };
                let (rows, kept) = (kept_links.fns.whole)(
                    &program,
                    p,
                    index,
                    &mut image,
                    &Instances::default(),
                    &LocalWrites::new(),
                    &mut live,
                )
                .map_err(|e| e.message(p))?;
                (rows, live, Some((kept_links, kept)))
            }
            None => {
                let (mut rows, live) = (link.render)(
                    program.as_ref(),
                    p,
                    &mut image,
                    &Instances::default(),
                    &LocalWrites::new(),
                )
                .map_err(|e| e.message(p))?;
                if let Some(theme) = links.theme {
                    (theme.rows)(p, &mut rows);
                }
                (rows, live, None)
            }
        };
        journal.append(&mut image.journal);
        Some((
            parent,
            cut,
            rows,
            program,
            image.reads,
            live,
            kept,
            positions,
        ))
    } else {
        None
    };
    let mut owner = None;
    let table = text_opcode_table();
    let layout = PlanLoader::load(layout, &table).map_err(|e| format!("{e:?}"))?;
    let mut mounted = Sites::new(p, lower)?;
    let mut fields = Vec::with_capacity(order.len());
    for &id in order {
        let mut bindings = Vec::new();
        for index in p.node(id).bindings.iter() {
            let b = p.binding(index);
            let Some(field) = crate::rule_of(&b, links.selected_columns::<SELECT>())
                .and_then(|r| r.field(b.written))
            else {
                continue;
            };
            let paint = matches!(field, Field::HostStyle(_));
            if paint && crate::literal_value(p, &b).is_some() {
                continue;
            }
            let body = lower(p.code(b.expr))?;
            let mut image = Image::<DATA>::new(&state, &changes);
            image.questions = Some(&questions);
            let value = match evaluator(&body, p, &mut image) {
                Err(e) if e.refused() && field.unsets_on_refusal() => None,
                v => Some(v.map_err(|e| format!("binding {}: {e:?}", index.0))?),
            };
            journal.append(&mut image.journal);
            let forms = if SELECT & crate::BOUND_STYLE != 0
                && (paint || matches!(field, Field::Style(..)))
                && crate::code::Scan::default()
                    .literal(p.code(b.expr))
                    .is_err()
            {
                Some(
                    links
                        .styles
                        .ok_or("link the computed style")?
                        .prepare(p, &b, paint)
                        .ok_or("unrepresented style alternative")?,
                )
            } else {
                None
            };
            bindings.push((field, value, body, image.reads, forms, index));
        }
        fields.push(bindings);
    }
    let publish = |turn: &mut Turn<'_>| {
        for cell in state.derives.iter().flatten().filter_map(|d| d.alias) {
            turn.retain(cell, RootKind::Settlement)?;
        }
        turn.execute_mounted(&layout, &table, VmBudget::default(), |turn, index, site| {
            let id = order[index];
            let bindings = &mut fields[index];
            let node = p.node(id);
            let control = (node.node_type == exact_scene_schema::NodeType::Control as u8)
                .then(|| crate::sites::literal_prop(p, &node, exact_scene_schema::PropId::Type))
                .flatten();
            mounted.mount(p, site, id, control)?;
            for (field, value, body, reads, forms, binding) in bindings.drain(..) {
                let target = if let Some(forms) = forms {
                    let view = index as u32 + 1;
                    forms.publish(
                        turn,
                        site,
                        field,
                        value.as_ref().ok_or(CoreFault::TypeMismatch)?,
                        &mut journal,
                        view,
                    )?;
                    Destination::Style(site, field, forms, view, binding)
                } else {
                    let value = match links.theme {
                        Some(t) => value.map(|v| (t.themed)(p, field, v)),
                        None => value,
                    };
                    crate::field::publish::<SELECT>(
                        links.selected_columns::<SELECT>(),
                        field,
                        turn,
                        &mut mounted.names,
                        site,
                        value.as_ref(),
                        Some(&mut journal),
                    )?;
                    Destination::Property(site, field, binding)
                };
                if !reads.is_empty() {
                    state.graph.subscribe(Binding {
                        target,
                        body,
                        reads,
                    });
                }
            }
            if let Some((parent, cut, ..)) = &region {
                if order[index] == *parent {
                    owner = Some(site);
                }
                if index + 1 == *cut {
                    (links.regions.ok_or(CoreFault::InvalidPlan)?.attach)(
                        turn,
                        owner.ok_or(CoreFault::InvalidPlan)?,
                    )?;
                }
            }
            Ok(())
        })?;
        if let Some((_, cut, rows, program, reads, mut live, kept, positions)) = region.take() {
            let parent = owner.ok_or(CoreFault::InvalidPlan)?;
            let region_links = links.regions.ok_or(CoreFault::InvalidPlan)?;
            (region_links.reconcile)(
                turn,
                parent,
                rows,
                &Default::default(),
                &mut live,
                &publish_row,
            )?;
            let kept = kept.map(|(links, mut k)| {
                (links.fns.placed)(k.as_mut(), turn, parent);
                (links, k)
            });
            state.region = Some(MountedRegion {
                links: region_links,
                live,
                program,
                position: RegionPosition { parent, cut },
                reads,
                rows: kept,
                positions,
            });
        }
        if let Some(columns) = links.selected_columns::<SELECT>() {
            (columns.store.lines)(turn, &mut journal);
        }
        if DATA {
            state
                .data
                .as_mut()
                .map(|data| {
                    data.prepare(p, turn, questions, None, &|i| {
                        data::root_reads(&state.graph, None, i)
                    })
                })
                .transpose()
        } else {
            Ok(None)
        }
    };
    let baked = session.styles.as_ref().and_then(|s| s.values());
    let work = core
        .turn(|turn| turn.with_baked_styles(baked, publish))
        .map_err(crate::boot_refused)?;
    if let (true, Some(work)) = (DATA, work) {
        state
            .data
            .as_mut()
            .expect("prepared resource work")
            .install(work, state.now_ms);
    }
    if DATA && SELECT & delivered::DELIVERED != 0 {
        delivered::named(&mut state, p, links.property_mask);
    }
    if !p.component_defs.is_empty() {
        let mut runtime = crate::components::ComponentRuntime::new(p, lower)?;
        let empty = BTreeMap::new();
        {
            let mut outer = Image::<DATA>::new(&state, &empty);
            runtime
                .mount_root_uses(p, &mut outer)
                .map_err(|e| format!("component mount: {e:?}"))?;
        }
        if let (Some(router_slot), Some(routes)) = (p.router, state.routes.as_ref()) {
            let val = &state.graph.slots[router_slot.0 as usize].value;
            if let Some(router_val) = routes.router(val) {
                let mut outer = Image::<DATA>::new(&state, &empty);
                runtime
                    .sync_route_uses(p, &router_val, &mut outer)
                    .map_err(|e| format!("route component mount: {e:?}"))?;
            }
        }
        state.components = Some(runtime);
    }
    if !p.timers.is_empty() {
        state.timers = timers::Timers::new(p, lower)?;
        timers::Timers::sync::<DATA>(p, &mut state).map_err(|e| format!("timers: {e:?}"))?;
    }
    session.state = MountedState(Some(Box::new(state)));
    session.mounted = mounted;
    session.journal = once(journal);
    Ok(session)
}
