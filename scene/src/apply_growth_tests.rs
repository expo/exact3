//! Count the records read by a fixed navigation or geometry edit as the held scene grows.
use super::apply_tests::node_item;
use super::*;
use std::time::Instant;

const SIZES: [u32; 3] = [100, 1_000, 8_000];
#[cfg(exact_native)]
const SELECT_TOP_READS: usize = 4;

fn assert_growth(counts: [usize; 3], bound: usize) -> Refusal {
    if counts.iter().any(|&count| count > bound) {
        return Err(format!("counts {counts:?} exceed bound {bound}"));
    }
    if counts[1..].iter().any(|&count| count != counts[0]) {
        return Err(format!("counts {counts:?} vary with retained size"));
    }
    Ok(())
}

fn header(revision: u64, whole: u32) -> Header {
    Header {
        schema: SCHEMA,
        session: 1,
        generation: 1,
        revision,
        base: revision - 1,
        whole,
        ..Header::default()
    }
}

fn apply_edit(
    base: &Snapshot,
    delta: &Revision,
    seed: ApplySeed,
) -> (Snapshot, crate::apply_work::Work) {
    let mut scene = base.clone();
    scene.reset_work();
    let start = Instant::now();
    scene.apply_seeded(delta, seed).unwrap();
    let work = scene.work.finish();
    println!("{} nodes, {seed:?}: {work:?} in {:?}", base.items.len(), start.elapsed());
    (scene, work)
}

