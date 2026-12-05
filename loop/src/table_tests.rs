fn undeclared_rows(rows: &[super::Unit]) -> Vec<&str> {
    rows.iter()
        .filter(|u| crate::hourly::artifacts::undeclared(u))
        .map(|u| u.check.as_str())
        .collect()
}

fn independent_writers(rows: &[super::Unit]) -> Vec<&str> {
    rows.iter()
        .filter(|u| {
            crate::hourly::artifacts::shared_writer(u)
                && !u.exclusive.iter().any(|r| r == "build-directory")
        })
        .map(|u| u.check.as_str())
        .collect()
}

use crate::units::Units;
use std::fs;

mod budget_work {
    use super::*;
    use crate::work::SelectionCounts;
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::time::Instant;

    fn within_law(units: &Units, counts: &SelectionCounts, scale: u64) -> Result<(), String> {
        let u = units.units.len() as u64;
        let declarations = units
            .units
            .iter()
            .flat_map(|row| row.paths.iter())
            .map(|path| path.split('/').count() as u64)
            .sum::<u64>();
        let package_paths =
            units.packages.values().map(|p| p.directory.split('/').count() as u64).sum::<u64>();
        let direct_edges =
            units.packages.values().map(|p| p.dependencies.len() as u64).sum::<u64>();
        let roots = units
            .units
            .iter()
            .filter(|u| u.gate() && u.block_on_dependency_change)
            .flat_map(|u| u.package_names())
            .collect::<BTreeSet<_>>()
            .len() as u64;
        // Replicas have no cross-replica dependency edges.
        let dependency_bound = roots * (direct_edges / scale);
        let bound = 16 * (u + declarations + package_paths + dependency_bound);
        if counts.closures > roots
            || counts.dependency_edges > dependency_bound
            || counts.steps + counts.path_checks > bound
        {
            return Err(format!("discovery work exceeds {roots} closures, {dependency_bound} dependency edges or {bound} steps: {counts:?}"));
        }
        Ok(())
    }

    fn replicate(root: &Path, baseline: &Units, scale: u64) -> Units {
        let mut result = Units::load(root, None).unwrap();
        result.units.clear();
        result.packages.clear();
        result.inputs.clear();
        result.copy_rows.clear();
        result.exception = None;
        for shard in 0..scale {
            let namespace = |name: &str| format!("batch/{shard}/{name}");
            let path = |name: &str| match name {
                "." => name.into(),
                "" => format!("batch/{shard}"),
                _ => namespace(name),
            };
            let command = |text: &str| format!("{text} # batch/{shard}");
            let copy = |file: &str| {
                format!(
                    "copied/{}-{shard}",
                    file.trim_end_matches(".toml").trim_start_matches("copied/")
                ) + ".toml"
            };
            for (name, package) in &baseline.packages {
                let mut package = package.clone();
                package.directory = path(&package.directory);
                package.dependencies = package.dependencies.iter().map(|p| namespace(p)).collect();
                package.closure = Default::default();
                result.packages.insert(namespace(name), package);
            }
            for (file, rows) in &baseline.copy_rows {
                let mut rows = rows.clone();
                for (_, row) in &mut rows {
                    for (key, convert) in [
                        ("package", &namespace as &dyn Fn(&str) -> String),
                        ("check", &command),
                        ("prepare", &command),
                    ] {
                        if let Some(value) = row.get_mut(key) {
                            *value = convert(value.as_str().unwrap()).into();
                        }
                    }
                }
                result.copy_rows.insert(copy(file), rows);
            }
            for unit in &baseline.units {
                let mut unit = unit.clone();
                if let Some(file) = unit.source.as_mut().filter(|_| unit.id.starts_with("copied/"))
                {
                    let renamed = copy(file);
                    unit.id = format!("{renamed}{}", &unit.id[file.len()..]);
                    *file = renamed;
                } else {
                    unit.id = namespace(&unit.id);
                    unit.source = unit.source.as_deref().map(&path);
                }
                unit.package = unit.package.as_deref().map(namespace);
                unit.packages = unit.packages.iter().map(|p| namespace(p)).collect();
                unit.check = command(&unit.check);
                unit.prepare = unit.prepare.as_deref().map(command);
                unit.paths = unit.paths.iter().map(|p| path(p)).collect();
                unit.measured_ms = Some(1);
                unit.budget_ms = Some(1);
                result.units.push(unit);
            }
            for (name, paths) in &baseline.inputs {
                result.inputs.insert(namespace(name), paths.iter().map(|p| path(p)).collect());
            }
        }
        result
    }

