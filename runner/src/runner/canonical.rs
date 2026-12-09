//! Exhaustive concrete-struct canonical projection of [`Runner`] (LLP 1196 D1a).
//!
//! Generic in `D: DataSource` so unused artifacts dead-strip it at `0 B` (LLP 1172 P9).
use super::*;
use crate::canonical::{CanonicalEncoder, CanonicalRunner, CanonicalRunnerOptions};
use exact_kernel::CanonicalKernelOptions;
use std::collections::BTreeMap;

impl<D: DataSource> Runner<D> {
    /// Exhaustively destructure [`Runner`] and its sub-structs without `..`.
    #[doc(hidden)]
    pub fn canonical(&self, options: CanonicalRunnerOptions) -> CanonicalRunner {
        let Runner {
            plan,
            strings,
            sites,
            inspection_digest,
            keeps_midi,
            action_binding_origin,
            detached_focus,
            data,
            bake_warnings,
            kernel,
            slots,
            derives,
            resources,
            tree,
            reorder_owner,
            reorder_ops,
            reorder_kept,
            design,
            live,
            forma_said,
            design_moves,
            roles,
            reorder_session,
            dropping_from,
            ids,
            orientation,
            now_ms,
            timers,
            clock,
            batch,
            commands,
            into_view,
            scrolled,
            resized,
            intersections,
            into_view_refused,
            surfaces,
            renewed,
            shown,
            reuse,
            canvases,
            #[cfg(exact_canvas_draw)]
            selected_draws,
            construction,
            canvas_captures,
            pending,
            forgot,
            unmounted_tickets,
            heard_aborts,
            module_aborts,
            failed_tickets,
            explicit_aborts,
            retired_fetches,
            uploads,
            overrun,
            pending_mut,
            failed_mut,
            landed,
            unsent,
            then_due,
            queues,
            next_ticket,
            background,
            module_work,
            mapper_turns,
            picked_count,
            deferred_edges,
            held_edges,
            requests,
            sockets,
            socket_reader,
            retry_reader,
            mutation_requests,
            refresh_next,
            launch,
            writes,
            reconciling,
            refused_unsent,
            store,
            persist_oversized,
            announced,
            native,
            keeping,
            churn,
            extensions,
            full,
            row_writes,
            turn,
            spare_turn,
            tree_check,
            #[cfg(test)]
            refusal_fault,
            notes,
            lookup_rows,
            derives_evaluated,
            copied_at_checkpoint,
            settled,
            unpublished,
            derive_store_dependent,
            activities,
            delivery,
            viewport,
            viewport_geometry,
            page,
            window_name,
            time,
            live_times,
            text_axes,
            place,
            surface_records,
            canvas_performance,
            surface_refusals,
            links,
            router,
            journal,
            console,
            faults,
            device_holds,
            held_replies,
            sounds,
            transport,
            midi,
            root_font,
            held,
            fonts,
            auth,
            device_links,
            input_source,
            #[cfg(debug_assertions)]
            assignment_writes,
            journal_start,
            flow_warned,
            fragment_warned,
            conformed,
            data_call_retirement,
            presence_clock,
            presence_retirement,
            seek,
            reply,
            request_entry,
            list_feedback,
            origin_hooks,
            kept_entry,
        } = self;

        // Excluded immutable plan / static wiring / diagnostic / trace / counter / derived fields:
        // - Immutable setup: `plan`, `strings`, `sites`, `links`, `device_links`, `fonts`,
        //   `action_binding_origin`, `construction`, `full`.
        // - Diagnostic/trace journals & counters: `journal`, `journal_start`, `console`, `notes`,
        //   `bake_warnings`, `forma_said`, `churn`, `lookup_rows`, `derives_evaluated`,
        //   `copied_at_checkpoint`, `inspection_digest`, `keeps_midi`, `flow_warned`,
        //   `fragment_warned`, `conformed`, `into_view_refused`, `design_moves`, `batch`,
        //   `mutation_requests`, `picked_count`, `next_ticket`, `ids` (raw ViewId allocator).
        // - Buffers/caches/derived: `spare_turn`, `settled`, `derive_store_dependent`, `forgot`,
        //   `unmounted_tickets` (empty between commits),
        //   `reorder_kept`, `launch`, `data` (generic provider state projected via World::state_key).
        // - Entries linked by use: `data_call_retirement`, `presence_clock`, `presence_retirement`,
        //   `seek`, `reply`, `request_entry`, `list_feedback`, `tree_check`. Each is a function
        //   chosen by what the plan or the host uses; what it acts on lives in fields projected
        //   below.
        let _ = (
            strings,
            sites,
            inspection_digest,
            keeps_midi,
            action_binding_origin,
            data,
            bake_warnings,
            reorder_kept,
            forma_said,
            design_moves,
            ids,
            batch,
            into_view_refused,
            forgot,
            unmounted_tickets,
            next_ticket,
            picked_count,
            socket_reader,
            retry_reader,
            mutation_requests,
            launch,
            keeping,
            churn,
            full,
            spare_turn,
            tree_check,
            notes,
            lookup_rows,
            derives_evaluated,
            copied_at_checkpoint,
            settled,
            derive_store_dependent,
            links,
            journal,
            console,
            fonts,
            device_links,
            journal_start,
            flow_warned,
            fragment_warned,
            conformed,
            construction,
            live,
            data_call_retirement,
            presence_clock,
            presence_retirement,
            seek,
            reply,
            request_entry,
            list_feedback,
            origin_hooks,
            kept_entry,
        );
        #[cfg(test)]
        let _ = refusal_fault;
        #[cfg(debug_assertions)]
        let _ = assignment_writes;
        #[cfg(exact_canvas_draw)]
        let _ = selected_draws;

        let mut enc = CanonicalEncoder::new();
        let mut opaque = Vec::new();
        let mut boundary_violations = Vec::new();

        if options.force_opaque_seed {
            opaque.push("Runner.seeded_opaque");
        }

        // Boundary invariants: quiescent runner outside any in-flight commit or dispatch.
        if turn.is_some() {
            boundary_violations.push("Runner.turn");
        }
        if unpublished.is_some() {
            boundary_violations.push("Runner.unpublished");
        }
        if dropping_from.is_some() {
            boundary_violations.push("Runner.dropping_from");
        }
        if input_source.is_some() {
            boundary_violations.push("Runner.input_source");
        }
        if !landed.is_empty() {
            boundary_violations.push("Runner.landed");
        }

        // Opaque dynamic/external surfaces: reaching an active one keeps the walk `Tested`.
        let has_canvas = plan.nodes.iter().any(|n| {
            exact_kernel::NodeType::from_wire(n.node_type) == Some(exact_kernel::NodeType::Canvas)
        });
        if has_canvas && canvases.is_some() {
            opaque.push("Runner.canvases");
        }
        if !canvas_captures.is_empty() {
            opaque.push("Runner.canvas_captures");
        }
        if announced.lock().is_ok_and(|a| !a.is_empty()) {
            opaque.push("Runner.announced");
        }
        if reorder_session.is_some() {
            opaque.push("Runner.reorder_session");
        }

        // 1. Order-preserving canonical visit-id renaming from the live router stack.
        let router_slot = router.as_ref().map(|r| r.slot().0 as usize);
        let mut visit_map = BTreeMap::new();
        if let (Some(r), Some(slot_idx)) = (router.as_deref(), router_slot) {
            if let Some(val) = slots.get(slot_idx) {
                if let Some(parsed) = r.read(val) {
                    let mut next_id = 1u64;
                    for tab in &parsed.tabs {
                        for entry in &tab.stack {
                            visit_map.entry(entry.id).or_insert_with(|| {
                                let assigned = next_id;
                                next_id += 1;
                                assigned
                            });
                        }
                    }
                }
            }
        }

        // 2. Order-preserving canonical ticket renaming across runner request structures.
        let mut all_tickets = std::collections::BTreeSet::new();
        for req in pending {
            all_tickets.insert(req.ticket);
        }
        for &t in failed_tickets.keys() {
            all_tickets.insert(t);
        }
        for &t in explicit_aborts {
            all_tickets.insert(t);
        }
        for &(_, t) in retired_fetches {
            all_tickets.insert(t);
        }
        for req in requests {
            all_tickets.insert(req.ticket);
        }
        let mut ticket_map = BTreeMap::new();
        for (idx, t) in all_tickets.into_iter().enumerate() {
            ticket_map.insert(t, (idx as u64) + 1);
        }

        // 3. Root slots (with router slot normalized via `visit_map` and `next = 0`).
        enc.tag(b"SLOTS");
        enc.u64(slots.len() as u64);
        let mut omitted_slot = false;
        for (i, val) in slots.iter().enumerate() {
            if Some(i) == router_slot {
                if let Some(r) = router.as_deref() {
                    if let Some(parsed) = r.read(val) {
                        enc.u8(0xA0);
                        enc.str(&parsed.tab);
                        enc.u64(parsed.tabs.len() as u64);
                        for tab in &parsed.tabs {
                            enc.str(&tab.name);
                            enc.u64(tab.stack.len() as u64);
                            for entry in &tab.stack {
                                let cid = visit_map.get(&entry.id).copied().unwrap_or(entry.id);
                                enc.u64(cid);
                                enc.str(&entry.name);
                                enc.str(&entry.url);
                                enc.str(&entry.tab);
                                enc.str(&entry.fragment);
                                enc.u64(entry.params.len() as u64);
                                for (k, v) in entry.params.iter() {
                                    enc.str(k);
                                    enc.str(v);
                                }
                            }
                        }
                        enc.bool(r.ahead().is_some());
                        if let Some(ahead) = r.ahead() {
                            enc.str(ahead);
                        }
                        continue;
                    }
                }
            }
            if options.omit_first_slot_seed && !omitted_slot {
                omitted_slot = true;
                enc.u8(0xFF);
                continue;
            }
            enc.u8(1);
            enc.value(val);
        }

        if options.quadratic_rescan_seed {
            for a in slots {
                for b in slots {
                    enc.items += usize::from(crate::compare::equivalent(a, b) || true);
                }
            }
        }

        // 4. Derived root values (verified/included beside slots).
        enc.tag(b"DERV");
        enc.u64(derives.len() as u64);
        for d in derives {
            enc.opt_value(d.as_ref());
        }

        // 5. Resources: every cached value, answered args, flags, failure mark, overlay.
        enc.tag(b"RES");
        enc.u64(resources.len() as u64);
        for row in resources {
            encode_resource_row(
                plan,
                row,
                options.omit_cached_resources_seed,
                &mut enc,
                &mut opaque,
            );
        }

        // 6. Mutations, queues, optimistic writes, pending requests, aborts, uploads.
        enc.tag(b"MUT");
        enc.u64(pending_mut.len() as u64);
        for &p in pending_mut {
            enc.bool(p);
        }
        enc.u64(failed_mut.len() as u64);
        for f in failed_mut {
            enc.bool(f.is_some());
            if let Some(failure) = f {
                enc.str(&format!("{failure:?}"));
            }
        }
        enc.u64(unsent.len() as u64);
        for (target, source, args, _) in unsent {
            enc.str(&format!("{target:?}"));
            enc.str(source);
            enc.u64(args.len() as u64);
            for a in args {
                enc.value(a);
            }
        }
        enc.u64(then_due.len() as u64);
        for &due in then_due {
            enc.f64_bits(due);
        }
        encode_queues(queues, &mut enc);
        encode_writes(writes, &mut enc);
        enc.u64(refresh_next.len() as u64);
        for &r in refresh_next {
            enc.u64(r as u64);
        }
        enc.u64(reconciling.len() as u64);
        for &r in reconciling {
            enc.u64(r as u64);
        }
        enc.u64(refused_unsent.len() as u64);
        for (t, w) in refused_unsent {
            enc.str(&format!("{t:?}"));
            enc.bool(w.is_some());
        }
        enc.u64(pending.len() as u64);
        for req in pending {
            encode_pending_req(req, &ticket_map, &mut enc);
        }
        enc.u64(heard_aborts.len() as u64);
        enc.u64(module_aborts.len() as u64);
        enc.u64(failed_tickets.len() as u64);
        for (&t, why) in failed_tickets {
            enc.u64(ticket_map.get(&t).copied().unwrap_or(t));
            enc.str(why);
        }
        enc.u64(explicit_aborts.len() as u64);
        for &t in explicit_aborts {
            enc.u64(ticket_map.get(&t).copied().unwrap_or(t));
        }
        enc.u64(retired_fetches.len() as u64);
        for &(_, t) in retired_fetches {
            enc.u64(ticket_map.get(&t).copied().unwrap_or(t));
        }
        enc.u64(requests.len() as u64);
        for req in requests {
            enc.u64(ticket_map.get(&req.ticket).copied().unwrap_or(req.ticket));
            enc.str(&format!("{:?}", req.target));
        }
        enc.u64(sockets.len() as u64);

        // 7. Absolute session clock & timers (`performanceNow()` reads `now_ms`).
        enc.tag(b"CLK");
        enc.f64_bits(*now_ms);
        enc.u64(timers.len() as u64);
        for timer in timers {
            let Timer {
                next_ms,
                armed,
                generation,
                key,
                base,
                k,
            } = timer;
            // `generation` is a monotonic arming counter; `armed`/`next_ms`/`key`/`base`/`k`
            // capture timer schedule behavior.
            let _ = generation;
            enc.items += 1;
            enc.f64_bits(*next_ms);
            enc.bool(*armed);
            enc.bool(key.is_some());
            if let Some(key) = key {
                enc.str(key);
            }
            enc.f64_bits(*base);
            enc.u32(*k);
        }
        enc.bool(clock.presenting);
        enc.bool(clock.native_timers);
        enc.bool(clock.admitting);
        enc.bool(clock.admission.is_some());
        if let Some(a) = clock.admission {
            enc.f64_bits(a);
        }
        enc.bool(clock.takeover.is_some());
        if let Some(t) = clock.takeover {
            enc.f64_bits(t);
        }

        // 8. Durable store, viewport, host/device/media state, roles (content only, not ROLES_MADE).
        store.project_canonical(&mut enc, &mut boundary_violations);
        enc.u64(persist_oversized.len() as u64);
        for (&idx, msg) in persist_oversized {
            enc.u64(idx as u64);
            enc.str(msg);
        }
        enc.str(&format!("{viewport:?}"));
        enc.str(&format!("{viewport_geometry:?}"));
        enc.str(&format!("{page:?}"));
        enc.str(window_name);
        enc.str(&format!("{orientation:?}"));
        enc.str(&format!("{time:?}"));
        enc.str(&format!("{place:?}"));
        enc.str(&format!("{delivery:?}"));
        enc.bool(design.is_some());
        if let Some(d) = design {
            enc.str(d);
        }
        enc.str(&format!("{root_font:?}"));
        // Project role overrides by content, normalizing cross-session `ROLES_MADE` generation.
        let mut overrides = roles.roles().overrides();
        overrides.sort_by_key(|(id, _)| *id);
        enc.u64(overrides.len() as u64);
        for (id, color) in overrides {
            enc.u8(id);
            enc.str(&format!("{color:?}"));
        }
        // Remaining side/media/module sub-states.
        let _ = (
            uploads,
            overrun,
            background,
            module_work,
            mapper_turns,
            activities,
            text_axes,
            native,
            extensions,
            faults,
            sounds,
            transport,
            midi,
            held,
            auth,
            resized,
            intersections,
            row_writes,
        );
        enc.u64(detached_focus.len() as u64);
        enc.bool(reorder_owner.is_some());
        enc.u64(reorder_ops.len() as u64);
        enc.u64(commands.len() as u64);
        for cmd in commands {
            enc.str(&cmd.name);
            enc.u64(cmd.args.len() as u64);
            for a in &cmd.args {
                enc.value(a);
            }
        }
        enc.u64(into_view.len() as u64);
        for iv in into_view {
            enc.str(&format!("{iv:?}"));
        }
        enc.u64(surfaces.len() as u64);
        enc.u64(renewed.len() as u64);
        enc.str(&format!("{shown:?}"));
        enc.u8(reuse.bits());
        enc.u64(deferred_edges.len() as u64);
        enc.u64(held_edges.len() as u64);
        enc.u64(device_holds.len() as u64);
        enc.u64(held_replies.len() as u64);
        enc.bool(live_times.is_empty());
        enc.u64(surface_records.len() as u64);
        for (k, v) in surface_records.iter() {
            enc.str(k);
            enc.str(v);
        }
        enc.u64(canvas_performance.len() as u64);
        for (k, v) in canvas_performance.iter() {
            enc.str(k);
            enc.str(v);
        }
        enc.u64(surface_refusals.len() as u64);
        for (k, v) in surface_refusals.iter() {
            enc.str(k);
            enc.str(v);
        }
        scrolled.canonical(&mut enc, &mut opaque);

        // 9. Instance tree (mounted component slots + virtualized collections/windows).
        match tree {
            None => enc.u8(0),
            Some(t) => {
                enc.u8(1);
                t.canonical(&mut enc, &visit_map, &mut opaque, &mut boundary_violations);
            }
        }

        // 10. Kernel (structural preorder tree, styles by content, wide-color occupancy).
        let ck = kernel.canonical(CanonicalKernelOptions {
            include_raw_epoch: options.include_raw_epoch_seed,
            quadratic_rescan_seed: options.quadratic_rescan_seed,
            visit_map: Some(&visit_map),
        });
        enc.tag(b"KERN");
        enc.bytes(&ck.bytes);
        opaque.extend(ck.opaque);
        boundary_violations.extend(ck.boundary_violations);

        let (bytes, runner_items) = enc.into_bytes();
        let work_items = runner_items + ck.work_items;
        let work_bytes = bytes.len();
        let _ = plan;

        CanonicalRunner {
            bytes,
            opaque,
            boundary_violations,
            visit_map,
            ticket_map,
            work_items,
            work_bytes,
        }
    }
}