#[test]
fn navigation_url_and_first_inert_edits_read_only_changed_rows() {
    #[cfg(exact_native)]
    let selections = [false, true];
    #[cfg(not(exact_native))]
    let selections = [false];
    for selected in selections {
        let mut urls = [0; 3];
        let mut inert = [0; 3];
        let mut outlet = [0; 3];
        let mut seeded_outlet = [0; 3];
        let mut seeded_urls = [0; 3];
        let mut seeded_inert = [0; 3];
        #[cfg(exact_native)]
        let (mut select_top, mut seeded_select) = ([0; 3], [0; 3]);
        for (i, visits) in SIZES.into_iter().enumerate() {
            let root = node_item(1, 1, 0., 0, (2..2 + visits).collect());
            let leaves: Vec<_> =
                (2..2 + visits).map(|id| node_item(id, 1, 0., 0, vec![])).collect();
            let mut sides = Sides::default();
            for id in 2..2 + visits {
                let mut entry =
                    Entry::new(u64::from(id), id, 1, id, Presentation::Push as u32, 0, 0, 0);
                #[cfg(exact_native)]
                {
                    entry.presented_stack = u32::from(selected);
                }
                #[cfg(not(exact_native))]
                let _ = (&mut entry, selected);
                sides.entries.insert(entry.visit, (entry, format!("/visit/{id}")));
            }
            let items: Vec<_> = std::iter::once(&root).chain(&leaves).collect();
            let whole = encode(header(1, 1), &[1], &items, &sides, vec![]).unwrap();
            let mut base = Snapshot::default();
            base.apply(&whole).unwrap();
            assert_eq!(base.sides.entries.len(), visits as usize);
            let visit = u64::from(visits + 1);
            let mut url = Sides::default();
            url.entries.insert(visit, (sides.entries[&visit].0, "/new".into()));
            let url = encode(header(2, 0), &[1], &[], &url, vec![]).unwrap();
            // Toggle a leaf so the delta carries neither the root's child list nor any entry.
            let mut leaf = leaves.last().unwrap().clone();
            leaf.node.flags = flag::AUTHOREDINERT;
            let toggle = encode(header(2, 0), &[1], &[&leaf], &Sides::default(), vec![]).unwrap();
            assert!(!base.inert(leaf.node.node));
            let (after_url, work) = apply_edit(&base, &url, ApplySeed::None);
            urls[i] = work.entry_reads;
            assert_eq!(after_url.sides.entries[&visit].1, "/new");
            assert_eq!(
                (after_url.covered, after_url.modals),
                (base.covered.clone(), base.modals.clone())
            );
            let (after_inert, work) = apply_edit(&base, &toggle, ApplySeed::None);
            inert[i] = work.entry_reads;
            assert!(after_inert.inert(leaf.node.node));
            assert_eq!(after_inert.covered, base.covered);
            let mut rows = Sides::default();
            let mut former_top = sides.entries[&visit].0;
            former_top.order = 0;
            rows.entries.insert(visit, (former_top, "/moved".into()));
            let reorder = encode(header(2, 0), &[1], &[], &rows, vec![]).unwrap();
            let (after_order, work) = apply_edit(&base, &reorder, ApplySeed::None);
            outlet[i] = work.entry_reads;
            assert!(after_order.navigation_covered(visit as u32));
            assert!(!after_order.navigation_covered(visit as u32 - 1));
            assert_eq!(after_order.covered.len(), visits as usize - 1);
            seeded_outlet[i] =
                apply_edit(&base, &reorder, ApplySeed::RebuildCoverage).1.entry_reads;
            // Select the visible top: a tab appears, and every other entry stays covered.
            #[cfg(exact_native)]
            if !selected {
                let mut chosen = sides.entries[&visit].clone();
                chosen.0.presented_stack = 1;
                let mut rows = Sides::default();
                rows.entries.insert(visit, chosen);
                let select = encode(header(2, 0), &[1], &[], &rows, vec![]).unwrap();
                let (after_select, work) = apply_edit(&base, &select, ApplySeed::None);
                select_top[i] = work.entry_reads;
                assert_eq!(
                    (&after_select.covered, &after_select.modals),
                    (&base.covered, &base.modals)
                );
                seeded_select[i] =
                    apply_edit(&base, &select, ApplySeed::RebuildCoverage).1.entry_reads;
            }
            seeded_urls[i] = apply_edit(&base, &url, ApplySeed::RebuildCoverage).1.entry_reads;
            seeded_inert[i] = apply_edit(&base, &toggle, ApplySeed::RebuildCoverage).1.entry_reads;
        }
        // One incoming entry validation and one held shape read. No entry work for a flag edit.
        assert_growth(urls, 2).unwrap();
        assert_eq!(urls, [2; 3], "the counter records both URL entry reads");
        assert_growth(inert, 0).unwrap();
        // A changed stack top can read its departing and newly exposed entries.
        #[cfg(any(not(target_os = "ios"), exact_native))]
        {
            assert_growth(outlet, 4).unwrap();
            let refusal = assert_growth(seeded_outlet, 4).unwrap_err();
            assert!(refusal.contains("exceed bound"));
            println!("outlet rebuild refused: {refusal}");
        }
        // Selecting the visible top reads the changed row twice (validation and shape), then
        // the two outlet tops the mode change reevaluates.
        #[cfg(exact_native)]
        if !selected {
            assert_growth(select_top, SELECT_TOP_READS).unwrap();
            let refusal = assert_growth(seeded_select, SELECT_TOP_READS).unwrap_err();
            assert!(refusal.contains("exceed bound"));
            println!("selection rebuild refused: {refusal}");
        }
        let url_refusal = assert_growth(seeded_urls, 2).unwrap_err();
        let inert_refusal = assert_growth(seeded_inert, 0).unwrap_err();
        assert!(url_refusal.contains("exceed bound") && inert_refusal.contains("exceed bound"));
        println!("rebuilt coverage refused: {url_refusal}; {inert_refusal}");
    }
}

#[test]
fn a_leaf_frame_edit_does_not_read_its_ancestor_chain() {
    let (mut actual, mut seeded) = ([0; 3], [0; 3]);
    for (i, depth) in SIZES.into_iter().enumerate() {
        let mut base = Snapshot { header: header(1, 1), roots: vec![1], ..Snapshot::default() };
        for id in 1..=depth {
            let children = if id < depth { vec![id + 1] } else { vec![] };
            base.put_item(node_item(id, 1, 0., 0, children));
            if id > 1 {
                base.parents.insert(id, id - 1);
            }
        }
        assert_eq!(base.items.len(), depth as usize);
        let leaf = node_item(depth, 1, 19., 0, vec![]);
        let delta = encode(header(2, 0), &[1], &[&leaf], &Sides::default(), vec![]).unwrap();
        let (after, work) = apply_edit(&base, &delta, ApplySeed::None);
        assert_eq!((after.item(depth), after.parent(depth)), (Some(&leaf), Some(depth - 1)));
        assert_eq!(after.parents, base.parents);
        actual[i] = work.parent_reads;
        seeded[i] = apply_edit(&base, &delta, ApplySeed::WalkUnchangedParents).1.parent_reads;
    }
    assert_growth(actual, 0).unwrap();
    let refusal = assert_growth(seeded, 0).unwrap_err();
    assert!(refusal.contains("exceed bound"));
    println!("ancestor walk refused: {refusal}");
}