    #[test]
    fn shared_package_budget_work_is_bounded() {
        let repo = crate::tests::Repo::new();
        let root = repo.directory.path();
        let within = |size, counts: &SelectionCounts| {
            let bound = 30 * size + 100;
            let observed = counts.steps + counts.path_checks;
            assert_eq!(counts.closures, 0);
            (observed <= bound).then_some(observed).ok_or((observed, bound))
        };
        let mut previous = None;
        for size in [8, 64, 512] {
            let mut rows = String::new();
            for i in 0..size {
                let path = format!("outside/{i:04}");
                repo.write(&path, "external input");
                rows.push_str(&format!(
                    "---\ncheck = 'true # row {i}'\npackage = 'leaf'\ngate = true\npaths = [{path:?}]\nmeasured_ms = 1\nbudget_ms = 100\n"
                ));
            }
            repo.write_units(&rows);
            let units = Units::load(root, None).unwrap();
            let start = Instant::now();
            let (budget, errors) = units.budget_report();
            let counts = units.work.counts();
            println!(
                "shared package: rows={size} cases={} {counts:?} wall={:?}",
                budget.count,
                start.elapsed()
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(budget.count as u64, size + 3);
            assert_eq!(budget.median_ms, 1.0);
            let observed = within(size, &counts).expect("shared package exceeds the linear bound");
            if let Some((previous_size, last, last_increment)) = previous {
                let increment = observed - last;
                if let Some(last_increment) = last_increment {
                    assert!(increment <= 9 * last_increment);
                }
                previous = Some((size, observed, Some(increment)));
                assert_eq!(size, 8 * previous_size);
            } else {
                previous = Some((size, observed, None));
            }
            if size == 64 {
                let seed = Units::load(root, None).unwrap();
                let start = Instant::now();
                let (report, errors) = crate::units::legacy::Walk(&seed).report();
                assert!(errors.is_empty(), "{errors:?}");
                assert_eq!(
                    serde_json::to_value(report).unwrap(),
                    serde_json::to_value(budget).unwrap()
                );
                let refusal = within(size, &seed.work.counts()).unwrap_err();
                println!(
                    "shared package exhaustive seed refused {refusal:?} in {:?}",
                    start.elapsed()
                );
            }
        }
    }

    #[test]
    fn budget_discovery_work_is_bounded() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let baseline = Units::load(root, None).unwrap();
        let mut base_work = 0;
        let mut base_cases = 0;
        for scale in [1, 8, 64] {
            let generated;
            let units = if scale == 1 {
                &baseline
            } else {
                generated = replicate(root, &baseline, scale);
                &generated
            };
            let start = Instant::now();
            let (distribution, errors) = units.budget_report();
            let elapsed = start.elapsed();
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(units.units.len() as u64, baseline.units.len() as u64 * scale);
            let counts = units.work.counts();
            println!(
                "{scale}x units={} cases={} {counts:?} wall={elapsed:?}",
                units.units.len(),
                distribution.count
            );
            within_law(units, &counts, scale).unwrap();
            let work = counts.steps + counts.path_checks + counts.dependency_edges;
            if scale == 1 {
                base_work = work;
                base_cases = distribution.count as u64;
            }
            assert!(distribution.count as u64 >= base_cases * scale);
            assert!(work <= 2 * scale * base_work, "{scale}x exceeded the linear count from 1x");
        }
        let seed = Units::load(root, None).unwrap();
        let start = Instant::now();
        let (distribution, errors) = crate::units::legacy::Walk(&seed).report();
        let counts = seed.work.counts();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            serde_json::to_value(distribution).unwrap(),
            serde_json::to_value(baseline.budget_report().0).unwrap(),
        );
        let refusal = within_law(&seed, &counts, 1).unwrap_err();
        println!("per-path recomputation refused after {:?}: {refusal}", start.elapsed());
    }
}

fn blocking_checks(name: &str) -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    super::toml_files(root, "loop/tables/units", &super::declaration_paths(root, None).unwrap().0)
        .unwrap()
        .into_iter()
        .filter_map(|file| {
            let text = super::read(root, &file).unwrap().unwrap();
            let unit: super::Unit = toml::from_str(&text).unwrap();
            (unit.package.as_deref() == Some(name) && unit.gate()).then_some(unit.check)
        })
        .collect()
}

