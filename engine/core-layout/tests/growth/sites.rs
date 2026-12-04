//! The runs of `1186/bounded-runs` that have been bounded, each bracketed alone where
//! the matrix reads it along a size: at the edge of the property's envelope for that
//! size and at a quarter of it, every call of the script that reaches the run is
//! under the bound, read as the matrix reads a world (`thrice`), and the layout the
//! script makes is accepted and is the one another schedule of polls gives. A run is
//! bounded on every way its host can reach it offered a unit: cancelled, rolled back a
//! unit a call, and at the call that ends it; and a poll, which takes one charge
//! whatever it is offered, offered every unit a budget holds too. Beside each stands its seed. A seed a script can make is made here; one that
//! takes the checkpoints out of the code is a change to the source, kept beside this
//! file (`seeds/`), which names the test that refuses it and what that test reads.
use super::worlds::Axis;
use super::{driver, envelopes, resident, scripts, thrice, worlds, Call, Judged, Trace, BOUND};
use exact_layout::{CanonicalTree, LineRecord};

/// The world of a size, and the largest that size is in the property's envelope.
fn edge(name: &str) -> (&'static Axis, usize) {
    assert!(!cfg!(debug_assertions), "the bound is a release build's");
    resident::WIRED.store(true, std::sync::atomic::Ordering::Relaxed);
    let axis = worlds::AXES.iter().find(|a| a.name == name);
    let axis = axis.expect("a world of the matrix");
    let cap = envelopes::limit(name, envelopes::PRODUCT).expect("a size of the envelope");
    (axis, cap as usize)
}

/// The dearest of a script's calls, printed with what it was read at.
fn dearest(what: &str, size: usize, unit: &str, calls: &[Judged]) -> (Call, u64) {
    let most = calls.iter().max_by_key(|call| call.1).expect("a call");
    println!(
        "SITE {what} at {size} {unit}: {} in {} ({}), {} calls, read {:?}",
        most.1,
        most.0.name(),
        most.2,
        calls.len(),
        most.3
    );
    (most.0, most.1)
}

/// The dearest reading of `call` among a script's calls, which made it.
fn most_of(calls: &[Judged], call: Call) -> u64 {
    let of = calls.iter().filter(|c| c.0 == call).map(|c| c.1);
    let most = of.max();
    most.unwrap_or_else(|| panic!("the script makes no {}", call.name()))
}

/// One layout of a world, every call of it offered a unit and under the bound. Offered
/// every unit a budget holds, the layout is one poll, which the property does not bound
/// (`layout/api/src/job.rs`, `step`) and is not held here; the job's drop and each step
/// of the release of what that poll left are. Both are accepted with one canonical
/// tree, whose longest list of lines is the one `expected`.
fn laid_out(
    what: &str,
    size: usize,
    unit: &str,
    build: &dyn Fn() -> worlds::World,
    expected: &dyn Fn(&[LineRecord]) -> bool,
) {
    let mut first: Option<CanonicalTree> = None;
    let mut read = |units: u32| {
        thrice(|t| {
            let tree = scripts::once(build(), units, t).expect("the layout is accepted");
            let first = first.get_or_insert_with(|| tree.clone());
            assert!(*first == tree, "{what} at {size} {unit}, {units} a poll");
        })
    };
    let calls = read(1);
    let (_, most) = dearest(what, size, unit, &calls);
    let whole = read(u32::MAX);
    let large = most_of(&whole, Call::OwnerStep).max(most_of(&whole, Call::Drop));
    let tree = first.expect("a layout");
    let lines = tree.lines.iter().max_by_key(|lines| lines.len());
    let lines = lines.expect("the layout holds lines");
    println!(
        "SITE {what} at {size} {unit}: {} fragments, {} lines, released whole in {large}",
        tree.fragments.len(),
        lines.len()
    );
    assert!(expected(lines), "{what} at {size} {unit}: not its lines");
    for call in [Call::Start, Call::Step, Call::Drop, Call::OwnerStep] {
        most_of(&calls, call);
    }
    assert!(most.max(large) <= BOUND, "{what} at {size} {unit}: {most}");
}