fn encode_resource_row(
    plan: &Plan,
    row: &resources::ResourceRow,
    omit_cached: bool,
    enc: &mut CanonicalEncoder,
    opaque: &mut Vec<&'static str>,
) {
    let resources::ResourceRow {
        state,
        value,
        failed_args,
        failed_why,
        pending,
        current,
        overlay,
        store_reader,
        entropy_reader,
        contents_reader,
        reads_known,
        watching,
        stale,
        awaiting,
        waiting,
        kept_admitted,
        member,
        page_answers,
        inspection,
    } = row;
    let _ = (inspection, overlay);
    if waiting.is_some() {
        opaque.push("ResourceRow.waiting");
    }
    if member.is_some() {
        opaque.push("ResourceRow.member");
    }
    if page_answers.is_some() {
        opaque.push("ResourceRow.page_answers");
    }
    enc.items += 1;
    enc.bool(*pending);
    enc.bool(*current);
    enc.bool(*store_reader);
    enc.bool(*entropy_reader);
    enc.bool(*contents_reader);
    enc.bool(*reads_known);
    enc.bool(*stale);
    enc.bool(*awaiting);
    enc.bool(*kept_admitted);
    enc.u64(watching.len() as u64);
    for topic in watching {
        enc.str(topic);
    }
    if omit_cached {
        enc.u8(0xEE);
        return;
    }
    match value {
        None => enc.u8(0),
        Some(h) => {
            enc.u8(1);
            enc.value(h.get(plan));
        }
    }
    match state {
        None => enc.u8(0),
        Some(s) => {
            let ResourceState {
                inspection_generation,
                args,
                value,
                store_revision,
                placeholder,
                kept_seed,
                origin,
                answered_for,
                asleep,
                slept,
            } = s;
            let _ = (inspection_generation, store_revision, origin);
            enc.u8(1);
            enc.u64(args.len() as u64);
            for a in args {
                enc.value(a);
            }
            enc.value(value.get(plan));
            enc.bool(*placeholder);
            enc.bool(*kept_seed);
            enc.bool(*asleep);
            enc.bool(*slept);
            match answered_for {
                None => enc.u8(0),
                Some(af) => {
                    enc.u8(1);
                    enc.u64(af.len() as u64);
                    for a in af {
                        enc.value(a);
                    }
                }
            }
        }
    }
    match failed_args {
        None => enc.u8(0),
        Some(fa) => {
            enc.u8(1);
            enc.u64(fa.len() as u64);
            for a in fa {
                enc.value(a);
            }
        }
    }
    enc.bool(failed_why.is_some());
    if let Some(why) = failed_why {
        enc.str(&format!("{why:?}"));
    }
}