#[test]
fn blocking_loop_row_keeps_its_correctness_suites() {
    let expected = [
        // Selection, receipt key compatibility, gate refusals and lock fixtures block.
        "cargo test -p exact-loop --lib tests:: -- --skip queue::tests --skip checks::tests --skip day_two:: --skip followup:: --skip receipts:: --skip hourly:: --skip tests::a_gate_that_never_publishes --skip interrupt_and_terminate_reap_the_active_group_without_receipts --skip tests::environment:: --skip tests::work_law:: --skip tests::hourly_ --skip tests::lock::cargo_inputs_read_all --skip tests::lock::lockfiles_excess_work --skip failed_record_retention --skip real_processor_overrun --skip linux_gate_records_a_mac_processor_overrun --skip busy_budget_misses --skip a_build_at_its_allowance --skip a_build_that_never_publishes --skip hourly_format_drift --skip hourly_smallest_of_three --skip the_cheapest_measured_unit_runs_first --skip compound_tests_and_build_preparation --skip a_deleted_base_only_input --skip a_loop_exception_is_named --skip an_explicit_unit_file_input --skip copied_rows_and_explicit_control_readers --skip direct_unit_directory_readers --skip hourly_settings_select_the_policy --skip new_workspace_member --skip profile_and_global_setting_changes --skip workspace_dependency_entry_selects --skip nested_copy_changes_bound_ancestors --skip discovery_uses_the_requested_allowance --skip a_dependency_directory_keeps_its_lock_deadline --test-threads=8",
        // Queue refusal, leases and ownership fixtures block.
        "cargo test -p exact-loop --lib queue::tests -- --skip regressions:: --skip blank_separated_own_row_ --skip admission_preview_shows_the_qualified_processor_verdict --skip a_fold_alone_lands --skip a_fold_and_an_append --skip command_edits_cannot_pick_up_readings --skip lane_merges_main_then_three_lanes_land --skip recorded_timings_refuse_two_remeasurements --skip union_deletion_cannot_return --skip union_growths_land --skip papercut_rows_own --skip squash_preserves_main_only_paths --skip three_way_merge_preserves_both_edits --test-threads=4",
        // Privacy, formatting, generator, timing and trace refusal fixtures block.
        "cargo test -p exact-loop --lib checks::tests -- --skip repository_discovery_counts_owner_and_cargo_input_probes --skip trace_audit_bounds_decoding_and_rename_visits --skip renaming_a_unit_requires_moving_its_trace --skip changing_any_preparation_stales_the_recorded_identity --skip the_gate_prints_appendable_json_for_commands_with_paths --skip appended_timings_supply_evidence_and_retired_identities_are_kept --skip replay_charges_the_larger_temperature --skip replay_accepts_an_off_path --skip a_model_only_edit_replays --skip malformed_timings_print_a_reproducer --skip seeded_adjacent_three_kind_requirement --test-threads=4",
        // A single dispatch case, the undeclared build refusal and calibrated processor policy block.
        "cargo test -p exact-loop --lib hourly::artifact_tests -- --skip dispatcher_law_counts_commands_and_artifacts_at_eightfold_sizes --skip artifacts_restore_toolchain_selection --skip artifacts_keep_filters_cwd --skip binary_and_integration_only_packages --skip build_preparation_precedes --skip declared_relinker_excludes --skip doctest_failures_and_declared_clippy --skip dynamic_library_products --skip preparations_stay_with_the_generated_input --skip worker_and_test_thread_settings",
        // Preparation, requirements, interruption and the awaited diagnostic fixtures block.
        "cargo test -p exact-loop --lib tests::followup -- --skip an_awaited_red_row_is_listed_apart --skip declared_unavailable_exit_is_skipped --skip extraction_rows_accept_a_configured_path --skip interruption_during_the_first_of_three",
        // Build and test deadline fixtures guard both preparation phases.
        "cargo test -p exact-loop --lib tests::day_two",
        // Ownership and record-before-ref regressions guard the landing boundary.
        "cargo test -p exact-loop --lib queue::tests::regressions",
        // Operation tests guard the declared entry points and formatting.
        "cargo test -p exact-loop --test operation",
        // Receipt fixtures exercise reuse and invalidation through the gate.
        "cargo test -p exact-loop --lib tests::receipts",
        // Queue receipt cases guard byte-identical qualification and reuse.
        "cargo test -p exact-loop --test queue_receipts -- blocking_queue_",
    ];
    let mut expected = expected.map(String::from);
    expected.sort_unstable();
    let mut declared = blocking_checks("exact-loop");
    declared.sort_unstable();
    assert_eq!(declared, expected, "the blocking loop partition changed");
}

#[test]
fn blocking_apple_row_keeps_its_full_library() {
    assert!(
        blocking_checks("exact-apple-session")
            .iter()
            .any(|c| c == "cargo test -p exact-apple-session --lib"),
        "the median whole suite fits"
    );
}

