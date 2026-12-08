use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const SEEDS: &[(&str, &str, &str)] = &[
    (
        "seeded_activates_on_first_crash_skip_rollback",
        "signed_update_resumes_then_demotes_on_second_pre_pixel_exit",
        "second abnormal exit must restore embedded",
    ),
    (
        "seeded_ignores_blob_hash_mismatch",
        "bad_blob_bytes_leave_record_and_existing_blobs_unchanged",
        "tampered bytes must fail the digest check",
    ),
    (
        "seeded_admits_outside_envelope_grant",
        "classifier_refusals_keep_the_active_record_and_consume_the_metadata",
        "grant outside",
    ),
    (
        "seeded_prunes_fallback_blobs",
        "prune_keeps_embedded_active_fallback_staged_and_open_generations",
        "fallback blob must remain reachable",
    ),
    (
        "seeded_reuses_unverified_manifest",
        "stored_manifest_matches_signed_digest_at_each_use",
        "staging must reject a preexisting manifest",
    ),
    (
        "seeded_activates_unverified_manifest",
        "stored_manifest_matches_signed_digest_at_each_use",
        "activation must reject a stored manifest",
    ),
    (
        "seeded_opens_unverified_manifest",
        "stored_manifest_matches_signed_digest_at_each_use",
        "generation opening must reject a stored manifest",
    ),
    (
        "seeded_accepts_unbound_compatibility_receipt",
        "compact_receipt_remains_bound_to_the_activated_manifest",
        "activation must bind the compatibility receipt",
    ),
    (
        "seeded_portable_ignores_manifest_length",
        "portable_verification_reports_both_trust_commits_before_manifest_refusal",
        "portable content refusal must report the signed manifest length mismatch",
    ),
    (
        "seeded_accepts_old_binary_root",
        "embedded_root_upgrade_revokes_old_keys_and_preserves_floors",
        "the embedded root must revoke the previous binary's keys",
    ),
    (
        "seeded_resets_missing_trust",
        "missing_trust_cannot_reset_an_initialized_store",
        "an initialized store must refuse online updates without trust",
    ),
    (
        "seeded_omits_initial_trust",
        "missing_trust_cannot_reset_an_initialized_store",
        "a new store must persist initial trust",
    ),
    (
        "seeded_drops_activation_clock_floor",
        "activation_commits_the_reverified_clock_floor",
        "activation must persist the reverified clock floor",
    ),
    #[cfg(all(unix, not(target_os = "solaris")))]
    (
        "seeded_locks_like_std_on_android",
        "store::tests::store_locks_exclude_other_descriptors_and_release_on_drop",
        "try_lock() not supported",
    ),
    #[cfg(unix)]
    (
        "seeded_opens_fifo_with_blocking_reader",
        "fifo::nonregular_blob_and_envelope_refuse_without_blocking",
        "a FIFO must be refused without blocking the writer",
    ),
    #[cfg(unix)]
    (
        "seeded_opens_blob_symlink",
        "fifo::nonregular_blob_and_envelope_refuse_without_blocking",
        "blob staging must refuse a symlink even when its bytes match",
    ),
    (
        "seeded_refuses_corrupt_blob_retry",
        "retry_replaces_a_corrupt_blob",
        "retry must replace the corrupt inode with the verified bytes",
    ),
    (
        "seeded_refuses_launch_without_fallback",
        "automatic_recovery_keeps_the_only_schema_compatible_release",
        "recovery must allow launch when only the active release reads the schema",
    ),
    (
        "seeded_requires_pixel_before_marker",
        "marker_installed_before_pixel_classifies_a_signal_across_the_transition",
        "a crash marker must be available before first pixel",
    ),
    (
        "seeded_steals_live_launch",
        "overlapping_launches_leave_the_original_attempt_in_charge",
        "a live launch owner must keep its boot attempt",
    ),
    #[cfg(target_os = "linux")]
    (
        "seeded_holds_one_descriptor_per_blob",
        "opening_many_assets_holds_one_generation_pin",
        "a generation must hold exactly one pin",
    ),
    (
        "seeded_reads_past_verified_length",
        "asset_reader_stops_at_the_verified_length_after_append",
        "asset reader must stop at verified length",
    ),
    (
        "seeded_stages_temporary_payload_at_root",
        "gc_reclaims_abandoned_transfers_and_keeps_a_live_transfer",
        "a live transfer must be staged inside tmp",
    ),
    (
        "seeded_leaves_abandoned_temporary_payload",
        "gc_reclaims_abandoned_transfers_and_keeps_a_live_transfer",
        "collection must reclaim an abandoned transfer",
    ),
    (
        "seeded_rereads_verified_asset",
        "asset_reader_stops_at_the_verified_length_after_append",
        "asset reader must preserve the verified snapshot",
    ),
    (
        "seeded_scopes_lease_to_the_store",
        "closure::a_new_activation_gets_a_lease_while_an_old_process_is_alive",
        "new activation must own its boot",
    ),
    (
        "seeded_retains_suspended_pin",
        "closure::suspension_releases_locks_and_revalidates_the_generation_on_resume",
        "suspension must release the generation pin",
    ),
    (
        "seeded_retains_suspended_lease",
        "closure::suspension_releases_locks_and_revalidates_the_generation_on_resume",
        "suspension must release the launch lease",
    ),
    (
        "seeded_ignores_health_window",
        "closure::unhealthy_reports_require_first_pixel_and_an_open_monotonic_window",
        "unhealthy reports must respect the monotonic window",
    ),
    (
        "seeded_ignores_health_stage",
        "compatible_migration_rolls_back_after_two_crashes_at_the_migrated_version",
        "a healthy boot must refuse a late unhealthy report",
    ),
    (
        "seeded_reinitializes_partial_store",
        "closure::partial_loss_cannot_reinitialize_trust",
        "staging must refuse a missing initialized boot record",
    ),
    (
        "seeded_blocks_upgrade_on_damaged_fallback",
        "closure::a_damaged_fallback_does_not_block_binary_upgrade",
        "damaged fallback must not block active selection",
    ),
    (
        "seeded_skips_active_blob_repair",
        "closure::restaging_the_active_head_repairs_blobs_without_a_new_boot",
        "active head must admit a repair stage",
    ),
    (
        "seeded_collects_blobs_without_indexes",
        "closure::gc_uses_signed_manifests_when_blob_index_entries_disappear",
        "collection must keep manifest blobs",
    ),
    (
        "seeded_reads_oversized_manifest",
        "closure::stored_receipt_reads_refuse_oversized_files",
        "a stored manifest must honor the signed length",
    ),
    #[cfg(unix)]
    (
        "seeded_follows_symlinked_transfers",
        "closure::gc_refuses_a_symlinked_transfer_directory",
        "collection must preserve the external sentinel",
    ),
    (
        "seeded_keeps_a_damaged_fallback",
        "closure::a_damaged_fallback_does_not_block_binary_upgrade",
        "damaged fallback must be ineligible for rollback",
    ),
    #[cfg(unix)]
    (
        "seeded_follows_symlinked_transfers",
        "repair::symlinked_store_directories_refuse_publication_and_collection",
        "collection must preserve external entries",
    ),
    (
        "seeded_ignores_restored_root_floor",
        "repair::offline_binary_upgrade_fences_restored_older_trust",
        "the old binary must refuse trust below the accepted root",
    ),
    (
        "seeded_sweeps_without_a_retention_manifest",
        "repair::collection_refuses_missing_manifests_for_each_durable_root",
        "collection must preserve all blobs when a durable manifest is missing",
    ),
    (
        "seeded_retires_without_a_pin",
        "repair::collection_requires_an_existing_exclusive_release_pin",
        "collection must preserve releases when their pin is missing",
    ),
    (
        "seeded_allocates_oversized_checkpoint",
        "repair::oversized_local_checkpoints_refuse_before_json",
        "oversized local checkpoint must refuse before decoding JSON",
    ),
    (
        "seeded_trusts_forged_pin_length",
        "repair::collection_refuses_forged_pin_lengths_for_roots_and_pinned_releases",
        "collection must refuse a manifest length supplied only by a forged pin",
    ),
    #[cfg(unix)]
    (
        "seeded_blocks_upgrade_on_damaged_fallback",
        "repair::symlinked_fallback_receipt_does_not_block_active_launch",
        "a symlinked fallback must be ineligible without blocking the active release",
    ),
    (
        "seeded_releases_lease_on_background_failure",
        "repair::busy_backgrounding_preserves_the_live_launch_lease",
        "a refused background write must preserve the live lease",
    ),
    (
        "seeded_releases_lease_on_background_failure",
        "store::tests::failed_boot_write_leaves_the_suspension_retryable",
        "failed boot write must leave the lease owned",
    ),
    (
        "seeded_discards_generation_on_suspend_failure",
        "repair::refused_suspension_returns_the_pinned_generation_for_retry",
        "a refused suspension must preserve both locks",
    ),
    (
        "seeded_persists_older_binary_fallback",
        "repair::older_binary_launch_keeps_the_newer_activation_offline",
        "older ABI fallback must leave the durable activation intact",
    ),
    (
        "seeded_migrates_without_verified_recovery",
        "repair::migration_checks_recovery_content_at_commit",
        "migration must refuse recovery whose plan is missing",
    ),
    (
        "seeded_keeps_unverified_same_schema_recovery",
        "repair::same_schema_activation_keeps_only_verified_recovery",
        "activation must keep only openable recovery",
    ),
    (
        "seeded_clears_crash_streak_on_suspend",
        "repair::suspend_resume_does_not_erase_a_prior_crash",
        "a resumed second crash must demote the release",
    ),
    (
        "seeded_ignores_suspended_activation_epoch",
        "repair::secondary_resume_rejects_an_activation_that_left_and_returned",
        "secondary resume must refuse a superseded epoch",
    ),
    (
        "seeded_ignores_schema_on_resume",
        "repair::resume_refuses_unreadable_current_schema_without_rearming",
        "resume must check the current schema",
    ),
    (
        "seeded_leaves_digest_index_damaged",
        "repair::restaging_recovers_absent_and_corrupt_digest_index_entries",
        "restaging must repair the digest index from the signed manifest",
    ),
    (
        "seeded_abandons_interrupted_bootstrap",
        "repair::interrupted_bootstrap_can_finish_before_any_update_exists",
        "opening must finish an interrupted initial commit",
    ),
    (
        "seeded_requires_zero_bootstrap_time_floor",
        "repair::interrupted_bootstrap_requires_matching_trust_with_a_nonzero_time_floor",
        "matching bootstrap trust must finish initialization with a nonzero time floor",
    ),
    (
        "seeded_accepts_mismatched_bootstrap_trust",
        "repair::interrupted_bootstrap_requires_matching_trust_with_a_nonzero_time_floor",
        "interrupted initialization must refuse different bootstrap trust",
    ),
    (
        "seeded_activates_with_restored_targets_floor",
        "repair::restored_targets_floor_refuses_staging_and_activation",
        "restored targets below the active sequence must refuse activation",
    ),
    (
        "seeded_discards_generation_on_suspend_failure",
        "store::tests::failed_boot_write_leaves_the_suspension_retryable",
        "failed boot write must leave the generation pinned",
    ),
    (
        "seeded_ignores_restored_targets_floor",
        "repair::restored_targets_floor_refuses_staging_and_activation",
        "restored targets below the active sequence must refuse staging",
    ),
    (
        "seeded_drops_embedded_time_floor",
        "repair::binary_upgrade_persists_the_higher_bootstrap_clock_floor",
        "upgraded trust must refuse the clock below the embedded floor",
    ),
    (
        "seeded_collects_across_activation_epochs",
        "store::tests::collection_aborts_when_a_new_pinned_activation_leaves_and_returns",
        "collection must abort after an intervening activation with the same roots",
    ),
    (
        "seeded_samples_clock_before_recovery",
        "store::tests::activation_samples_the_clock_after_recovery_verification",
        "activation must refuse a timestamp that expired during recovery verification",
    ),
    (
        "seeded_certifies_recovery_without_pin",
        "repair::same_schema_activation_keeps_only_verified_recovery",
        "activation must keep only openable recovery (pin)",
    ),
    (
        "seeded_demotes_to_unverified_recovery",
        "repair::demotion_rechecks_the_installed_recovery_content",
        "demotion must skip recovery whose plan was lost",
    ),
    (
        "seeded_locks_store_during_staging_recovery",
        "store::tests::foreground_launch_succeeds_while_staging_verifies_pinned_recovery",
        "foreground launch must succeed while staging verifies recovery",
    ),
    (
        "seeded_ignores_staging_boot_epoch",
        "store::tests::staging_aborts_when_the_verified_recovery_selection_changes",
        "staging must abort if activation changes during recovery verification",
    ),
    #[cfg(unix)]
    (
        "seeded_compares_uncanonical_embedded_path",
        "repair::symlinked_root_and_embedded_paths_bootstrap_and_resume",
        "aliased store paths must bootstrap",
    ),
    (
        "seeded_compares_uncanonical_embedded_path",
        "repair::relative_root_and_embedded_paths_bootstrap_and_resume",
        "aliased store paths must bootstrap",
    ),
    (
        "seeded_bootstraps_reserved_embedded_store_path",
        "repair::bootstrap_refuses_an_embedded_path_named_for_a_reserved_store_entry",
        "reserved store entries must prevent bootstrap",
    ),
    (
        "seeded_counts_confirmed_os_terminations",
        "repair::confirmed_os_terminations_do_not_quarantine_a_release",
        "confirmed OS termination must not quarantine",
    ),
    #[cfg(target_os = "linux")]
    (
        "seeded_reads_blob_checkpoints_twice",
        "blob_checkpoint_reads_large_multikey_trust_once",
        "one blob checkpoint must have bounded reads",
    ),
    (
        "seeded_publishes_blob_after_trust_change",
        "repair::trust_change_without_a_replacement_stage_aborts_blob_publication",
        "a transfer must abort if trust changes while its stage stays current",
    ),
    (
        "seeded_snapshots_collection_after_opening_directories",
        "store::tests::first_install_during_collection_keeps_the_pinned_generation",
        "collection must abort if the first installation ran after opening releases",
    ),
    (
        "seeded_accepts_mixed_case_reserved_embedded_path",
        "repair::bootstrap_refuses_an_embedded_path_named_for_a_reserved_store_entry",
        "reserved store entries must prevent bootstrap",
    ),
    (
        "seeded_forgets_targets_floor_on_demotion",
        "repair::demotion_preserves_the_targets_floor_when_trust_is_restored",
        "demotion must retain the accepted targets floor",
    ),
    (
        "seeded_drops_same_root_clock_floor",
        "repair::binary_upgrade_persists_the_higher_bootstrap_clock_floor",
        "upgraded trust must refuse the clock below the embedded floor",
    ),
    (
        "seeded_activates_without_the_candidate_pin",
        "repair::activation_refuses_when_the_staged_pin_is_missing",
        "activation must refuse a candidate without its existing pin",
    ),
    (
        "seeded_upgrades_to_an_unverified_fallback",
        "repair::binary_upgrade_promotes_only_a_verified_fallback",
        "binary upgrade must verify the fallback before promoting it",
    ),
    #[cfg(target_os = "linux")]
    (
        "seeded_reads_the_full_multikey_root_per_blob",
        "blob_checkpoint_reads_large_multikey_trust_once",
        "one blob checkpoint must have bounded reads",
    ),
    (
        "seeded_retries_a_superseded_stage",
        "repair::trust_change_without_a_replacement_stage_aborts_blob_publication",
        "obsolete transfer must refuse before reading the input",
    ),
    (
        "seeded_locks_store_during_signatures",
        "store::tests::foreground_launch_succeeds_during_staging_signature_verification",
        "foreground launch must succeed during a staging signature",
    ),
    (
        "seeded_persists_a_superseded_trust_snapshot",
        "store::tests::staging_cannot_publish_over_trust_accepted_during_verification",
        "superseded verification must preserve published trust",
    ),
    (
        "seeded_erases_explicit_crash_on_background",
        "repair::explicit_pre_pixel_crashes_survive_backgrounding",
        "backgrounding must preserve an explicit pre-pixel crash",
    ),
    (
        "seeded_reads_trust_for_a_clock_floor",
        "repair::clock_floor_raise_alone_launches_over_restored_older_trust",
        "a clock floor raise alone must launch over restored older trust",
    ),
    #[cfg(target_os = "linux")]
    (
        "seeded_peeks_at_trust_for_a_clock_floor",
        "clock_floor_raise_launches_without_reading_trust",
        "launch must read the boot record once",
    ),
    (
        "seeded_host_keeps_stale_activation_epoch",
        "host_session::report_unhealthy_then_suspend_and_resume_keep_the_recovered_release",
        "resume must accept the recovered launch's activation epoch",
    ),
    (
        "seeded_host_launch_reads_device_clock",
        "host_session::launch_accepts_an_expired_embedded_root_offline",
        "an expired embedded root must still launch",
    ),
    (
        "seeded_host_session_closes_shared_marker",
        "host_session::crash_marker_slot_outlives_its_session_and_follows_its_arming",
        "a retained slot writes after its session is gone",
    ),
];