#[test]
fn appending_a_leaf_does_not_read_its_ancestor_chain() {
    let mut appended = [0; 3];
    for (i, depth) in SIZES.into_iter().enumerate() {
        let mut base = Snapshot { header: header(1, 1), roots: vec![1], ..Snapshot::default() };
        for id in 1..=depth {
            let children = if id < depth { vec![id + 1] } else { vec![] };
            base.put_item(node_item(id, 1, 0., 0, children));
            if id > 1 {
                base.parents.insert(id, id - 1);
            }
        }
        let last = node_item(depth, 1, 0., 0, vec![depth + 1]);
        let leaf = node_item(depth + 1, 1, 0., 0, vec![]);
        let append =
            encode(header(2, 0), &[1], &[&last, &leaf], &Sides::default(), vec![]).unwrap();
        let (after, work) = apply_edit(&base, &append, ApplySeed::None);
        assert_eq!((after.parent(depth + 1), after.item(depth)), (Some(depth), Some(&last)));
        appended[i] = work.parent_reads;
    }
    assert_growth(appended, 4).unwrap();

    let (mut writes, mut seeded) = ([0; 3], [0; 3]);
    for (i, width) in SIZES.into_iter().enumerate() {
        let mut base = Snapshot { header: header(1, 1), roots: vec![1], ..Snapshot::default() };
        base.put_item(node_item(1, 1, 0., 0, (2..=width).collect()));
        for id in 2..=width {
            base.put_item(node_item(id, 1, 0., 0, vec![]));
            base.parents.insert(id, 1);
        }
        let list = node_item(1, 1, 0., 0, (2..=width + 1).collect());
        let leaf = node_item(width + 1, 1, 0., 0, vec![]);
        let append =
            encode(header(2, 0), &[1], &[&list, &leaf], &Sides::default(), vec![]).unwrap();
        let (after, work) = apply_edit(&base, &append, ApplySeed::None);
        let (walk, extra) = apply_edit(&base, &append, ApplySeed::WalkUnchangedParents);
        assert_eq!(after.parents, walk.parents);
        assert_eq!(after.parent(width + 1), Some(1));
        writes[i] = work.parent_writes;
        seeded[i] = extra.parent_writes;
    }
    assert_growth(writes, 1).unwrap();
    assert!(assert_growth(seeded, 1).unwrap_err().contains("exceed bound"));
}

#[test]
fn sheet_boundary_survives_the_first_and_last_inert_flag() {
    let mut root = node_item(1, 1, 0., 0, vec![2, 3]);
    let sheet = node_item(2, 1, 0., flag::PRESSABLE, vec![]);
    let push = node_item(3, 1, 0., flag::PRESSABLE, vec![]);
    let mut sides = Sides::default();
    sides
        .entries
        .insert(1, (Entry::new(1, 2, 1, 1, Presentation::Sheet as u32, 0, 0, 0), "/sheet".into()));
    let whole = encode(header(1, 1), &[1], &[&root, &sheet, &push], &sides, vec![]).unwrap();
    let mut live = Snapshot::default();
    live.apply(&whole).unwrap();
    assert_eq!(live.reading_order(), [1, 2, 3]);
    for (revision, flags, expected) in [(2, flag::AUTHOREDINERT, &[2][..]), (3, 0, &[1, 2, 3][..])]
    {
        root.node.flags = flags;
        let delta = encode(header(revision, 0), &[1], &[&root], &Sides::default(), vec![]).unwrap();
        let (after, work) = apply_edit(&live, &delta, ApplySeed::None);
        assert_eq!(work.entry_reads, 0);
        assert_eq!(work.parent_reads, 0);
        assert_eq!(after.reading_order(), expected);
        assert!(!after.inert(2));
        live = after;
    }
}