/// `layout/api/src/fragment.rs`, a list of lines offered to the arena: the lookup
/// takes its hash and compares 256 parts a charge, and a poll takes one charge
/// whatever budget it is offered (LLP 1186 §3.1), so a poll offered a unit and one
/// offered every unit are the same run at 16,384 styled spans and at the envelope's
/// 65,536. A poll offered every unit took a charge for as long as the budget lasted,
/// 176,448,507 at 65,536. Seeded by the lookup's polls read as one call, which is the
/// call that hashed and compared a list whole.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_list_of_lines_is_interned_a_bounded_part_a_poll_at_65_536_styled_spans() {
    let (axis, cap) = edge("fonts");
    for size in [cap / 4, cap] {
        let (job, lines) = scripts::accepted((axis.build)(size));
        assert!(!lines.1.is_empty(), "the list holds lines");
        for (what, units) in [("a unit a poll", 1), ("every unit a poll", u32::MAX)] {
            let read = (Call::InternLines, units);
            let polled = thrice(|t| scripts::offer(&job, lines.clone(), read, t));
            let what = format!("lines offered, {what}");
            let (_, most) = dearest(&what, size, axis.unit, &polled);
            assert!(most <= BOUND, "{size} {}: {most}", axis.unit);
        }
        let whole = thrice(|t| scripts::offer_whole(&job, lines.clone(), t));
        let (_, seeded) = dearest("lines offered, seeded", size, axis.unit, &whole);
        assert!(
            size < cap || seeded > BOUND,
            "the seed is not refused: {seeded}"
        );
    }
}

/// `layout/api/src/lines.rs`, a lookup of lines dropped before it ends: it freed every
/// line it was offered in that call. Its lines go to the arena it began in, which frees
/// one a step, so the drop and each call that drains the arena are under the bound at
/// 16,384 lines and at the envelope's 65,536. Seeded by
/// `seeds/lookup-dropped-whole.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_lookup_dropped_unfinished_leaves_its_lines_to_its_arena_at_65_536_lines() {
    let (axis, cap) = edge("lines");
    for size in [cap / 4, cap] {
        let calls = thrice(|t| scripts::lookup_dropped(size, t));
        let (_, most) = dearest("a lookup dropped", size, axis.unit, &calls);
        let dropped = most_of(&calls, Call::Drop);
        println!(
            "SITE the drop of a lookup at {size} {}: {dropped}",
            axis.unit
        );
        assert!(
            most <= BOUND,
            "a lookup dropped at {size} {}: {most}",
            axis.unit
        );
    }
}

/// `layout/api/src/incremental.rs`, a revalidation under a deep chain: the poll in
/// which a boundary holds walked every box above it five times (its depth, whether
/// the accepted layout asked it, the chain it is counted on, those counts, and the
/// mark it leaves on each), 1,080,205 instructions at 1,024 levels and 3,950,230 at
/// 3,772. Each walk takes a charge for every 64 levels and keeps its place, and a poll
/// takes one charge whatever budget it is offered, so every call of a kept job's turn
/// of each kind of edit, offered a unit, and every poll of it offered every unit, and
/// every call of the core driver's turns, is under the bound at 256 levels and at the
/// envelope's 1,024. A poll offered every unit read 1,428,296 at 1,024. Seeded by
/// `seeds/walks-unchecked.patch`, the walks with their checkpoints removed and
/// nothing else.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_revalidation_walks_the_boxes_above_a_boundary_a_bounded_part_a_poll_at_1_024_levels() {
    let (axis, cap) = edge("depth");
    for size in [cap / 4, cap] {
        let (mut most, mut polled) = (0, 0);
        for (kind, name, whole) in scripts::Kind::ALL {
            let calls = thrice(|t| scripts::kept((axis.build)(size), kind, t));
            most = most.max(dearest(name, size, axis.unit, &calls).1);
            polled = polled.max(most_of(&calls, Call::RevalidatePoll));
            // A turn is committed where its revalidation laid it out. One kind is refused
            // here: a text given to a box that a leaf measures.
            let laid_out = kind != scripts::Kind::SetText;
            let committed = |calls: &[Judged], call| calls.iter().any(|c| c.0 == call);
            assert_eq!(committed(&calls, Call::CommitLast), laid_out, "{name}");
            let calls = thrice(|t| scripts::kept_whole((axis.build)(size), kind, t));
            let offered = most_of(&calls, Call::RevalidatePollWhole);
            assert_eq!(committed(&calls, Call::CommitWhole), laid_out, "{whole}");
            println!("SITE {whole} at {size} {}: {offered} a poll", axis.unit);
            most = most.max(offered);
        }
        let calls = thrice(|t| driver::driven((axis.build)(size), t));
        most = most.max(dearest("core-driver", size, axis.unit, &calls).1);
        println!(
            "SITE the dearest poll of a revalidation at {size} {}: {polled}",
            axis.unit
        );
        assert!(most <= BOUND, "{size} {}: {most}", axis.unit);
    }
}

