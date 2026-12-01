use exact_collection_api::*;

#[path = "model/apart.rs"]
mod apart;
#[path = "model/apart_bounds.rs"]
mod apart_bounds;
#[path = "model/bounds.rs"]
mod bounds;
#[path = "model/commit_maintenance.rs"]
mod commit_maintenance;
#[allow(dead_code)]
#[path = "model/counted.rs"]
mod counted;
#[path = "model/durable.rs"]
mod durable;
#[path = "model/maintenance.rs"]
mod maintenance;
#[path = "model/mark_seeds.rs"]
mod mark_seeds;
#[path = "model/mark_work.rs"]
mod mark_work;
#[path = "model/marks.rs"]
mod marks;
#[path = "model/open_refusal.rs"]
mod open_refusal;
#[path = "model/point.rs"]
mod point;
#[path = "model/point_work.rs"]
mod point_work;

#[path = "model/drive.rs"]
mod drive;
#[path = "model/generate.rs"]
mod generate;

#[path = "model/page_candidate.rs"]
mod candidate_pages;
#[path = "model/consumer.rs"]
mod consumer;
#[path = "model/fixture.rs"]
mod fixture;
#[path = "model/order.rs"]
mod order;
#[path = "model/page_stamps.rs"]
mod page_stamps;
#[path = "model/page_work.rs"]
mod page_work;
#[path = "model/pages.rs"]
mod pages;
#[path = "model/port_holes.rs"]
mod port_holes;
#[path = "model/price.rs"]
mod price;
#[path = "model/reference.rs"]
mod reference;
#[path = "model/window.rs"]
mod window;
#[path = "model/window_candidate.rs"]
mod window_candidate;

use consumer::{Answer, Consumer};
use fixture::*;
use generate::Seed;

fn check_receipt(
    consumer: &mut Consumer,
    receipt: Receipt,
    expected: &Answer,
    demand: &Demand,
) -> Result<(), &'static str> {
    consumer.apply(roundtrip(&receipt), (1, 1, 1), demand, 1)?;
    if consumer.answer().map(|a| &a.rows) != Some(&expected.rows) {
        return Err("decoded consumer rows differ from the reference");
    }
    if consumer.answer() != Some(expected) {
        return Err("decoded consumer head, anchor or edges differ from the reference");
    }
    Ok(())
}

fn tied_receipt(
    produce: impl FnOnce(&reference::Reference<'_>, &Demand, &Answer) -> Result<Receipt, &'static str>,
) -> Result<(), &'static str> {
    let (reference, demand) = generate::tied();
    let expected = reference.window(&demand, [false; 2]).unwrap();
    assert_eq!(
        expected
            .rows
            .iter()
            .map(|row| &row.at.identity.key)
            .collect::<Vec<_>>(),
        [&key("a"), &key("a\0")]
    );
    let receipt = produce(&reference, &demand, &expected)?;
    check_receipt(&mut Consumer::default(), receipt, &expected, &demand)
}

#[test]
fn window_matches_reference() {
    tied_receipt(|reference, demand, expected| Ok(reference.receipt(demand, expected, None, 0)))
        .unwrap();
    let observed = generate::schedule(Seed::None).observed;
    observed.floors().unwrap();
    println!("{observed:?}");
    for (schema, fields) in [(&SCHEMA, 15), (&MIXED_SCHEMA, 28)] {
        let (cases, steps) = generate::descriptor_steps(schema);
        drive::Drive::with_schema(schema).run(steps);
        assert_eq!(cases.fields, fields);
        if std::ptr::eq(schema, &MIXED_SCHEMA) {
            assert_eq!(cases.scalars, [4, 4, 6, 4, 6, 4], "scalar arms below floor");
            assert_eq!(cases.keys, [2; 6], "primary-key scalar arms below floor");
            assert_eq!(
                cases.order_by_direction, [[1; 6]; 2],
                "order scalar arms below floor in either direction"
            );
        }
        println!(
            "generated {fields} field changes, scalar arms {:?}",
            cases.scalars
        );
    }
}

#[test]
fn seeded_receipt_omits_tied_key() {
    let error = tied_receipt(|reference, demand, expected| {
        let mut receipt = reference.receipt(demand, expected, None, 0);
        let Changes::Reset(rows) = &mut receipt.changes else {
            unreachable!()
        };
        assert_eq!(rows.pop().unwrap().at.identity.key, key("a\0"));
        Ok(receipt)
    })
    .unwrap_err();
    assert_eq!(error, "decoded consumer rows differ from the reference");
    println!("{error}");
}