#[test]
fn blocking_selection_margin_refuses_a_seeded_overlap_and_deduplicates_commands() {
    let repo = crate::tests::Repo::new();
    let table = "---\ncheck = 'true # own'\ngate = true\npackage = 'leaf'\nmeasured_ms = 16000\nbudget_ms = 32000\n---\ncheck = 'true # dependent'\ngate = true\npackage = 'app'\npaths = ['leaf']\nmeasured_ms = 9000\nbudget_ms = 18000\n";
    repo.write_units(table);
    let report = crate::measure::selections(repo.directory.path(), Some(24000)).unwrap();
    assert_eq!(report["passed"], false);
    let leaf =
        report["selections"].as_array().unwrap().iter().find(|r| r["path"] == "leaf").unwrap();
    assert_eq!(leaf["measured_ms"], 25000);
    assert_eq!(leaf["units"].as_array().unwrap().len(), 2);
    repo.write_units(
        &table.replace("gate = true\npackage = 'app'", "gate = false\npackage = 'app'"),
    );
    assert_eq!(
        crate::measure::selections(repo.directory.path(), Some(24000)).unwrap()["passed"],
        true
    );
    let shared = table
        .replace("true # dependent", "true # own")
        .replace("9000", "16000")
        .replace("18000", "32000");
    repo.write_units(&shared);
    let report = crate::measure::selections(repo.directory.path(), Some(24000)).unwrap();
    assert_eq!(report["passed"], true, "{report}");
}

#[test]
fn undeclared_hourly_seed_is_refused_before_execution() {
    let mut unit = super::Unit { check: "bun test fixture.test.mjs".into(), ..Default::default() };
    for gate in [false, true] {
        unit.gate = Some(gate);
        assert_eq!(undeclared_rows(std::slice::from_ref(&unit)), [unit.check.as_str()]);
    }
    unit.builds = Some("The fixture hook compiles its input.".into());
    unit.exclusive.push("build:fixture".into());
    assert!(!crate::hourly::artifacts::undeclared(&unit));
    unit.builds = None;
    unit.check = "cargo test --manifest-path fixture/Cargo.toml".into();
    assert!(crate::hourly::artifacts::undeclared(&unit));
    unit.check = "cargo test -p fixture --test acceptance".into();
    assert!(!crate::hourly::artifacts::undeclared(&unit));
}

#[test]
fn resource_schedule_replay_preserves_the_tier_and_its_bounds() {
    crate::hourly::schedule::checks::resource_replay_acceptance();
}

#[test]
fn generated_turn_inputs_select_the_short_campaign() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(root, None).unwrap();
    let short = units.units.iter().position(|unit| unit.id == "core-engine-generated").unwrap();
    let hourly = units.units.iter().find(|unit| unit.id == "core-engine-generated-hourly").unwrap();
    let inputs = hourly.paths.iter().map(String::as_str).chain([
        "apps/hello/app.contract",
        "apps/notes/app.forma",
        "scene/tables/schema.json",
        "gpu/metal/Cargo.toml",
        "tools/browser/cargo.rs",
        "js/ibex/Cargo.toml",
        "data/storage.d.ts",
    ]);
    // Workspace resolution opens the other local manifests even in a warm, package-only build.
    let manifests = units.packages.values().map(|p| format!("{}/Cargo.toml", p.directory));
    for input in inputs.map(str::to_string).chain(manifests) {
        let selected = units.select(&[input.clone()].into(), |_| false, false, None);
        assert!(
            selected.widened.is_none() && selected.gate.contains(&short),
            "{input} must select the short turn campaign"
        );
    }
}