/// `text/engine/src/itemize.rs`, the script of a paragraph's brackets: a closing
/// bracket searched the open ones from the innermost for the one it closes, so each
/// that closed none read them all, 256 of them a poll: 999,390 instructions at 1,172
/// characters, half of them open and half closing none, and 808,706,563 at the
/// envelope's 1,048,576. The open brackets are indexed by the bracket that closes
/// them and written in parts, so every call of one layout is under the bound at
/// 262,144 characters and at 1,048,576, and the layout is accepted with the output
/// another schedule of polls gives. Seeded by `seeds/brackets-searched.patch`, the
/// search put back with every checkpoint kept.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_closing_bracket_finds_its_open_bracket_without_a_search_at_1_048_576_characters() {
    let (axis, cap) = edge("chars:closing-brackets");
    for size in [cap / 4, cap] {
        // The first line holds the letter before the brackets.
        let expected = |lines: &[LineRecord]| lines.len() == 2 && lines[1].glyphs.len() == size;
        let build = || (axis.build)(size);
        laid_out("one layout", size, axis.unit, &build, &expected);
    }
}

/// `layout/block/src/line_output.rs`, a block's lines hashed as they are written: a
/// line was hashed whole when the next was begun or the block published, and every
/// line again, in one poll, where the block had moved its lines. One line through the
/// block solver, three ways. A word of 1,048,576 glyphs in a box that centres its
/// content, moved once written: 339,777,000 in one poll, and 21,246,201 at 65,536. A
/// line of 16,384 glyphless intervals, the place of a directional mark each:
/// 413,180,622 at 1,048,576. A line of 4,096 atomic inline boxes: 2,328,179. A call
/// hashes 256 parts of what was written and publication 256 a charge, so every call
/// of each layout is under the bound, and each is accepted with the output another
/// schedule of polls gives. The moved word is read at the envelope's edge. The other
/// two are read under it, where the rest of their layouts holds: a line of directional
/// marks crosses near 70,000 of them, where its paragraph's list of items doubles
/// (`text/engine/src/items.rs:268`), and one of atomic boxes at its 7,169th, where the
/// block's table of their fragments doubles (`layout/block/src/inline.rs:309`): 721,309
/// instructions at 4,096 boxes and 2,840,047 at 16,384, and 273,275 and 285,361 where
/// that table has its room before. Seeded by `seeds/lines-hashed-whole.patch`, a call
/// that hashes every part it finds.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_block_hashes_its_lines_a_bounded_part_a_call() {
    edge("chars:long-word");
    let chars = envelopes::limit("chars:long-word", envelopes::PRODUCT).unwrap() as usize;
    for size in [chars / 4, chars] {
        let expected = |lines: &[LineRecord]| lines.len() == 1 && lines[0].glyphs.len() == size;
        let build = || worlds::shifted(size);
        laid_out("a moved line", size, "glyphs", &build, &expected);
    }
    for size in [4_096, 16_384] {
        let expected = |lines: &[LineRecord]| lines[0].text_ranges.len() == size;
        let build = || worlds::marks(size);
        laid_out("a line of marks", size, "intervals", &build, &expected);
    }
    for size in [1_024, 4_096] {
        let expected = |lines: &[LineRecord]| lines[0].atomics.len() == size;
        let build = || worlds::atomics(size);
        laid_out("a line of atomic boxes", size, "boxes", &build, &expected);
    }
}