#[test]
fn seeded_generated_floors() {
    let error = generate::schedule(Seed::RefuseBatches)
        .observed
        .floors()
        .unwrap_err();
    assert!(error
        .iter()
        .any(|line| line == "accepted batches below floor 1"));
    println!("{}", error[0]);

    let errors = generate::schedule(Seed::NeverMove)
        .observed
        .floors()
        .unwrap_err();
    assert_eq!(errors, ["Move receipt edits below floor 1"]);
    println!("{}", errors[0]);

    let errors = generate::schedule(Seed::NoHoleEdges)
        .observed
        .floors()
        .unwrap_err();
    assert_eq!(
        errors,
        [
            "low Hole edges below floor 1",
            "high Hole edges below floor 1"
        ]
    );
    println!("{}", errors.join(", "));
}

#[test]
fn window_matches_candidate() {
    point::compare_backends();
}

#[test]
fn window_matches_candidate_marks() {
    marks::compare_backends();
}

#[test]
fn window_matches_candidate_pages() {
    candidate_pages::compare_backends();
}

#[test]
fn move_observations_include_the_associated_body_update() {
    let observed = generate::schedule(Seed::SkipBodyEdit).observed;
    assert!(
        observed.edits[drive::EditKind::Update as usize] > 0,
        "the move's actual body update was discarded by the tally"
    );
}

#[test]
fn fields_apart_scan_as_inline() {
    apart::compare_backends();
}

#[test]
fn seeded_apart_equality_on_length_alone_is_refused() {
    let error = apart::seeded(apart::Seed::LengthOnly);
    println!("{error}");
    assert!(
        error.starts_with("step 3: lookup of \"m012\" differs"),
        "{error}"
    );
}

#[test]
fn seeded_apart_null_edit_that_keeps_its_key_is_refused() {
    let error = apart::seeded(apart::Seed::NullKeepsKey);
    println!("{error}");
    assert!(
        error.starts_with("step 6: lookup of \"m036\" differs"),
        "{error}"
    );
}

#[test]
fn seeded_apart_delete_that_keeps_its_key_is_refused() {
    let error = apart::seeded(apart::Seed::DeleteKeepsKey);
    println!("{error}");
    assert!(
        error.starts_with("step 8: lookup of \"m023\" differs"),
        "{error}"
    );
}

