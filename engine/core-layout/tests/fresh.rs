//! The fresh-layout law of the delegated seam (LLP 1190 C4), generated over a forest.
//!
//! After every turn of a generated sequence, kept or refused, everything the core
//! publishes from layout is what a fresh session built in the final state publishes:
//! each box's output whole, its scroll port, and the frame the driver last emitted for
//! it (rectangle, baseline, first line, participation and scroll bounds). A turn a
//! solver refuses is refused alike, under the same name, by a fresh session built in
//! the state the turn would have left; a turn the kept job lays out is laid out fresh.
//! A turn refused part-way (before any layout) or wholly (after its layout was read)
//! is rolled back, and the driver's tables and its kept job, written out whole, are
//! then what they were before it.
//!
//! The trees and edits are drawn by `generated`, from the tables admission reads: every
//! node kind, every edit the core hands the driver and every admitted property value
//! that reaches it; the coverage check fails for any of them never produced.
//!
//! The seeds are driver doubles: one withholds a frame, one keeps the scroll range of
//! a box whose frame stands, one leaves an edit behind a rollback.
#![forbid(unsafe_code)]
mod generated;
use generated::{sequence, Coverage, Seed};

const SEQUENCES: u64 = 96;
const TURNS: usize = 48;

#[test]
fn everything_published_is_a_fresh_layout_after_every_generated_turn() {
    let mut total = [0; 6];
    let mut coverage = Coverage::default();
    let mut failures = Vec::new();
    for sequence_index in 1..=SEQUENCES {
        let bits = sequence_index.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        match sequence(bits, Seed::None, TURNS, false, &mut coverage) {
            Ok(counts) => (0..6).for_each(|i| total[i] += counts[i]),
            Err(failure) => failures.push(failure),
        }
    }
    println!(
        "LAW fresh, forest: {SEQUENCES} sequences of {TURNS} turns; {} boxes compared whole; {} turns kept, {} refused part-way, {} refused wholly, {} refused by a solver and alike fresh; {} sequences fail",
        total[0], total[1], total[2], total[3], total[4], failures.len()
    );
    println!("COVERAGE {}", coverage.summary());
    for failure in &failures {
        let first: String = failure.lines().take(4).collect::<Vec<_>>().join("\n  ");
        println!("FAILS {first}");
    }
    assert!(
        coverage.unsent_promotions_in_flight > 0,
        "no promotion of a previously updated child during flight"
    );
    println!(
        "Promotions of unsent child updates during flight: {}",
        coverage.unsent_promotions_in_flight
    );
    let missing = coverage.missing();
    assert!(missing.is_empty(), "never generated: {missing:?}");
    assert!(
        failures.is_empty(),
        "{} of {SEQUENCES} sequences fail",
        failures.len()
    );
    assert!(total[2] > 0 && total[3] > 0, "both refusals are generated");
    for (seed, name) in [
        (Seed::StaleFrame, "withheld frame"),
        (Seed::LeftEdit, "left edit"),
        (Seed::StaleScroll, "stale scroll range"),
        (
            Seed::RefusesAlone,
            "a refusal a fresh session does not make",
        ),
    ] {
        let refused = (1..=SEQUENCES)
            .find_map(|s| sequence(s, seed, TURNS, false, &mut Coverage::default()).err())
            .unwrap_or_else(|| panic!("the seed is found: {name}"));
        println!(
            "SEED {name}: {}",
            refused.lines().next().unwrap_or_default()
        );
    }
}

/// The coverage check is seen to fail: a generator that never removes a native button
/// with its caption, or never draws one property, is named by it.
#[test]
fn the_coverage_check_names_what_was_never_generated() {
    let mut coverage = Coverage::default();
    sequence(
        0x9e37_79b9_7f4a_7c15,
        Seed::None,
        TURNS,
        false,
        &mut coverage,
    )
    .ok();
    let mut without_caption = coverage.clone();
    without_caption.edits[3] = 0;
    assert!(without_caption
        .missing()
        .contains(&"edit remove, promoting a caption".to_string()));
    let mut without_property = coverage.clone();
    let (property, _) = exact_core::style_ir::admitted::layout_values()[0];
    without_property.properties.remove(&property);
    assert!(without_property
        .missing()
        .contains(&format!("property {property:?}")));
    let mut without_kind = coverage;
    without_kind.kinds[2] = 0;
    assert!(without_kind.missing().contains(&"kind Field".to_string()));
}

/// The sequence that found a keyed row placed among the captions of a native button
/// ignored: the rows kept their order of mounting, and when the button was removed the
/// holder's first child was the wrong one, its baseline 2 where a fresh session's is 12.
#[test]
fn a_caption_moved_among_its_buttons_captions_keeps_its_place() {
    let found = sequence(
        0xd533_6963_eefb_a1f8,
        Seed::None,
        40,
        false,
        &mut Coverage::default(),
    );
    assert!(found.is_ok(), "{}", found.unwrap_err());
}