/// `layout/api/src/incremental/rollback.rs`, a rollback of a turn that took back the
/// record of many held boundaries under a deep chain: a record was put back whole,
/// its boundary counted again on every box above it and 32 records a unit, 1,195,508
/// instructions a call at 1,024 levels over 64 rows. A record is put back 64 boxes at
/// a time, so every call of the turns that restyle the box above the rows, each
/// rollback a unit a call, is under the bound at 256 levels and at the envelope's
/// 1,024. Seeded by `seeds/boundary-put-back-whole.patch`, a record put back in one
/// turn of the rollback's loop.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_rollback_puts_a_held_boundary_back_a_bounded_part_a_call_at_1_024_levels() {
    let (axis, cap) = edge("depth:over-held-rows");
    for size in [cap / 4, cap] {
        let kind = scripts::Kind::SetStyle;
        let calls = thrice(|t| scripts::kept((axis.build)(size), kind, t));
        let (_, most) = dearest("kept:txn_set_style", size, axis.unit, &calls);
        let rollback = most_of(&calls, Call::Rollback);
        most_of(&calls, Call::CommitLast);
        println!(
            "SITE the dearest call of a rollback at {size} {}: {rollback}",
            axis.unit
        );
        assert!(most <= BOUND, "{size} {}: {most}", axis.unit);
    }
}

/// `layout/api/src/incremental/revalidate.rs`, the answers a revalidation keeps for
/// the boxes above those that changed: the table was dropped whole by the poll that
/// ends the revalidation, and by the call that ends the rollback of one abandoned,
/// every page of it in one call, 1,390,329 and 1,458,174 instructions at 65,536 boxes
/// whose keys share no page. The table goes to the arena, which frees a page a step,
/// so the call that ends a revalidation, a rollback and a commit, and every call of a
/// rollback and a commit, is under the bound at 16,384 such boxes and at the
/// envelope's 65,536. The polls between are not held here: the marks a turn keeps of
/// such boxes are a table that doubles (`layout/api/src/pages.rs:219`), a site the
/// record names. Seeded by `seeds/answers-dropped-whole.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn the_call_that_ends_a_revalidation_frees_its_answers_a_page_a_step_at_65_536_boxes() {
    let (axis, cap) = edge("sparse-keys");
    for size in [cap / 4, cap] {
        let kind = scripts::Kind::SetLeaf;
        let calls = thrice(|t| scripts::kept((axis.build)(size), kind, t));
        dearest("kept:txn_set_leaf", size, axis.unit, &calls);
        for call in [
            Call::RevalidateLast,
            Call::RollbackLast,
            Call::CommitLast,
            Call::Rollback,
            Call::Commit,
            Call::RevalidateDrop,
        ] {
            let most = most_of(&calls, call);
            println!("SITE {} at {size} {}: {most}", call.name(), axis.unit);
            let past = format!("{} past the bound at {size} {}", call.name(), axis.unit);
            assert!(most <= BOUND, "{past}: {most}");
        }
        let build = || (axis.build)(size);
        let mut steps = 0;
        let calls = thrice(|t| steps = scripts::abandoned(build(), kind, None, t));
        let quiet = &mut Trace::unread();
        let unpolled = scripts::abandoned(build(), kind, Some(0), quiet);
        for call in [Call::Retire, Call::OwnerStep] {
            let most = most_of(&calls, call);
            println!(
                "SITE a job retired with its answers kept, {} at {size} {}: {most}",
                call.name(),
                axis.unit
            );
            let past = format!("{} past the bound at {size} {}", call.name(), axis.unit);
            assert!(most <= BOUND, "{past}: {most}");
        }
        println!("SITE its owner takes {steps} steps, {unpolled} with none kept");
        assert!(steps > unpolled, "the revalidation kept no answers");
    }
}

