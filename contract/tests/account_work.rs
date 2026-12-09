use exact_plan::collection::{AccountFrameWork, Admission, CollectionPlan, ORIGIN_ORDER_DIGEST};
use std::fmt::Write;
use std::time::Instant;

fn source(controls: usize, order: &str) -> String {
    let mut source = format!(
        "shape Entry\n  id: string\n  title: string\nshape Account\n  state: string\ncollection entries: Entry key id origin\n  order ({order})\n  partition account keep-sealed\ncomponent App\n  resource account = exactAccount() as shape Account\n",
    );
    for i in 0..controls {
        writeln!(
            source,
            "  action edit{i}\n    write entries.put(Entry(id=\"{i}\", title=\"{i}\"))"
        )
        .unwrap();
    }
    source += "  view\n    column\n";
    for i in 0..controls {
        writeln!(source, "      button \"Edit\" press=edit{i}").unwrap();
    }
    source += "      list virtualized=true height=384 estimated-item-height=48\n        for row in entries\n          row height=48\n            text row.title\n";
    source
}

fn account_work(
    controls: usize,
    order: &str,
    instrument: impl FnOnce(&CollectionPlan) -> usize,
) -> AccountFrameWork {
    let authored = source(controls, order);
    let start = Instant::now();
    let (plan, envelope) = super::compile_account_work(&authored, controls);
    let extra_frame_visits = instrument(&plan);
    let mut work = plan.account_frame_work();
    work.frame_site_visits += extra_frame_visits;
    let elapsed = start.elapsed();
    let (decoded, _) =
        CollectionPlan::decode_account(&envelope, Admission::Open, CollectionPlan::decode).unwrap();
    assert_eq!(decoded, plan);
    assert_eq!(decoded.projected_order().is_some(), order != "id");
    let sites = &plan.declaration().sites;
    assert_eq!(sites.len(), controls);
    assert_eq!(work.bytes, envelope.len());
    println!("controls={controls}, order={order}, {work:?}, compile={elapsed:?}");
    work
}

// The ordinary encoder takes seven site views: bytecode and statement framing,
// three argument passes, status checks and serialization. Each view charges one
// visit per site. The outer wrapper takes no site views and copies two payloads.
fn assert_account_bound(work: &AccountFrameWork, sites: usize) {
    assert_eq!(
        work.encodes, 1,
        "account lowering repeated the inner encode"
    );
    assert_eq!(work.blocks, 2);
    assert_eq!(work.payload_bytes + 4 + 8 + 2 * 4, work.bytes);
    assert_eq!(
        work.frame_site_visits, 0,
        "account framing revisited write sites"
    );
    assert_eq!(
        work.site_visits,
        7 * sites,
        "account encoding revisited write sites"
    );
}

#[test]
fn account_framing_has_constant_work() {
    for order in ["id", "title desc"] {
        for controls in [32, 256] {
            assert_account_bound(&account_work(controls, order, |_| 0), controls);
        }
    }
    let unpartitioned = "shape Note\n  id: string\n  title: string\n  updatedAt: number\ncollection notes: Note key id origin\n  order (updatedAt desc)\ncomponent Notebook\n  action add\n    write notes.add(Note(title=\"x\", updatedAt=1))\n  view\n    column\n      button \"Add\" press=add\n      list virtualized=true height=384 estimated-item-height=48\n        for row in notes\n          row height=48\n            text row.title\n";
    let (plan, envelope) = super::compile_account_work(unpartitioned, 0);
    assert_eq!(envelope[4..12], ORIGIN_ORDER_DIGEST.to_le_bytes());
    assert!(
        CollectionPlan::decode_account(&envelope, Admission::Open, CollectionPlan::decode).is_err()
    );
    assert_eq!(plan.account_frame_work().blocks, 0);
}

#[test]
fn seeded_account_rescans_controls() {
    for order in ["id", "title desc"] {
        for controls in [32, 256] {
            let work = account_work(controls, order, |plan| {
                let sites = &plan.declaration().sites;
                let before = sites.visits();
                for site in sites {
                    std::hint::black_box(site);
                }
                sites.visits() - before
            });
            assert_eq!(work.frame_site_visits, controls);
            assert_eq!(work.site_visits, 8 * controls);
            let refused = std::panic::catch_unwind(|| assert_account_bound(&work, controls));
            let failure = refused.expect_err("the framing law must refuse an extra traversal");
            assert!(failure
                .downcast_ref::<String>()
                .is_some_and(|message| message.contains("account framing revisited write sites")));
        }
    }
}

#[test]
fn seeded_second_inner_encode_on_a_clone_exceeds_the_same_bound() {
    for order in ["id", "title desc"] {
        for controls in [32, 256] {
            let work = account_work(controls, order, |plan| {
                CollectionPlan::from_plan(plan.plan().clone(), plan.declaration().clone()).unwrap();
                0
            });
            assert_eq!(work.encodes, 2);
            assert_eq!(work.site_visits, 15 * controls);
            let failure = std::panic::catch_unwind(|| assert_account_bound(&work, controls))
                .expect_err("the framing law must refuse a second encode of cloned sites");
            assert!(failure.downcast_ref::<String>().is_some_and(
                |message| message.contains("account lowering repeated the inner encode")
            ));
        }
    }
}
