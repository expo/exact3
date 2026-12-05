//! Bit-exact canonical projection of [`Interim`], [`Ledger`], [`ReplyBook`], and
//! [`ScrollReports`] (LLP 1196 D1a).
//!
//! Linked only when called by the verifier; unused apps link none of it (LLP 1172 P9).
use super::*;
use exact_runner::{CanonicalRunner, CanonicalRunnerOptions};

/// Options controlling W1 seeded faults for [`Interim::canonical`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CanonicalInterimOptions {
    pub include_raw_epoch_seed: bool,
    pub omit_stamp_relation_seed: bool,
    pub omit_first_slot_seed: bool,
    pub omit_cached_resources_seed: bool,
    pub force_opaque_seed: bool,
    pub quadratic_rescan_seed: bool,
}

/// Bit-exact canonical state of an [`Interim`] engine at a turn boundary.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalInterim {
    pub bytes: Vec<u8>,
    pub opaque: Vec<&'static str>,
    pub boundary_violations: Vec<&'static str>,
    pub work_items: usize,
    pub work_bytes: usize,
}

impl<S: Answering> Interim<S> {
    /// Exhaustively destructure [`Interim`], [`Ledger`], [`ReplyBook`], and [`ScrollReports`]
    /// without `..` so every future-relevant field is accounted for at compile time.
    #[doc(hidden)]
    pub fn canonical(&self, options: CanonicalInterimOptions) -> CanonicalInterim {
        let Interim {
            app,
            replies,
            reply_links,
            plan,
            links,
            input,
            canonical,
            map,
            edit,
            measure,
            viewport,
            runner,
            at,
            turns,
            forgotten_prefix,
            next_turn,
            #[cfg(test)]
            transfer_visits,
            #[cfg(test)]
            legacy_visits,
            #[cfg(test)]
            seed_legacy_rescan,
            #[cfg(test)]
            seed_second_transfer_scan,
            slot_snapshot,
            #[cfg(any(debug_assertions, exact_slot_tests))]
            slot_work,
            scene,
            declarations,
            #[cfg(exact_native)]
            native_decision,
            dialogs,
            publication,
            #[cfg(exact_canvas_draw)]
            draw_surfaces,
            #[cfg(all(exact_canvas_draw, exact_native, debug_assertions))]
            draw_native_visits,
            #[cfg(exact_native)]
            initial_insets,
            #[cfg(exact_native)]
            input_slots,
            #[cfg(all(exact_native, debug_assertions))]
            dialog_publisher_seed,
            #[cfg(exact_native)]
            native_given,
        } = self;
        #[cfg(all(exact_native, debug_assertions))]
        let _ = dialog_publisher_seed;

        // Excluded read-only provenance, the door journal with its retention counters, static
        // plan/links (reply collection is linked by use), and the derived slot snapshot.
        let _ = (
            app,
            plan,
            links,
            reply_links,
            input,
            canonical,
            map,
            edit,
            measure,
            turns,
            forgotten_prefix,
            next_turn,
            slot_snapshot,
            declarations,
        );
        #[cfg(test)]
        let _ = (
            transfer_visits,
            legacy_visits,
            seed_legacy_rescan,
            seed_second_transfer_scan,
        );
        #[cfg(any(debug_assertions, exact_slot_tests))]
        let _ = slot_work;
        #[cfg(all(exact_canvas_draw, exact_native, debug_assertions))]
        let _ = draw_native_visits;

        let mut bytes = Vec::with_capacity(2048);
        let mut opaque = Vec::new();
        let mut boundary_violations = Vec::new();
        let mut work_items = 1usize;

        bytes.extend_from_slice(b"EXI1");
        bytes.extend_from_slice(&viewport.width.to_bits().to_le_bytes());
        bytes.extend_from_slice(&viewport.height.to_bits().to_le_bytes());
        bytes.extend_from_slice(&viewport.font.to_bits().to_le_bytes());

        let (visit_map, ticket_map) = match runner {
            None => {
                bytes.push(0);
                (BTreeMap::new(), BTreeMap::new())
            }
            Some(r) => {
                bytes.push(1);
                let CanonicalRunner {
                    bytes: rb,
                    opaque: ro,
                    boundary_violations: rbv,
                    visit_map,
                    ticket_map,
                    work_items: rw,
                    work_bytes: _,
                } = r.canonical(CanonicalRunnerOptions {
                    include_raw_epoch_seed: options.include_raw_epoch_seed,
                    omit_first_slot_seed: options.omit_first_slot_seed,
                    omit_cached_resources_seed: options.omit_cached_resources_seed,
                    force_opaque_seed: options.force_opaque_seed,
                    quadratic_rescan_seed: options.quadratic_rescan_seed,
                });
                work_items += rw;
                opaque.extend(ro);
                boundary_violations.extend(rbv);
                bytes.extend_from_slice(&(rb.len() as u64).to_le_bytes());
                bytes.extend_from_slice(&rb);
                let mut src_bytes = Vec::new();
                r.data_ref().canonical_source(
                    &ticket_map,
                    &mut src_bytes,
                    &mut opaque,
                    &mut boundary_violations,
                );
                bytes.extend_from_slice(&(src_bytes.len() as u64).to_le_bytes());
                bytes.extend_from_slice(&src_bytes);
                (visit_map, ticket_map)
            }
        };

        let kernel = runner.as_ref().map(Runner::kernel);
        let ch = scene.canonical(kernel, options.omit_stamp_relation_seed);
        work_items += ch.work_items;
        opaque.extend(ch.opaque);
        boundary_violations.extend(ch.boundary_violations);
        bytes.extend_from_slice(&(ch.bytes.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&ch.bytes);

        encode_ledger(
            at,
            kernel,
            &visit_map,
            &ticket_map,
            options.omit_stamp_relation_seed,
            &mut bytes,
            &mut opaque,
            &mut boundary_violations,
            &mut work_items,
        );

        match replies {
            None => bytes.push(0),
            Some(book) => {
                bytes.push(1);
                encode_reply_book(
                    book,
                    &at.issued,
                    &ticket_map,
                    &mut bytes,
                    &mut boundary_violations,
                );
            }
        }

        // An image or drawing wrapper owns the publication door: its claim is not projected.
        if publication.is_some() {
            opaque.push("Interim.publication");
        }

        match dialogs {
            None => bytes.push(0),
            Some(carrier) => {
                bytes.push(1);
                carrier.publication().canonical(
                    &visit_map,
                    &mut bytes,
                    &mut opaque,
                    &mut boundary_violations,
                );
            }
        }

        #[cfg(exact_native)]
        {
            let _ = (native_decision, initial_insets, input_slots, native_given);
            opaque.push("Interim.native");
        }
        #[cfg(exact_canvas_draw)]
        if draw_surfaces.is_some() {
            opaque.push("Interim.draw_surfaces");
        }

        let work_bytes = bytes.len();
        CanonicalInterim {
            bytes,
            opaque,
            boundary_violations,
            work_items,
            work_bytes,
        }
    }

    /// Test-only helper for W1 seeded stamp-relation mutation: clears `Admission.stamp`.
    #[doc(hidden)]
    pub fn forget_input_stamp_for_test(&mut self) {
        self.scene.forget_input_stamp();
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_ledger(
    at: &Ledger,
    kernel: Option<&Kernel>,
    visit_map: &BTreeMap<u64, u64>,
    ticket_map: &BTreeMap<u64, u64>,
    omit_stamp_relation: bool,
    out: &mut Vec<u8>,
    opaque: &mut Vec<&'static str>,
    boundary_violations: &mut Vec<&'static str>,
    work_items: &mut usize,
) {
    let Ledger {
        #[cfg(debug_assertions)]
        input_seed,
        files,
        queue,
        issued,
        #[cfg(test)]
        reply_cost,
        #[cfg(test)]
        request_collections,
        work,
        cancelled,
        url,
        top,
        visits,
        routes,
        #[cfg(exact_native)]
        presented,
        refusal,
        scrolls,
        row_reuse,
        renewed_epoch,
        #[cfg(debug_assertions)]
        scroll_work,
    } = at;

    let _ = (files, refusal, row_reuse, renewed_epoch);
    #[cfg(debug_assertions)]
    let _ = (input_seed, scroll_work);
    #[cfg(test)]
    let _ = (reply_cost, request_collections);
    #[cfg(exact_native)]
    if presented.is_some() {
        opaque.push("Ledger.presented");
    }

    if !queue.is_empty() {
        boundary_violations.push("Ledger.queue");
    }
    out.extend_from_slice(&(queue.len() as u64).to_le_bytes());

    let mut live_issued: Vec<u64> = issued
        .iter()
        .filter(|(_, &status)| status == Verdict::Queued)
        .map(|(&t, _)| ticket_map.get(&t).copied().unwrap_or(t))
        .collect();
    live_issued.sort_unstable();
    out.extend_from_slice(&(live_issued.len() as u64).to_le_bytes());
    for ct in live_issued {
        *work_items += 1;
        out.extend_from_slice(&ct.to_le_bytes());
    }

    out.extend_from_slice(&(work.len() as u64).to_le_bytes());
    for item in work {
        *work_items += 1;
        let ct = ticket_map
            .get(&item.capability.ticket)
            .copied()
            .unwrap_or(item.capability.ticket);
        out.extend_from_slice(&ct.to_le_bytes());
        out.extend_from_slice(&(item.target.len() as u64).to_le_bytes());
        out.extend_from_slice(item.target.as_bytes());
        out.extend_from_slice(&(item.method.len() as u64).to_le_bytes());
        out.extend_from_slice(item.method.as_bytes());
        out.extend_from_slice(&(item.url.len() as u64).to_le_bytes());
        out.extend_from_slice(item.url.as_bytes());
        out.extend_from_slice(&(item.headers.len() as u64).to_le_bytes());
        for (k, v) in &item.headers {
            out.extend_from_slice(&(k.len() as u64).to_le_bytes());
            out.extend_from_slice(k.as_bytes());
            out.extend_from_slice(&(v.len() as u64).to_le_bytes());
            out.extend_from_slice(v.as_bytes());
        }
        out.extend_from_slice(&(item.body.len() as u64).to_le_bytes());
        out.extend_from_slice(&item.body);
        out.push(u8::from(item.forced));
    }

    out.extend_from_slice(&(cancelled.len() as u64).to_le_bytes());
    for &t in cancelled {
        let ct = ticket_map.get(&t).copied().unwrap_or(t);
        out.extend_from_slice(&ct.to_le_bytes());
    }

    out.extend_from_slice(&(url.len() as u64).to_le_bytes());
    out.extend_from_slice(url.as_bytes());
    let mapped_top = visit_map.get(top).copied().unwrap_or(*top);
    out.extend_from_slice(&mapped_top.to_le_bytes());

    out.extend_from_slice(&(visits.len() as u64).to_le_bytes());
    for (id, vurl) in visits {
        *work_items += 1;
        let cid = visit_map.get(id).copied().unwrap_or(*id);
        out.extend_from_slice(&cid.to_le_bytes());
        out.extend_from_slice(&(vurl.len() as u64).to_le_bytes());
        out.extend_from_slice(vurl.as_bytes());
    }
    out.extend_from_slice(&(routes.len() as u64).to_le_bytes());
    for (id, route) in routes {
        *work_items += 1;
        let cid = visit_map.get(id).copied().unwrap_or(*id);
        out.extend_from_slice(&cid.to_le_bytes());
        out.extend_from_slice(&route.to_le_bytes());
    }

    #[cfg(exact_native)]
    let reports = scrolls.as_deref();
    #[cfg(not(exact_native))]
    let reports = Some(scrolls);
    match reports {
        None => out.push(0),
        Some(sr) => {
            out.push(1);
            encode_scroll_reports(sr, kernel, omit_stamp_relation, out, opaque, work_items);
        }
    }
}

fn encode_scroll_reports(
    reports: &input::ScrollReports,
    kernel: Option<&Kernel>,
    omit_stamp_relation: bool,
    out: &mut Vec<u8>,
    _opaque: &mut Vec<&'static str>,
    work_items: &mut usize,
) {
    let input::ScrollReports {
        offsets,
        #[cfg(exact_native)]
        layout,
        offsets_epoch,
        interactive,
        #[cfg(test)]
        retirement_visits,
        #[cfg(test)]
        force_retirement,
    } = reports;
    let _ = interactive;
    #[cfg(exact_native)]
    let _ = layout;
    #[cfg(test)]
    let _ = (retirement_visits, force_retirement);

    if !omit_stamp_relation {
        let current = kernel.is_some_and(|k| *offsets_epoch == k.epoch());
        out.push(u8::from(current));
    }

    if offsets.is_empty() {
        out.extend_from_slice(&0u64.to_le_bytes());
        return;
    }

    // Map live `Node` (`ViewId`) keys to structural preorder positions so raw ViewIds do not leak.
    let mut positions: BTreeMap<Node, u64> = BTreeMap::new();
    if let Some(k) = kernel {
        let mut idx = 0u64;
        for root in k.roots() {
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                positions.insert(id, idx);
                idx += 1;
                if let Some(node) = k.node(id) {
                    for child in node.children().into_iter().rev() {
                        stack.push(child);
                    }
                }
            }
        }
    }
    let mut entries: Vec<(bool, u64, u64)> = offsets
        .iter()
        .map(|(&id, &off)| match positions.get(&id) {
            Some(&pos) => (true, pos, off.to_bits()),
            None => (false, 0, off.to_bits()),
        })
        .collect();
    entries.sort_unstable();
    out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
    for (live, pos, bits) in entries {
        *work_items += 1;
        out.push(u8::from(live));
        out.extend_from_slice(&pos.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
    }
}

fn encode_reply_book<C: ClockStorage>(
    book: &ReplyBook<C>,
    issued: &BTreeMap<Ticket, Verdict>,
    ticket_map: &BTreeMap<u64, u64>,
    out: &mut Vec<u8>,
    boundary_violations: &mut Vec<&'static str>,
) {
    let ReplyBook {
        epoch,
        clock,
        posted_stamps,
        #[cfg(test)]
        omit,
        #[cfg(test)]
        input_cost,
        #[cfg(test)]
        read_owner_twice,
        #[cfg(test)]
        queue_seed,
        #[cfg(test)]
        queue_visits,
        last_owner,
        owners,
    } = book;
    let _ = (epoch, clock, last_owner);
    #[cfg(test)]
    let _ = (omit, input_cost, read_owner_twice, queue_seed, queue_visits);

    if !posted_stamps.entries.is_empty() {
        boundary_violations.push("ReplyBook.posted_stamps");
    }
    out.extend_from_slice(&(posted_stamps.entries.len() as u64).to_le_bytes());

    let mut live_owners: Vec<u64> = owners
        .keys()
        .filter(|t| issued.get(t) == Some(&Verdict::Queued))
        .map(|&t| ticket_map.get(&t).copied().unwrap_or(t))
        .collect();
    live_owners.sort_unstable();
    out.extend_from_slice(&(live_owners.len() as u64).to_le_bytes());
    for ct in live_owners {
        out.extend_from_slice(&ct.to_le_bytes());
    }
}