#[test]
fn real_table_policy_uses_one_discovery() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut units = Units::load(root, None).unwrap();
    let (distribution, budget_errors) = units.budget_report();
    tool_paths::audit(root, &units);
    {
        // sqlite selects only its crate and hourly rows have inputs.
        assert!(units
            .units
            .iter()
            .all(|u| u.package_names().next().is_some() || !u.paths.is_empty()));
        let unsafe_rows = independent_writers(&units.units);
        assert!(
            unsafe_rows.is_empty(),
            "opaque commands and every script they name require shared ownership: {unsafe_rows:?}"
        );
        for command in ["cargo test --manifest-path leaf/Cargo.toml --target-dir target/leaf && cargo test -p leaf", "sh fixture-driver.sh"] {
            let seed = super::Unit { check: command.into(), builds: Some("The fixture builds a product.".into()), exclusive: vec!["independent".into()], ..Default::default() };
            assert_eq!(independent_writers(&[seed]), [command], "independence seed must be refused by the same policy");
        }
        let undeclared = undeclared_rows(&units.units);
        assert!(undeclared.is_empty(), "hourly builds need declarations: {undeclared:?}");
        assert!(
            units.units.iter().all(|u| !u.gate() || !u.quiet || u.budget_ms.is_some()),
            "judged quiet rows carry their processor budget"
        );
        let mut resources = std::collections::BTreeMap::<&str, usize>::new();
        for u in &units.units {
            for resource in &u.exclusive {
                *resources.entry(resource).or_default() += 1;
            }
        }
        println!(
            "HOURLY_POLICY declared={} fallback={} resources={resources:?}",
            units.units.iter().filter(|u| u.builds.is_some()).count(),
            undeclared.len()
        );
        let sqlite =
            units.units.iter().find(|u| u.package.as_deref() == Some("exact-raw-sqlite")).unwrap();
        assert_eq!(sqlite.id, "store-raw-sqlite");
    }
    {
        // real table budget distribution.
        for u in units.units.iter().filter(|u| u.gate()) {
            let measured = u.measured_ms.expect("blocking rows carry measured processor time");
            assert_eq!(u.budget_ms, Some((measured * 2).div_ceil(100) * 100), "{}", u.id);
        }
        println!("DISTRIBUTION {}", serde_json::to_string(&distribution).unwrap());
        assert!(budget_errors.is_empty(), "{budget_errors:?}");
    }
    {
        // LLP 1210.008 D1: consolidated units <= 120 and zero retired legacy crate units.
        let unit_files = fs::read_dir(root.join("loop/tables/units"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("toml"))
            .count();
        assert!(unit_files <= 120, "expected <= 120 consolidated unit files, found {unit_files}");
        let retired = [
            "exact-engine-interim",
            "exact-session-host-interim",
            "exact-runner",
            "exact-kernel",
            "exact-textflow",
            "vendor/taffy",
        ];
        for u in &units.units {
            for pat in retired {
                assert!(
                    !u.check.contains(pat) && u.package.as_deref() != Some(pat),
                    "unit {} still references retired crate {pat}",
                    u.id
                );
            }
        }
    }
    {
        // every cargo unit has a seed or a reason.
        let table =
            fs::read_to_string(root.join("loop/tables/seed-exemptions.toml")).unwrap_or_default();
        let missing = crate::tests::seeded::omissions(&units, &table).unwrap();
        assert!(missing.is_empty(), "unseedable units need a reason: {missing:?}");
    }
    {
        // semantic set blocks dependency changes.
        let oracle = units
            .units
            .iter()
            .position(|u| u.check == "cargo run -p contract-difftest -- gate")
            .unwrap();
        assert!(units.units[oracle].block_on_dependency_change, "semantic dependencies must block");
        for path in ["engine/api", "scene/schema", "contract", "plan"] {
            let selected = units.select(&[path.into()].into(), |_| false, false, None);
            assert!(selected.gate.contains(&oracle), "{path} must select the semantic set");
        }
    }
    {
        // executable doctests have their own declared rows.
        for package in ["exact-plan", "exact-markdown"] {
            let rows: Vec<_> =
                units.units.iter().filter(|u| u.package.as_deref() == Some(package)).collect();
            assert!(
                rows.iter().any(|u| u.check.split_whitespace().any(|w| w == "--doc")),
                "{package}: missing doctest row"
            );
            assert!(
                rows.iter()
                    .filter(|u| u.gate() && !u.check.contains("--doc"))
                    .all(|u| u.check.contains("--tests")),
                "{package}: implicit doctest compilation"
            );
        }
    }
    {
        // ordinary selections keep the declared headroom.
        assert_eq!(units.selection_margin_ms, 29500);
        assert!(budget_errors.is_empty(), "{budget_errors:?}");
    }
    {
        // owner coverage uses a declared compile time input.
        let source =
            fs::read_to_string(root.join("loop/src/queue/owner_coverage_tests.rs")).unwrap();
        assert!(source.contains("include_str!("), "the revision check must observe this input");
        assert!(units.inputs["exact-loop"].contains("owners.toml"));
        assert!(budget_errors.is_empty(), "control tables are priced by their selected rows");
        units.inputs.get_mut("exact-loop").unwrap().remove("owners.toml");
        let mut inputs = crate::tree::inventory(root, None).unwrap();
        inputs.retain(|file, _| file == "loop/src/queue/owner_coverage_tests.rs");
        let mut report = crate::checks::CheckReport::default();
        report.declare(&units, &inputs, None).unwrap();
        assert!(report.findings.iter().any(|f| f.category == "undeclared-input"
            && f.file == "loop/src/queue/owner_coverage_tests.rs"));
    }
}