#[test]
fn marking_a_field_of_a_collection_with_rows_needs_a_refill() {
    use exact_store_api::StoreDirectory;
    let directories = exact_store_memory::Directories::default();
    let path = std::path::Path::new("v1");
    apart::version_one(&|| directories.open(path, 1).unwrap(), &|store| {
        directories.close(store).unwrap()
    })
    .unwrap();
    #[cfg(not(target_arch = "wasm32"))]
    {
        use exact_store_sqlite::SqliteDirectory;
        let dir = tempfile::tempdir().unwrap();
        apart::version_one(
            &|| SqliteDirectory::open_exclusive(dir.path(), 1).unwrap(),
            &|store| SqliteDirectory.close(store).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn layout_sets_change_together_or_refused_open_preserves_every_collection() {
    use exact_store_api::StoreDirectory;
    let dirs = exact_store_memory::Directories::default();
    apart::atomic_open(
        &|name| dirs.open(std::path::Path::new(name), 1).unwrap(),
        &|store| dirs.close(store).unwrap(),
    )
    .unwrap();
    #[cfg(not(target_arch = "wasm32"))]
    {
        use exact_store_sqlite::SqliteDirectory;
        let dir = tempfile::tempdir().unwrap();
        let paths = ["batch", "row"].map(|name| dir.path().join(name));
        for path in &paths {
            std::fs::create_dir(path).unwrap();
        }
        apart::atomic_open(
            &|name| SqliteDirectory::open_exclusive(&dir.path().join(name), 1).unwrap(),
            &|store| SqliteDirectory.close(store).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn refused_open_loads_jobs_before_writing_layouts() {
    apart::damaged_job_open().unwrap();
}

#[test]
fn sourced_collections_accept_present_empty_field_layouts_in_both_open_paths() {
    apart::empty_layouts();
}

#[test]
fn seeded_refused_opens_cannot_write_even_with_the_same_key_families() {
    apart::seeds_of_refused_open();
}

#[test]
fn a_damaged_field_refuses_only_its_row() {
    use exact_store_api::StoreDirectory;
    let directories = exact_store_memory::Directories::default();
    apart::damaged(&|| {
        directories
            .open(std::path::Path::new("damaged"), 1)
            .unwrap()
    })
    .unwrap();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = tempfile::tempdir().unwrap();
        apart::damaged(&|| {
            exact_store_sqlite::SqliteDirectory::open_exclusive(dir.path(), 1).unwrap()
        })
        .unwrap();
    }
}

#[test]
fn a_changed_set_of_fields_apart_is_refused_at_open() {
    use exact_store_api::StoreDirectory;
    let directories = exact_store_memory::Directories::default();
    let path = std::path::Path::new("changed");
    let result = apart::changed_mark(&|| directories.open(path, 1).unwrap(), &|store| {
        directories.close(store).unwrap()
    });
    println!("{result:?}");
    result.unwrap();
    #[cfg(not(target_arch = "wasm32"))]
    {
        use exact_store_sqlite::SqliteDirectory;
        let dir = tempfile::tempdir().unwrap();
        apart::changed_mark(
            &|| SqliteDirectory::open_exclusive(dir.path(), 1).unwrap(),
            &|store| SqliteDirectory.close(store).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn a_remove_deletes_field_keys_without_a_record() {
    use exact_store_api::StoreDirectory;
    let directories = exact_store_memory::Directories::default();
    let path = std::path::Path::new("stray");
    apart::remove_without_record(&|| directories.open(path, 1).unwrap()).unwrap();
}

#[test]
fn fields_apart_are_bounded_by_one_rows_delete_record() {
    let mut failures = Vec::new();
    let most = apart_bounds::bound_from_store_constants();
    assert_eq!(exact_collection::layout::MAX_APART, most);
    // 4,200 nullable fields apart and a 1,000-byte key: one row's deletes pass the batch cap.
    // 1,000 rows, a 980-byte key and three fields apart: one reclaim slice passes it.
    // Two fields apart and a 1,000-byte key: one row's deletes pass the delete record.
    let sequences = [
        (4_200, 2, 1_000, false),
        (3, 1_000, 980, false),
        (2, 20, 1_000, true),
    ];
    for (apart, rows, key, full) in sequences {
        match apart_bounds::sequence(apart, rows, key, full) {
            Ok(None) => {}
            other => failures.push(format!(
                "{apart} apart, {rows} rows, {key:?}-byte key: {other:?}"
            )),
        }
    }
    // The most allowed reclaims at the allowance and in full slices.
    for (rows, full) in [(1_000, false), (40, true)] {
        let (apart, key) = (most, 1_000);
        let found = apart_bounds::sequence(apart, rows, key, full);
        println!("{apart} apart, {rows} rows, {key:?}-byte key: {found:?}");
        match found {
            Ok(Some(found))
                if found.starts_with("remove Accepted")
                    && found.contains("last Some(Ok(false))") => {}
            other => failures.push(format!("{apart} apart, {rows} rows: {other:?}")),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn fixed_width_descriptors_have_the_same_bound_of_one() {
    let fixed = |primary_width, order_width| {
        let fields = (1..=503)
            .map(|number| Field {
                number,
                scalar: Scalar::Unsigned,
                nullable: false,
                apart: None,
            })
            .chain([504, 505].map(|number| Field {
                number,
                scalar: Scalar::Bytes,
                nullable: true,
                apart: APART,
            }))
            .collect::<Vec<_>>();
        let primary = (1..=primary_width).collect::<Vec<_>>();
        let order = (1..=order_width)
            .map(|field| Projection {
                field,
                descending: false,
            })
            .collect::<Vec<_>>();
        Descriptor {
            sources: &[Source {
                id: CHAT,
                collections: &[MESSAGES],
            }],
            collections: &[Collection {
                id: MESSAGES,
                holding: Holding::Windowed,
                shape: 1,
                version: 1,
                prefix_len: 0,
                fields: &fields,
                primary: &primary,
                order: &order,
            }],
        }
        .validate()
    };
    for (primary, order) in [(1, 0), (252, 0), (1, 503)] {
        assert_eq!(
            fixed(primary, order),
            Err(DescriptorError::ApartCount(MESSAGES)),
            "{primary} key components, {order} order projections"
        );
    }
}

#[test]
fn a_version_two_record_is_frozen() {
    use exact_store_api::StoreDirectory;
    let directories = exact_store_memory::Directories::default();
    let path = std::cell::Cell::new(0);
    apart::frozen_v2(&|| {
        path.set(path.get() + 1);
        directories
            .open(std::path::Path::new(&format!("v2-{}", path.get())), 1)
            .unwrap()
    })
    .unwrap();
}

#[test]
fn a_superseded_point_keeps_its_field_for_the_newer_commit() {
    apart::superseded_point().unwrap();
}

#[path = "model/source_records.rs"]
mod source_records;

#[path = "model/local_points.rs"]
mod local_points;

#[path = "origin/mod.rs"]
mod origin;