fn encode_pending_req(
    req: &PendingReq,
    ticket_map: &BTreeMap<u64, u64>,
    enc: &mut CanonicalEncoder,
) {
    let PendingReq {
        module,
        inspection_generation,
        refusal,
        refused,
        ticket,
        target,
        source,
        args,
        continuation,
        fetch,
        keepable,
        stream,
        upload,
        sent,
        grant,
        ask_again,
        module_again,
        effects,
        replay_unsafe,
        origin,
        write,
        held,
        long_poll,
        replied,
        reask_at,
        launch,
        reasks,
    } = req;
    let _ = (
        module,
        inspection_generation,
        continuation,
        fetch,
        keepable,
        origin,
        write,
        launch,
    );
    enc.items += 1;
    enc.u64(ticket_map.get(ticket).copied().unwrap_or(*ticket));
    enc.str(&format!("{target:?}"));
    enc.str(source);
    enc.u64(args.len() as u64);
    for a in args {
        enc.value(a);
    }
    enc.bool(*refused);
    enc.bool(refusal.is_some());
    enc.bool(*upload);
    enc.bool(*sent);
    enc.bool(grant.is_some());
    if let Some(g) = grant {
        enc.str(g);
    }
    enc.bool(*ask_again);
    enc.bool(module_again.is_some());
    enc.bool(*effects);
    enc.bool(*replay_unsafe);
    enc.bool(*held);
    enc.bool(*long_poll);
    enc.bool(*replied);
    enc.bool(reask_at.is_some());
    if let Some(at) = reask_at {
        enc.f64_bits(*at);
    }
    enc.u64(*reasks as u64);
    enc.bool(stream.is_some());
    if let Some(st) = stream {
        enc.u64(st.messages);
        enc.u64(st.coalesced);
    }
}