#[path = "tool_paths_tests.rs"]
pub(crate) mod tool_paths;

#[test]
fn budget_projection_preserves_every_path_and_its_selected_rows() {
    use std::collections::BTreeSet;

    fn agrees(units: &Units, rows: &[(Vec<usize>, String)], required: &BTreeSet<&str>) -> bool {
        let paths = rows.iter().map(|(_, path)| path.as_str()).collect();
        required.is_subset(&paths)
            && rows.iter().all(|(selected, path)| {
                selected == &units.select(&[path.clone()].into(), |_| false, false, None).gate
            })
    }
    fn path_selections(units: &Units) -> Vec<(Vec<usize>, String)> {
        let mut rows = Vec::new();
        units.budget_report_for(Some(&mut rows));
        rows.into_iter().map(|(name, _, rows)| (rows, name)).collect()
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(root, None).unwrap();
    let required = units
        .packages
        .values()
        .map(|package| package.directory.as_str())
        .chain(units.units.iter().flat_map(|unit| unit.paths.iter().map(String::as_str)))
        .filter(|path| {
            ![".", "owners.toml", "pieces.toml"].contains(path)
                && !super::control(path)
                && !crate::receipt::partial(path)
                && !units.undeclared(path, &|_| false)
        })
        .collect();
    let mut rows = path_selections(&units);
    rows.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(rows, super::legacy::Walk(&units).rows());
    assert!(agrees(&units, &rows, &required));
    for size in [8, 64] {
        let repo = crate::tests::Repo::new();
        let mut units = Units::load(repo.directory.path(), None).unwrap();
        let inputs: Vec<_> = (0..size).map(|i| format!("source/{i}")).collect();
        let first = units.units.len();
        units.units.extend(inputs.iter().map(|path| super::Unit {
            check: format!("true # {path}"),
            gate: Some(true),
            budget_ms: Some(1),
            paths: vec![path.clone()],
            ..Default::default()
        }));
        let required = inputs.iter().map(String::as_str).collect();
        let rows = path_selections(&units);
        assert!(agrees(&units, &rows, &required));
        let mut changed = Units::load(repo.directory.path(), None).unwrap();
        changed.units = units.units.clone();
        changed.units[first].paths.clear();
        assert!(
            !agrees(&units, &path_selections(&changed), &required),
            "the projection omitted its first path"
        );
        changed.units[first + 1].paths.push(inputs[0].clone());
        assert!(
            !agrees(&units, &path_selections(&changed), &required),
            "the projection put the first path in the wrong row"
        );
        println!(
            "budget projection size={size} paths={} row-visit-bound={}",
            rows.len(),
            rows.len() * units.units.len()
        );
    }
}

#[test]
fn js_tool_helper_has_a_declared_hourly_row() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(root, None).unwrap();
    assert!(units
        .units
        .iter()
        .any(|u| !u.gate() && u.check == "bun test ./loop/tests/tools.test.mjs"));
}

#[test]
fn coincident_copied_locations_are_refused_before_pricing() {
    let repo = crate::tests::Repo::new();
    repo.write("one", "first input");
    repo.write("two", "second input");
    repo.write(
        "copied/demo.toml",
        r#"
[a.b]
check = "true # first"
paths = ["one"]
gate = true
measured_ms = 16000
budget_ms = 32000

["a.b"]
check = "true # second"
paths = ["two"]
gate = true
measured_ms = 16000
budget_ms = 32000
"#,
    );
    let error = crate::measure::selections(repo.directory.path(), Some(30000)).unwrap_err();
    assert!(error.starts_with("duplicate unit ids {\"copied/demo.toml#a.b\"}"), "{error}");
}

#[test]
fn old_budget_prices_copy_rows_independently() {
    let repo = crate::tests::Repo::new();
    repo.write(
        "copied/price.toml",
        "[trial]\ncheck = 'true'\ngate = true\npackage = 'leaf'\nmeasured_ms = 4000\nbudget_ms = 8000\n",
    );
    let units = Units::load(repo.directory.path(), None).unwrap();
    let (reference, errors) = super::legacy::Walk(&units).report();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(reference.largest.contains(&("copied/price.toml#trial".into(), 4000)), "{reference:?}");
}