/// `text/engine/src/itemize.rs`, a paragraph cancelled while its open brackets are
/// at their most: the frame holds them in parts of 256, and the release that takes
/// the frame frees every part, 4,096 of them at 1,048,576 open brackets. That is one
/// call, and it is under the bound, 105,563 instructions: a part freed is some tens
/// of them. The stack is seen full and not supposed so: the blocks of a part's size
/// that one release frees are counted (`resident::waiting`), each 512 polls across the
/// itemizer's pass, and from the fullest of those the last poll before the pass ends
/// is searched for, after which a release frees none of them. The cancellation read is
/// the one there, whose release frees every part the paragraph's brackets fill. The
/// parts are not handed to the arena, which would add the hand-off to every paragraph
/// for a call that is a tenth of the bound at the envelope's edge.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_paragraph_cancelled_with_its_brackets_open_is_released_under_the_bound() {
    /// 256 open brackets of 32 bytes.
    const PART: usize = 256 * 32;
    edge("chars:closing-brackets");
    let size = envelopes::limit("chars:closing-brackets", envelopes::PRODUCT).unwrap() as usize;
    let build = || worlds::open_brackets(size);
    let freed = |polls| scripts::cancelled(build(), polls, PART, &mut Trace::unread());
    let coarse: Vec<_> = (70_500..77_000)
        .step_by(512)
        .map(|polls| (freed(polls), polls))
        .collect();
    let &(parts, from) = coarse.iter().max().unwrap();
    // Between a poll that leaves the stack at its fullest yet and one that has let it go.
    let (mut held, mut gone, mut most) = (from, from + 512, parts);
    while gone - held > 1 {
        let middle = (held + gone) / 2;
        match freed(middle) {
            parts if parts >= most => (held, most) = (middle, parts),
            _ => gone = middle,
        }
    }
    println!("SITE the brackets are at their most after {held} polls: {most} parts");
    assert!(most >= size.div_ceil(256), "the stack is not full: {most}");
    let calls = thrice(|t| {
        scripts::cancelled(build(), held, PART, t);
    });
    let what = format!("cancelled at its fullest, after {held} polls");
    let (_, full) = dearest(&what, size, "characters", &calls);
    let before = thrice(|t| {
        scripts::cancelled(build(), 66_560, PART, t);
    });
    let (_, empty) = dearest("cancelled before the pass", size, "characters", &before);
    assert!(full > 4 * empty && full <= BOUND, "{full} over {empty}");
}

/// The dearest poll of a revalidation that stepped no frame: among them the polls in
/// which a frame waits for what its box saved.
fn dearest_wait(what: &str, size: usize, unit: &str, calls: &[Judged]) -> u64 {
    let waits = calls
        .iter()
        .filter(|call| call.0 == Call::RevalidatePoll && call.2 == "no frame");
    let waits: Vec<Judged> = waits.copied().collect();
    dearest(what, size, unit, &waits).1
}

/// Both of a kept layout read a part a poll, in the script just made: a poll its frame waits
/// in, and the frame laid out from what it read, in turns that were laid out. A frame that
/// took what it read and laid the column out whole would have asked a question a row.
fn resumes(what: &str, kept: &scripts::Kept) {
    assert!(!kept.refused, "{what}: a turn was refused");
    let waited = kept.waits > 0 && kept.resumed > 0;
    assert!(
        waited,
        "{what}: {} waits, {} resumed",
        kept.waits, kept.resumed
    );
    println!("SITE {what}: {} questions", kept.questions);
    assert!(kept.questions < 8, "{what}: {} questions", kept.questions);
}

/// `layout/api/src/incremental/children.rs`, retained sibling overlays: a column laid
/// out again from the layout it kept read every row that had held since, its
/// bookmark's overlays, in the call that asked it: 1,002,649 instructions at 3,404
/// overlays, 4,739,476 at 16,384 and 18,917,130 at the envelope's 65,536. They are read
/// a part a charge while the column's frame waits, so no poll of the wait grows with
/// them at 16,384 overlays or at 65,536: in the turn that adds a row, which reads every
/// overlay, and in the one that restyles the middle row, which reads those on both sides
/// of it. Seeded by `seeds/overlays-read-whole.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_column_reads_the_rows_that_held_a_bounded_part_a_poll_at_65_536_overlays() {
    let (axis, cap) = edge("sibling-overlays");
    for size in [cap / 4, cap] {
        for kind in [scripts::Kind::InsertShared, scripts::Kind::SetStyle] {
            let mut read = vec![];
            let calls = thrice(|t| read.push(scripts::resumed((axis.build)(size), kind, t)));
            let most = dearest_wait(&format!("{kind:?}"), size, axis.unit, &calls);
            assert!(most <= BOUND, "{size} {}: {most}", axis.unit);
            for kept in &read {
                resumes(&format!("{kind:?} at {size} {}", axis.unit), kept);
            }
            under(&format!("{kind:?}"), size, axis, &calls);
        }
    }
}

/// The dearest call of a script, which is to be under the bound.
fn under(what: &str, size: usize, axis: &Axis, calls: &[Judged]) {
    let (call, most) = dearest(what, size, axis.unit, calls);
    assert!(
        most <= BOUND,
        "{what} at {size} {}: {most} in {}",
        axis.unit,
        call.name()
    );
}