#[test]
fn a_promoted_child_publishes_its_rectangle_in_its_own_viewport() {
    use exact_core::layout_seam::{Constraints, LayoutKind};
    use exact_core::style_ir::{StylePropId, StyleValue};
    let (mut s, _) = generated::session(Seed::None, 0);
    let (parent, child) = s
        .turn(|t| {
            let parent = t.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(6400, 6400),
                generated::site(&[(StylePropId::PADDING, StyleValue::Length(640))]),
            )?;
            let child = t.layout_node(
                "a",
                Some(parent),
                LayoutKind::Text,
                Constraints::new(3200, 3200),
                Default::default(),
            )?;
            Ok((parent, child))
        })
        .unwrap();
    let before = s.reader().get(child).unwrap().layout.unwrap();
    assert_eq!((before.parent, before.rect.y), (Some(parent), 640));
    let first = s.take_revision().unwrap();
    s.acknowledge(first.epoch).unwrap();
    s.turn(|t| t.remove(parent)).unwrap();
    let after = s.reader().get(child).unwrap().layout.unwrap();
    let (mut fresh, _) = generated::session(Seed::None, 0);
    let root = fresh
        .turn(|t| {
            t.layout_node(
                "a",
                None,
                LayoutKind::Text,
                Constraints::new(3200, 3200),
                Default::default(),
            )
        })
        .unwrap();
    assert_eq!(after, fresh.reader().get(root).unwrap().layout.unwrap());
    let delta = s.take_revision().unwrap();
    assert!(
        delta.delta.records().any(|(edit, _)| matches!(edit,
        exact_core::scene_delta::NodeEdit::Updated(n) if n.id == child && n.layout == Some(after)))
    );
}

#[test]
fn a_dialog_tracks_only_its_own_root() {
    use exact_core::{
        layout_seam::{Constraints, LayoutKind::*},
        CoreSession,
    };
    let bounds = |width| Constraints::new(width * 64, 480 * 64);
    for kind in [Dialog, Container] {
        let mut s = CoreSession::new(1);
        s.set_layout_factory(Some(exact_core_layout::driver_all_without_inline));
        let (owner, other, dialog) = s
            .turn(|t| {
                let a = t.layout_node("", None, Container, bounds(320), Default::default())?;
                let b = t.layout_node("", None, Container, bounds(400), Default::default())?;
                let d = t.layout_node("", Some(a), kind, Default::default(), Default::default())?;
                Ok((a, b, d))
            })
            .unwrap();
        if kind == Container {
            s.turn(|t| t.dialog_block(dialog, true)).unwrap();
        }
        let width = |s: &CoreSession| s.layout_output(dialog).unwrap().rect.width;
        assert_eq!(width(&s), 320 * 64);
        for (root, expected) in [(other, 320), (owner, 500)] {
            s.turn(|t| t.constrain_root(root, bounds(500))).unwrap();
            assert_eq!(width(&s), expected * 64);
        }
    }
}

#[test]
fn a_table_promoted_out_of_a_caption_forms_its_children_like_a_fresh_table() {
    use exact_core::layout_seam::{Constraints, LayoutKind};
    use exact_core::style_ir::{Display, StylePropId, StyleValue};
    let layout = |owner: Option<LayoutKind>| {
        let (mut s, _) = generated::session(Seed::None, 0);
        let (parent, table, child) = s
            .turn(|t| {
                let parent = owner
                    .map(|kind| {
                        t.layout_node(
                            "",
                            None,
                            kind,
                            Constraints::new(6400, 6400),
                            Default::default(),
                        )
                    })
                    .transpose()?;
                let table = t.layout_node(
                    "",
                    parent,
                    LayoutKind::Table,
                    Constraints::default(),
                    generated::site(&[(StylePropId::DISPLAY, StyleValue::Display(Display::Grid))]),
                )?;
                let child = t.layout_node(
                    "",
                    Some(table),
                    LayoutKind::Container,
                    Constraints::default(),
                    generated::site(&[(StylePropId::HEIGHT, StyleValue::Length(2560))]),
                )?;
                Ok((parent, table, child))
            })
            .unwrap();
        s.turn(|t| {
            if let Some(parent) = parent {
                t.remove(parent)?;
            }
            t.layout_node(
                "",
                Some(table),
                LayoutKind::Svg,
                Constraints::default(),
                Default::default(),
            )
        })
        .unwrap();
        [table, child].map(|node| s.reader().get(node).unwrap().layout.unwrap().rect)
    };
    let fresh = layout(None);
    for owner in [LayoutKind::Svg, LayoutKind::Button] {
        assert_eq!(layout(Some(owner)), fresh, "{owner:?}");
    }
}
