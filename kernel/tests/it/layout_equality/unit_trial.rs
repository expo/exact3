//! Diagnostic readings; production comparisons remain unchanged.
use super::*;
#[test]
#[ignore = "layout unit trial measurement"]
fn retained_and_uncached_baseline_reading() {
    for seed in [138, 291] {
        for mode in [Comparison::Geometry, Comparison::Baseline] {
            let (world, first) = multicol_world(seed, mode);
            let mut differences = 0;
            size_cache::compare_with_check(seed, 30, world, first, mode, |a, b, context| {
                if a != b { differences += 1; eprintln!("UNIT_DRIFT {context}"); }
            });
            eprintln!("UNIT_RETAINED {seed} baseline={} {differences}", mode == Comparison::Baseline);
        }
    }
    let mut runs = 0;
    let mut different_runs = 0;
    for generator in ["random", "multicol", "panes"] {
    for seed in 1..=512 {
        let mut world = World { rng: Rng::new(seed, Comparison::Baseline), next_id: 1,
            live: Vec::new(), children: Vec::new(), log: Vec::new(), fixed: Vec::new() };
        let first = world.initial();
        let (mut world, first) = match generator {
            "multicol" => multicol_world(seed, Comparison::Baseline),
            "panes" => panes_world(seed, Comparison::Baseline),
            _ => (world, first),
        };
        let mut k = Kernel::with_monospace();
        k.set_size_cache_policy(taffy::tree::SizeCachePolicy::Off);
        k.apply(0, 0, &first).unwrap();
        k.compute_layout(1, Offer::definite(320.0, 480.0)).unwrap();
        let mut different = false;
        for round in 0..if generator == "multicol" { 30 } else { 40 } {
            k.apply(0, round + 1, &world.mutate()).unwrap();
            k.compute_layout(1, Offer::definite(320.0, 480.0)).unwrap();
            let mut fresh = k.rehydrate(Box::new(MonospaceMeasurer::default()));
            fresh.set_size_cache_policy(taffy::tree::SizeCachePolicy::Off);
            fresh.compute_layout(1, Offer::definite(320.0, 480.0)).unwrap();
            if frames(&k) != frames(&fresh) {
                different = true;
                eprintln!("UNIT_OFF {generator} seed={seed} round={round}");
            }
        }
        runs += 1;
        different_runs += usize::from(different);
    }
    }
    eprintln!("UNIT_OFF_TOTAL {different_runs}/{runs}");
}
#[test]
fn two_fractional_items_report_the_wrap_boundary() {
    use crate::browser_cases::{css_rows, lay_out_with, props};
    let k = lay_out_with(props(&css_rows("display:flex;flex-wrap:wrap;width:100px")),
        vec![(2, 1, css_rows("width:50.01px;height:10px;flex-shrink:0")),
             (3, 1, css_rows("width:50.01px;height:10px;flex-shrink:0"))], &[], &[]);
    eprintln!("UNIT_WRAP {:?} {:?}", k.node(2).unwrap().frame, k.node(3).unwrap().frame);
}