/// One layout of a world, every call of it under the bound, accepted with the output
/// another schedule of polls gives.
fn published(axis: &Axis, size: usize) {
    let mut first: Option<CanonicalTree> = None;
    let calls = thrice(|t| {
        let tree = scripts::once((axis.build)(size), 1, t).expect("the layout is accepted");
        first.get_or_insert(tree);
    });
    under("one layout", size, axis, &calls);
    let other = scripts::once((axis.build)(size), 64, &mut Trace::unread());
    assert!(other == first && other.is_some(), "{size} {}", axis.unit);
}

/// The polls of the core driver's flushes over a world, the turn that mounts its
/// boxes among them.
fn flushes(axis: &Axis, size: usize) -> Vec<Judged> {
    let calls = thrice(|t| driver::driven((axis.build)(size), t));
    let polls = calls.iter().filter(|call| call.0 == Call::CoreFlushPoll);
    polls.copied().collect()
}

/// `layout/api/src/fragment.rs`, a block's children published: the step that ended a
/// block's frame made its list of children and took a reference for each in one call,
/// 386,874 instructions at 7,516 children in a job's first layout and 1,512,291 at
/// 30,064, and three times that once a cancelled layout has left gaps in the arena's
/// directory (1,066,992 at 8,000, 10,622,182 at 65,536). The frame writes the list its
/// fragment will hold, a child and its reference a step, so at 16,384 children and at
/// the envelope's 65,536 every call is under the bound: of a job that lays out, is
/// written, cancelled and dropped, of a kept job's first layout and of the turn that
/// adds a child; and so is every poll of the core driver's flushes over as many rows,
/// each a boundary. Seeded by `seeds/children-held-at-the-end.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_block_writes_its_children_as_it_places_them_at_65_536_children() {
    let (axis, cap) = edge("children:first");
    for size in [cap / 4, cap] {
        let calls = thrice(|t| scripts::plain((axis.build)(size), t));
        under("plain", size, axis, &calls);
        for kind in [scripts::Kind::First, scripts::Kind::Insert] {
            let calls = thrice(|t| scripts::kept((axis.build)(size), kind, t));
            under(&format!("{kind:?}"), size, axis, &calls);
        }
        published(axis, size);
    }
    let (rows, cap) = edge("held-boundaries");
    for size in [cap / 4, cap] {
        under("the driver's flushes", size, rows, &flushes(rows, size));
    }
}

/// `layout/grid/src/lib.rs`, a grid's children published: as a block's, 361,888
/// instructions at 7,010 children and 3,287,201 at the envelope's 65,536 in a job's
/// first layout. The frame writes the list, and its list of the items it laid out, which
/// doubled and moved 32,768 of them in one step at the 32,769th, takes its room once.
/// Every call is under the bound of a job that lays out, is written, cancelled and
/// dropped at 16,384 children, and of one layout at 16,384 and at 65,536. Seeded by
/// `seeds/children-held-at-the-end.patch` and `seeds/grid-items-doubled.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_grid_writes_its_children_as_it_places_them_at_65_536_children() {
    let (axis, cap) = edge("grid-children");
    let calls = thrice(|t| scripts::plain((axis.build)(cap / 4), t));
    under("plain", cap / 4, axis, &calls);
    for size in [cap / 4, cap] {
        published(axis, size);
    }
}

/// `layout/flex/src/layout.rs`, a flex container's children published: as a block's,
/// 998,948 instructions at 19,740 children and 3,286,121 at the envelope's 65,536 in a
/// job's first layout. The frame writes the list, a column laid out from the layout it
/// kept writes over the kept one from its first changed row, and the frame's lists of
/// items and targets, which doubled and moved 32,768 items in one step at the 32,769th
/// (1,584,529 instructions), take their room once. At 16,384 and at 65,536
/// every call is under the bound: of a job that lays out, is written, cancelled and
/// dropped, and of one layout, over children on one line, over a line each and over rows
/// in a column; of a kept job's turns that add a row to that column and restyle its
/// middle row; and so is every poll of the core driver's flushes over the column. Seeded
/// by `seeds/children-held-at-the-end.patch` and `seeds/flex-items-doubled.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_flex_container_writes_its_children_as_it_places_them_at_65_536_children() {
    for name in ["flex-children", "flex-lines", "sibling-overlays"] {
        let (axis, cap) = edge(name);
        for size in [cap / 4, cap] {
            let calls = thrice(|t| scripts::plain((axis.build)(size), t));
            under(&format!("plain, {name}"), size, axis, &calls);
            published(axis, size);
        }
    }
    let (rows, cap) = edge("sibling-overlays");
    for size in [cap / 4, cap] {
        for kind in [scripts::Kind::InsertShared, scripts::Kind::SetStyle] {
            let calls = thrice(|t| scripts::kept((rows.build)(size), kind, t));
            under(&format!("{kind:?}"), size, rows, &calls);
        }
        under("the driver's flushes", size, rows, &flushes(rows, size));
    }
}