fn encode_queues(q: &queue::Queues, enc: &mut CanonicalEncoder) {
    let queue::Queues {
        waiting,
        sends,
        concluded,
        next_due,
        stalled,
        stopped_on_next,
    } = q;
    let _ = sends;
    enc.u64(waiting.len() as u64);
    for dq in waiting {
        enc.u64(dq.len() as u64);
    }
    enc.u64(concluded.len() as u64);
    for &c in concluded {
        enc.bool(c > 0);
    }
    enc.u64(next_due.len() as u64);
    for &due in next_due {
        enc.f64_bits(due);
    }
    enc.u64(stalled.len() as u64);
    for st in stalled {
        enc.bool(st.is_some());
    }
    enc.bool(*stopped_on_next);
}

fn encode_writes(w: &writes::Writes, enc: &mut CanonicalEncoder) {
    let writes::Writes { records, seq } = w;
    let _ = seq;
    enc.u64(records.len() as u64);
    for rec in records {
        let writes::WriteRecord {
            id,
            mutation,
            send,
            source,
            args,
            landed,
        } = rec;
        let _ = (id, send);
        enc.items += 1;
        enc.u64(*mutation as u64);
        enc.str(source);
        enc.u64(args.len() as u64);
        for a in args {
            enc.value(a);
        }
        match landed {
            None => enc.u8(0),
            Some(l) => {
                enc.u8(1);
                enc.value(&l.reply);
                enc.u64(l.showing.len() as u64);
                for &r in &l.showing {
                    enc.u64(r as u64);
                }
            }
        }
    }
}