/// Removing an outlet with the `k` visits in it, their content nodes and the visits themselves,
/// tests each referring visit against the change's entry removals by one search: `2k` (each
/// visit names the outlet and its content node). A scan of the removal list per visit is
/// refused at 100, 1,000 and 8,000 visits.
#[test]
fn removing_an_outlet_with_its_visits_searches_each_removal_once() {
    let (mut probes, mut scanned) = ([0; 3], [0; 3]);
    for (i, visits) in SIZES.into_iter().enumerate() {
        let contents: Vec<u32> = (3..3 + visits).collect();
        let root = node_item(1, 1, 0., 0, vec![2]);
        let outlet = node_item(2, 1, 0., 0, contents.clone());
        let leaves: Vec<_> = contents.iter().map(|&id| node_item(id, 1, 0., 0, vec![])).collect();
        let mut sides = Sides::default();
        for &id in &contents {
            let entry = Entry::new(u64::from(id), id, 2, id, Presentation::Push as u32, 0, 0, 0);
            sides.entries.insert(entry.visit, (entry, format!("/visit/{id}")));
        }
        let items: Vec<_> = [&root, &outlet].into_iter().chain(&leaves).collect();
        let whole = encode(header(1, 1), &[1], &items, &sides, vec![]).unwrap();
        let mut base = Snapshot::default();
        base.apply(&whole).unwrap();
        let mut removals = vec![Removal::new(outlet.node.key(), Table::Node as u32)];
        for leaf in &leaves {
            removals.push(Removal::new(leaf.node.key(), Table::Node as u32));
            removals.push(Removal::new(u64::from(leaf.node.node), Table::Entry as u32));
        }
        let bare = node_item(1, 1, 0., 0, vec![]);
        let delta = encode(header(2, 0), &[1], &[&bare], &Sides::default(), removals).unwrap();
        let (after, work) = apply_edit(&base, &delta, ApplySeed::None);
        assert!(after.sides.entries.is_empty() && after.items.len() == 1);
        probes[i] = work.removal_probes;
        scanned[i] = apply_edit(&base, &delta, ApplySeed::ScanRemovals).1.removal_probes;
    }
    println!("removal probes {probes:?}; scanned {scanned:?}");
    let bounds = SIZES.map(|visits| 2 * visits as usize);
    assert_eq!(probes, bounds, "one search per referring visit");
    for (count, bound) in scanned.into_iter().zip(bounds) {
        assert!(count > bound, "the scan seed stayed within {bound}: {scanned:?}");
    }
}

/// The core iOS catalogue keeps no entry index. There, removing one leaf that no entry names
/// reads every held entry (`n`), and a stack-top change recomputes coverage from every entry
/// (about `3n` reads). The bound it should meet is the index's: no read for the leaf and four
/// for the top, at every size.
#[test]
#[ignore = "states the core iOS fallback's present cost against the bound it should meet"]
fn core_ios_fallback_reads_follow_the_change() {
    let (mut scans, mut covers) = ([0; 3], [0; 3]);
    for (i, visits) in SIZES.into_iter().enumerate() {
        let unnamed = 2 + visits;
        let mut base = Snapshot::default();
        for id in 2..2 + visits {
            let entry = Entry::new(u64::from(id), id, 1, id, Presentation::Push as u32, 0, 0, 0);
            base.sides.entries.insert(entry.visit, (entry, format!("/visit/{id}")));
        }
        let gone: Ids = [unnamed].into_iter().collect();
        base.reset_work();
        assert_eq!(base.held_unbound(&gone, &Upserts::default(), |_| true), None);
        scans[i] = base.work.finish().entry_reads;
        let top = u64::from(1 + visits);
        base.sides.entries.get_mut(&top).unwrap().0.order = 0;
        base.reset_work();
        base.cover_reference();
        covers[i] = base.work.finish().entry_reads;
    }
    println!("core iOS fallback: dangling scan {scans:?}, coverage {covers:?}");
    let scan = assert_growth(scans, 0);
    let cover = assert_growth(covers, 4);
    assert!(scan.is_ok() && cover.is_ok(), "{scan:?}; {cover:?}");
}