/// `text/engine/src/items.rs`, `text/engine/src/lines/paint.rs` and
/// `layout/block/src/inline.rs`: a paragraph's items are stored in chunks, its line's
/// `text_ranges` and `atomics` reserve their exact counts before emission, and its
/// atomic-fragment and piece-index maps use a chunked slab B-tree that never doubles.
/// Both worlds now hold at the edge of the envelope: 1,048,576 directional marks and
/// 65,536 atomic inline boxes on one line. Seeded by
/// `seeds/items-and-ranges-doubled.patch` and `seeds/atomic-fragments-doubled.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_line_of_marks_and_a_line_of_atomic_boxes_hold_at_the_edge_of_the_envelope() {
    let (_, chars) = edge("chars:directional-marks");
    for size in [chars / 4, chars] {
        let expected =
            |lines: &[LineRecord]| lines.len() == 1 && lines[0].text_ranges.len() == size;
        let build = || worlds::marks(size);
        laid_out("a line of marks", size, "characters", &build, &expected);
    }
    let (_, boxes) = edge("children:first");
    for size in [boxes / 4, boxes] {
        let expected = |lines: &[LineRecord]| lines.len() == 1 && lines[0].atomics.len() == size;
        let build = || worlds::atomics(size);
        laid_out("a line of atomic boxes", size, "boxes", &build, &expected);
    }
}

/// `layout/api/src/pages.rs` and `engine/core-layout/src/lib.rs`: a turn's marks over
/// boxes whose keys share no page (`NodeMarks`), a page table's sparse generations
/// (`Pages<V>`), and the core driver's undo log (`UndoLog`) all grow in bounded chunks
/// without doubling or shifting entries. Every call of a kept job's turns and of the
/// core driver's turns holds at 16,384 and at the envelope's 65,536 sparse boxes.
/// Seeded by `seeds/marks-table-doubled.patch` and `seeds/driver-undo-doubled.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_turn_over_sparse_keys_bounds_its_marks_and_driver_undo_at_65_536_boxes() {
    let (axis, cap) = edge("sparse-keys");
    for size in [cap / 4, cap] {
        for kind in [scripts::Kind::SetLeaf, scripts::Kind::SetStyle] {
            let calls = thrice(|t| scripts::kept((axis.build)(size), kind, t));
            under(&format!("{kind:?}"), size, axis, &calls);
        }
        let calls = thrice(|t| driver::driven((axis.build)(size), t));
        under("core-driver", size, axis, &calls);
    }
}

/// `layout/block/src/shaper.rs`: after a failed shaping reply, provisional shaping
/// steps in 1,024-byte chunks and gathers 4,096 glyphs a poll instead of shaping a
/// whole run in one poll. Every call of a failed-shaping run holds at 16,384 and
/// 65,536 lines and at 262,144 and 1,048,576 characters. Seeded by
/// `seeds/provisional-shaped-whole.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_step_after_a_failed_shaping_reply_shapes_a_bounded_part_a_call() {
    for name in ["lines", "chars:long-word"] {
        let (axis, cap) = edge(name);
        for size in [cap / 4, cap] {
            let calls = thrice(|t| scripts::failed((axis.build)(size), t));
            under(&format!("failed, {name}"), size, axis, &calls);
        }
    }
}