#[test]
#[ignore = "compiles each source mutation"]
fn seeded_delivery_behavior() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    for dir in ["delivery/src", "delivery/tests", "trust/src"] {
        copy(&source.join(dir), &root.join(dir));
    }
    for path in [
        "Cargo.lock",
        "delivery/Cargo.toml",
        "trust/Cargo.toml",
        "rust-toolchain.toml",
    ] {
        fs::copy(source.join(path), root.join(path)).unwrap();
    }
    let manifest = fs::read_to_string(source.join("Cargo.toml")).unwrap();
    let package = manifest.split_once("[workspace.package]\n").unwrap().1;
    let package = package.split("\n[").next().unwrap();
    fs::write(
        root.join("Cargo.toml"),
        format!("[workspace]\nresolver = \"2\"\nmembers = [\"delivery\", \"trust\"]\n[workspace.package]\n{package}\n"),
    ).unwrap();

    let build_root = source.join("target/delivery-seeds");
    fs::create_dir_all(&build_root).unwrap();
    let target = tempfile::tempdir_in(build_root).unwrap();
    let test = |filter: Option<&str>| {
        let mut cargo = Command::new(env!("CARGO"));
        cargo
            .current_dir(root)
            .env("CARGO_TARGET_DIR", target.path())
            .args(["test", "--offline", "-p", "exact-delivery"]);
        match filter {
            Some(case) if case.starts_with("store::") => cargo.arg("--lib"),
            Some(case) if case.starts_with("host_session::") => cargo.args(["--test", "host"]),
            Some(
                "blob_checkpoint_reads_large_multikey_trust_once"
                | "clock_floor_raise_launches_without_reading_trust",
            ) => cargo.args(["--test", "launch_work"]),
            Some(_) => cargo.args(["--test", "acceptance"]),
            None => cargo.args([
                "--lib",
                "--test",
                "acceptance",
                "--test",
                "launch_work",
                "--test",
                "host",
            ]),
        };
        cargo
            .args(filter)
            .args(["--", "--exact", "--nocapture"])
            .output()
            .unwrap()
    };
    let baseline = test(None);
    let baseline_text = transcript(&baseline);
    assert!(
        baseline.status.success(),
        "baseline failed\n{baseline_text}"
    );
    let mut failures = Vec::new();
    for &(name, case, reason) in SEEDS {
        if !baseline_text.contains(&format!("test {case} ... ok")) {
            failures.push(format!("{name}: baseline did not run {case}"));
            continue;
        }
        let patch = root.join(format!("delivery/tests/seeds/{name}.patch"));
        let apply = |reverse: bool| {
            Command::new("git")
                .current_dir(root)
                .env("LC_ALL", "C")
                .args(["apply", "--verbose"])
                .args(reverse.then_some("--reverse"))
                .arg(&patch)
                .output()
                .unwrap()
        };
        let applied = apply(false);
        if !applied.status.success() {
            failures.push(format!(
                "{name}: cannot apply mutation\n{}",
                transcript(&applied)
            ));
            continue;
        }
        let applied = transcript(&applied);
        let mutated = (!applied.contains("(offset ")).then(|| test(Some(case)));
        let restored = apply(true);
        assert!(
            restored.status.success() && !transcript(&restored).contains("(offset "),
            "{name}: cannot restore source\n{}",
            transcript(&restored)
        );
        let Some(mutated) = mutated else {
            failures.push(format!(
                "{name}: mutation applied with an offset\n{applied}"
            ));
            continue;
        };
        let reading = transcript(&mutated);
        if mutated.status.success()
            || !reading.contains("0 passed; 1 failed")
            || !reading.contains(&format!("test {case} ... FAILED"))
            || !reading.contains(reason)
        {
            failures.push(format!("{name}: expected refusal {reason:?}\n{reading}"));
        } else {
            println!("{name}: refused with {reason}");
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn copy(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn transcript(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