#[test]
fn budget_and_selection_match_the_exhaustive_walk() {
    use std::cmp::Reverse;
    use std::collections::BTreeSet;

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(root, None).unwrap();
    let walk = super::legacy::Walk(&units);
    let paths: BTreeSet<_> =
        walk.paths().into_iter().chain(units.copy_rows.keys().map(String::as_str)).collect();
    let compare = |units: &Units, paths: BTreeSet<String>, controls| {
        let expected = super::legacy::Walk(units).select(&paths, controls);
        let actual = units.select(&paths, |_| false, false, controls);
        assert_eq!(actual.gate, expected.gate, "{paths:?}");
        assert_eq!(actual.hourly, expected.hourly, "{paths:?}");
        assert_eq!(actual.widened, expected.widened, "{paths:?}");
        actual
    };
    for path in &paths {
        compare(&units, [path.to_string()].into(), None);
    }

    let mut selections: Vec<_> = walk
        .rows()
        .into_iter()
        .map(|(rows, path)| {
            serde_json::json!({"path": path, "measured_ms": walk.price(&rows),
            "units": rows.iter().map(|&i| serde_json::json!({"id": units.units[i].id,
                "check": units.units[i].check, "measured_ms": units.units[i].measured_ms}))
                .collect::<Vec<_>>()})
        })
        .collect();
    selections.sort_by_key(|r| {
        (Reverse(r["measured_ms"].as_u64().unwrap()), r["path"].as_str().unwrap().to_owned())
    });
    let (distribution, errors) = walk.report();
    assert_eq!(
        serde_json::to_vec(&crate::measure::selections(root, None).unwrap()).unwrap(),
        serde_json::to_vec(&serde_json::json!({"passed": errors.is_empty(),
            "margin_ms": units.selection_margin_ms, "selections": selections, "failures": errors}))
        .unwrap(),
    );
    assert_eq!(
        serde_json::to_value(distribution).unwrap(),
        serde_json::to_value(units.budget_report().0).unwrap()
    );
    println!(
        "walk compared {} declared paths and {} selection rows",
        paths.len(),
        selections.len()
    );

    let repo = crate::tests::Repo::new();
    for file in ["leaf/deleted.txt", "leaf/from.txt", "spare/edit.txt", "loop/input"] {
        repo.write(file, file);
    }
    repo.write(
        crate::units::EXCEPTION,
        r#"name = "fixture"
measured_ms = 31000
headroom_percent = 1
reason = "Fixture checks the exception before the ordinary margin."
"#,
    );
    repo.write_units(
        r#"
[settings]
selection_margin_ms = 8000

---
check = "true # everywhere"
paths = ["."]
gate = true
measured_ms = 4000
budget_ms = 8000

---
check = "true # loop"
paths = ["loop"]
gate = true
measured_ms = 32000
budget_ms = 60000

---
check = "true # duplicate"
package = "leaf"
gate = true
measured_ms = 5000
budget_ms = 10000

---
check = "true # duplicate"
package = "spare"
gate = true
measured_ms = 6000
budget_ms = 12000

---
check = "true # hourly"
package = "leaf"
gate = false
"#,
    );
    repo.write(
        "copied/fixture.toml",
        r#"
[parent]
check = "true # everywhere"
paths = ["loop"]
gate = true
measured_ms = 4000
budget_ms = 8000

[parent.child]
check = "true # child"
paths = ["spare"]
gate = true
measured_ms = 5000
budget_ms = 10000
"#,
    );
    repo.commit();
    let root = repo.directory.path();
    let units = Units::load(root, None).unwrap();
    let changed = || {
        repo.command(&["git", "add", "-A"]);
        let diff = crate::process::capture(
            root,
            &["git", "diff", "--cached", "--name-only", "--no-renames", "-z"],
            &[],
            None,
        )
        .unwrap();
        diff.split_terminator('\0').map(str::to_owned).collect::<BTreeSet<_>>()
    };
    fs::remove_file(root.join("leaf/deleted.txt")).unwrap();
    let paths = changed();
    assert_eq!(paths, ["leaf/deleted.txt".into()].into());
    let deleted = compare(&units, paths, None);
    assert!(deleted
        .hourly
        .iter()
        .any(|(_, reason)| reason.contains("depends on changed package leaf")));
    assert!(deleted.hourly.iter().any(|(_, reason)| reason == "declared gate = false"));
    repo.commit();

    fs::rename(root.join("leaf/from.txt"), root.join("spare/to.txt")).unwrap();
    let paths = changed();
    assert_eq!(paths, ["leaf/from.txt".into(), "spare/to.txt".into()].into());
    compare(&units, paths, None);

    repo.write("spare/edit.txt", "new");
    let paths = changed();
    assert_eq!(
        paths,
        ["leaf/from.txt".into(), "spare/to.txt".into(), "spare/edit.txt".into()].into()
    );
    compare(&units, paths, None);
    repo.commit();

    repo.write("spare/edit.txt", "again");
    let lock = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    repo.write("Cargo.lock", &format!("{lock}\n# Control edit\n"));
    let paths = changed();
    assert_eq!(paths, ["Cargo.lock".into(), "spare/edit.txt".into()].into());
    assert!(compare(&units, paths.clone(), None).widened.is_some());
    let scoped = [("Cargo.lock".into(), vec![false; units.units.len()])].into();
    assert!(compare(&units, paths, Some(&scoped)).widened.is_none());

    let (reference, errors) = super::legacy::Walk(&units).report();
    let expected = (serde_json::to_value(reference).unwrap(), errors);
    let compare_report = |mutate: fn(&mut Units)| {
        let mut candidate = Units::load(root, None).unwrap();
        mutate(&mut candidate);
        let (actual, errors) = candidate.budget_report();
        (serde_json::to_value(actual).unwrap(), errors)
    };
    assert_eq!(compare_report(|_| {}), expected);
    assert!(expected.1.iter().any(|e| e.contains("identical commands")));
    assert!(expected.1.iter().any(|e| e.contains("every path selects it")));
    assert!(expected.1.iter().any(|e| e.contains("loop: its own rows sum")));
    assert!(expected.1.iter().any(|e| e.contains("blocking measurements sum")));
    assert!(expected.1.iter().any(|e| e.contains("copied declaration selects")));
    let seed = compare_report(|candidate| {
        candidate.copy_rows.get_mut("copied/fixture.toml").unwrap().remove(0);
    });
    assert!(seed.1.iter().all(|e| !e.contains("copied declaration selects")), "{seed:?}");
    assert_ne!(seed, expected, "the oracle must reject a missing copied ancestor");
}