/// `layout/api/src/style.rs` and `layout/api/src/style/order.rs`: a wide parent keeps
/// a lazy order-statistic B-tree (`ChildOrder`) of its children's ordinals and
/// unsupported-subtree counts, so removing, reparenting, rolling back, or finding an
/// unsupported box at the end of a wide level runs in O(log n) without scanning or
/// renumbering sibling children. Holds at 16,384 and 65,536 children. Seeded by
/// `seeds/refusal-scanned-whole.patch` and `seeds/children-renumbered-whole.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_wide_level_edits_and_refuses_without_scanning_its_children_at_65_536_children() {
    let (refusal, cap) = edge("refusal:end-of-a-wide-level");
    for size in [cap / 4, cap] {
        let calls = thrice(|t| scripts::plain((refusal.build)(size), t));
        under("plain refusal", size, refusal, &calls);
        for kind in [scripts::Kind::SetStyle, scripts::Kind::Remove] {
            let calls = thrice(|t| scripts::kept((refusal.build)(size), kind, t));
            under(&format!("refusal {kind:?}"), size, refusal, &calls);
        }
    }
    let (children, cap) = edge("children:first");
    for size in [cap / 4, cap] {
        for kind in [scripts::Kind::Remove, scripts::Kind::Reparent] {
            let calls = thrice(|t| scripts::kept((children.build)(size), kind, t));
            under(&format!("children {kind:?}"), size, children, &calls);
        }
        let calls = thrice(|t| driver::driven((children.build)(size), t));
        under("children core-driver", size, children, &calls);
    }
}

/// `text/engine/src/itemize.rs`: font fallback calls are chunked to at most 256
/// graphemes per call with adjacent same-font runs merged, so fallback runs stay under
/// the bound at 16,384 and 65,536 runs. Seeded by `seeds/fallback-unbounded.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn fallback_runs_are_chunked_at_65_536_runs() {
    let (axis, cap) = edge("fallback-runs");
    for size in [cap / 4, cap] {
        let calls = thrice(|t| scripts::plain((axis.build)(size), t));
        under("plain", size, axis, &calls);
        published(axis, size);
    }
}

/// `text/engine/src/lines/paint.rs` and `layout/api/src/job.rs`: a paint job stores
/// per-slot glyphs in flat chunked pools rather than a heap `Vec` per slot and retires
/// its tables incrementally on drop, so cancelling a long word at its peak releases
/// under the bound at 262,144 and 1,048,576 characters. Seeded by
/// `seeds/paint-slots-not-flat.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_cancelled_long_word_releases_its_paint_storage_under_the_bound_at_1_048_576_characters() {
    let (axis, cap) = edge("chars:long-word");
    for size in [cap / 4, cap] {
        let build = || (axis.build)(size);
        let peak = std::cell::Cell::new(None);
        let calls = thrice(|t| scripts::peaked(build(), &build, &peak, t));
        under("peaked", size, axis, &calls);
    }
}

/// `layout/api/src/style.rs`, `layout/block/src/lib.rs`, `layout/block/src/lookahead.rs`
/// and `layout/flex/src/`: whitespace-only text detection checkpoints every 4,096 bytes
/// instead of scanning a whole paragraph in one poll. Holds at 262,144 and 1,048,576
/// characters. Seeded by `seeds/whitespace-scanned-whole.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn only_whitespace_text_is_scanned_a_bounded_part_a_poll_at_1_048_576_characters() {
    let (axis, cap) = edge("chars:only-whitespace");
    for size in [cap / 4, cap] {
        let calls = thrice(|t| scripts::plain((axis.build)(size), t));
        under("plain", size, axis, &calls);
        published(axis, size);
    }
}

/// `engine/core/src/layout_seam.rs` and `engine/core-layout/src/lib.rs`: the core
/// driver shares text storage via `Rc<str>` across `mount`, `set_text` and `set_kind`
/// and checkpoints `Monospace` measurement every 1,024 bytes. Every call of the
/// driver's turns holds at 262,144 and 1,048,576 three-byte directional marks and
/// closing brackets. Seeded by `seeds/monospace-scanned-whole.patch` and
/// `seeds/driver-text-copied.patch`.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn the_core_driver_measures_and_shares_long_text_a_bounded_part_a_poll_at_1_048_576_characters() {
    for name in ["chars:directional-marks", "chars:closing-brackets"] {
        let (axis, cap) = edge(name);
        for size in [cap / 4, cap] {
            let calls = thrice(|t| driver::driven((axis.build)(size), t));
            under(&format!("core-driver, {name}"), size, axis, &calls);
        }
    }
}