#[test]
fn loop_budget_message_and_legacy_walk_include_growth_before_headroom() {
    let repo = crate::tests::Repo::new();
    repo.write(
        crate::units::EXCEPTION,
        "name='fixture'\nmeasured_ms=32000\ngrow=[[3000,'added check']]\nheadroom_percent=10\nreason='fixture'\n",
    );
    let record = crate::hourly::timings::RECORD_PATHS.0[1];
    repo.write(record, "");
    let report = |ms, paths| {
        repo.write(
            "loop/tables/units/loop-check.toml",
            &format!(
                "check = 'true'\ngate=true\npaths={paths}\nmeasured_ms={ms}\nbudget_ms=50000\n"
            ),
        );
        let units = Units::load(repo.directory.path(), None).unwrap();
        let result = units.budget_report().1;
        assert_eq!(result, super::legacy::Walk(&units).report().1);
        result
    };
    let directory = report(39000, "['loop']");
    assert_eq!(directory.len(), 1, "{directory:?}");
    assert!(directory[0].starts_with("loop: "), "{directory:?}");
    let named = format!("['loop', '{record}']");
    assert!(report(38000, &named).is_empty());
    let over = report(39000, &named);
    for path in ["loop: ", &format!("{record}: ")] {
        assert!(over.iter().any(|e| {
            e.starts_with(path) && e.contains("bound 38500 ms (35000 ms including growth + 10%)")
        }));
    }
}

#[test]
fn recorded_apple_writers_respect_the_real_schedule() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    crate::hourly::apple_trace_tests::shared_products(root);
}

#[test]
fn apple_simulator_calls_hold_a_slot() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    crate::hourly::apple_trace_tests::simulator_resources(root);
}

#[test]
fn blocking_unit_file_discovery_refuses_ambiguous_identities() {
    let mut missed = Vec::new();
    for (seed, reason) in [
        ("duplicate.toml", "duplicate unit"),
        ("nested", "directory"),
        ("Wrong_Name.toml", "unit name"),
        ("default:leaf.toml", "unit name"),
    ] {
        let repo = crate::tests::Repo::new();
        let original = "check = 'true'\ngate = false\npackage = 'leaf'\n";
        repo.write("loop/tables/units/original.toml", original);
        let path = format!("loop/tables/units/{seed}");
        if seed == "nested" {
            repo.write(&format!("{path}/nested.toml"), original);
        } else {
            repo.write(&path, original);
        }
        match Units::load(repo.directory.path(), None) {
            Err(e) if e.contains(seed) && e.contains(reason) => {}
            Err(e) => missed.push(format!("{seed}: {e}")),
            Ok(_) => missed.push(format!("{seed}: admitted")),
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[path = "units/reader_tests.rs"]
mod reader_tests;
