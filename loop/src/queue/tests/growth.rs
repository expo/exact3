use super::*;

fn branches(file: &str, before: &str, first: &str, second: &str) -> (Repo, SubmitOptions) {
    let (repo, mut options, _) = setup();
    let owners = fs::read_to_string(repo.directory.path().join("owners.toml")).unwrap();
    repo.write("owners.toml", &format!("{owners}\n[[owner]]\npath='.gitattributes'\nowner='fixture'\n[[owner]]\npath='pieces.toml'\nowner='fixture'\n"));
    if file != crate::units::SETTINGS && crate::units::file_unit(file).is_none() {
        repo.write(".gitattributes", &format!("{file} merge=union\n"));
    }
    repo.write(file, before);
    repo.commit();
    let base = git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &base]);
    repo.write(file, first);
    repo.write("leaf/first.txt", "first");
    repo.commit();
    let first = git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &first]);
    repo.command(&["git", "reset", "--hard", &base]);
    repo.write(file, second);
    repo.write("leaf/second.txt", "second");
    repo.commit();
    options.owner_override = Some("The fixture owns the ceiling table.".into());
    (repo, options)
}

fn piece(growths: &str) -> String {
    format!("[[piece]]\npath='leaf'\nceiling=10\ngrow=[\n{growths}]\n")
}

#[test]
fn a_scalar_fold_uses_the_landing_message() {
    let legacy = piece("[-4, 'removed code'],\n");
    let scalar = "[[piece]]\npath='leaf'\nceiling=10\n";
    let (repo, mut options) = branches("pieces.toml", &legacy, &legacy, scalar);
    let root = repo.directory.path();
    let main = git(root, &["rev-parse", "main"]).unwrap();
    let refused = submit(&options);
    assert!(refused.landed.is_none(), "{refused:?}");
    let failures = refused.gate.unwrap().verdict.failures;
    assert!(
        failures.iter().any(|finding| finding.reason.contains("piece[leaf]")
            && finding.reason.contains("Ceiling-Reason")),
        "{failures:?}"
    );
    assert_eq!(git(root, &["rev-parse", "main"]).unwrap(), main);

    options
        .message
        .push_str("\n\nCeiling-Reason: Record the fold and allow four lines for the interface.");
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    assert_eq!(git(root, &["show", "main:pieces.toml"]).unwrap(), scalar.trim_end());
}

#[test]
fn raising_the_total_on_a_split_requires_the_owner_and_a_reason() {
    let before = "[[piece]]\npath='leaf'\nceiling=20\n";
    let after = format!("{before}[[piece]]\npath='leaf/child'\nceiling=8\n");
    let (repo, mut options) = branches("pieces.toml", before, before, &after);
    let root = repo.directory.path();
    let main = git(root, &["rev-parse", "main"]).unwrap();
    options.owner_override = None;
    let refused = submit(&options);
    assert!(refused.landed.is_none(), "{refused:?}");
    let failures = refused.gate.unwrap().verdict.failures;
    assert!(
        failures.iter().any(|finding| finding
            .reason
            .contains("the split leaves 28 lines of allowance from 20")),
        "{failures:?}"
    );
    assert_eq!(git(root, &["rev-parse", "main"]).unwrap(), main);

    options.message.push_str("\n\nCeiling-Reason: Budget eight lines for the child interface.");
    options.owner = "other".into();
    let refused = submit(&options);
    assert!(refused.landed.is_none(), "{refused:?}");
    assert!(
        refused.failures.iter().any(|finding| finding.reason.starts_with("ownership:")
            && finding.reason.contains("pieces.toml")),
        "{refused:?}"
    );
    assert_eq!(git(root, &["rev-parse", "main"]).unwrap(), main);

    options.owner = "fixture".into();
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    assert_eq!(git(root, &["show", "main:pieces.toml"]).unwrap(), after.trim_end());
}

#[test]
fn pieces_collapse_lands_and_an_in_flight_child_append_merges_by_hand() {
    let child = "[[piece]]\npath='leaf/child'\nceiling=5\ngrow=[[2,'retained']]\n";
    let unchanged = "[[piece]]\npath='app'\nceiling=10\n\n[[piece]]\npath='spare'\nceiling=30\n";
    let before = format!("{}{child}{unchanged}", piece(""));
    let collapsed = format!("[[piece]]\npath='leaf'\nceiling=20\n\n{unchanged}");
    let (repo, mut options) = branches("pieces.toml", &before, &before, &collapsed);
    options.message.push_str(
        "\n\nCeiling-Reason: Combine the parent and child allowances with room for their source.",
    );
    let root = repo.directory.path();
    let base = git(root, &["merge-base", "main", "HEAD"]).unwrap();
    repo.command(&["git", "branch", "lane/in-flight", &base]);

    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let attributes = fs::read_to_string(checkout.join(".gitattributes")).unwrap();
    let owners = Owners::parse(&fs::read_to_string(checkout.join("owners.toml")).unwrap()).unwrap();
    repo.write(".gitattributes", &attributes);
    repo.commit();
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    assert_eq!(
        git(root, &["check-attr", "--source=main", "merge", "--", "pieces.toml"]).unwrap(),
        "pieces.toml: merge: unspecified"
    );
    assert!(!owners.shared_file("pieces.toml"));
    assert_eq!(owners.row("pieces.toml").unwrap().owner, "root");

    repo.command(&["git", "checkout", "-q", "lane/in-flight"]);
    repo.write("pieces.toml", &before.replace("[2,'retained']", "[2,'retained'],[1,'added']"));
    let source = "leaf/child/src/lib.rs";
    repo.write(source, "fn extra() {}\n");
    repo.commit();
    let collapsed_revision = result.landed.unwrap();
    options.branch = "lane/in-flight".into();
    let refused = submit(&options);
    assert!(!refused.passed && refused.landed.is_none() && refused.gate.is_none(), "{refused:?}");
    assert!(
        refused.failures.iter().any(|finding| finding.reason.starts_with("merge-conflict:")
            && finding.reason.contains("Merge conflict in pieces.toml")),
        "{refused:?}"
    );
    assert_eq!(git(root, &["rev-parse", "main"]).unwrap(), collapsed_revision);

    let merged = crate::test_environment::command("git")
        .current_dir(root)
        .env("GIT_ATTR_SOURCE", &collapsed_revision)
        .args(["merge", "--no-commit", "--no-ff", "main"])
        .output()
        .unwrap();
    assert_eq!(merged.status.code(), Some(1), "{merged:?}");
    assert_eq!(git(root, &["diff", "--name-only", "--diff-filter=U"]).unwrap(), "pieces.toml");
    assert_eq!(git(root, &["rev-parse", "MERGE_HEAD"]).unwrap(), collapsed_revision);
    repo.command(&["git", "restore", "--source=main", "--staged", "--worktree", "pieces.toml"]);
    repo.command(&["git", "-c", "commit.gpgsign=false", "commit", "--no-edit"]);
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    assert_eq!(git(root, &["show", "main:pieces.toml"]).unwrap(), collapsed.trim_end());
    assert_eq!(git(root, &["show", &format!("main:{source}")]).unwrap(), "fn extra() {}");

    // Both scalar changes survive an ordinary merge of disjoint revisions.
    repo.command(&["git", "checkout", "-qb", "lane/direct", "main"]);
    repo.write("pieces.toml", &collapsed.replace("ceiling=20", "ceiling=21"));
    repo.commit();
    repo.command(&["git", "checkout", "-q", "main"]);
    repo.write("pieces.toml", &collapsed.replace("ceiling=30", "ceiling=31"));
    repo.commit();
    repo.command(&["git", "checkout", "-q", "lane/direct"]);
    options.branch = "lane/direct".into();
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    let landed = git(root, &["show", "main:pieces.toml"]).unwrap();
    let expected =
        collapsed.replace("ceiling=20", "ceiling=21").replace("ceiling=30", "ceiling=31");
    assert_eq!(landed, expected.trim_end());
}

#[test]
fn union_growths_land_through_the_queue() {
    let first = piece("[2, 'first'],\n");
    let second = piece("[3, 'second'],\n");
    for (left, right, attributes) in
        [(&first, &second, None), (&second, &first, Some("pieces.toml -merge\n"))]
    {
        let (repo, options) = branches("pieces.toml", &piece(""), left, right);
        // The queue must read main's attributes even if the caller has removed its copy.
        match attributes {
            None => fs::remove_file(repo.directory.path().join(".gitattributes")).unwrap(),
            Some(text) => repo.write(".gitattributes", text),
        }
        let result = submit(&options);
        assert!(result.passed, "{result:?}");
        let merged = git(repo.directory.path(), &["show", "main:pieces.toml"]).unwrap();
        assert_eq!(crate::pieces::ceilings(&merged).unwrap()["leaf"], 15);
    }
}

#[test]
fn lane_merges_main_then_three_lanes_land_in_sequence() {
    let main = piece("[80, 'style observations'],\n");
    let lane = piece("[919, 'route state'],\n[54, 'history'],\n");
    let (repo, mut options) = branches("pieces.toml", &piece(""), &main, &lane);
    let base = git(repo.directory.path(), &["merge-base", "main", "HEAD"]).unwrap();
    repo.command(&["git", "branch", "lane/second", &base]);
    repo.command(&["git", "branch", "lane/third", &base]);
    repo.command(&["git", "-c", "commit.gpgsign=false", "merge", "--no-edit", "main"]);
    let output = fs::read_to_string(repo.directory.path().join("pieces.toml")).unwrap();
    assert_eq!(
        output,
        piece("[919, 'route state'],\n[54, 'history'],\n[80, 'style observations'],\n")
    );
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    for (branch, amount, reason, expected) in
        [("lane/second", 2, "second lane", 1065), ("lane/third", 3, "third lane", 1068)]
    {
        repo.command(&["git", "checkout", "-q", branch]);
        assert_eq!(git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap(), base);
        repo.write("pieces.toml", &piece(&format!("[{amount}, '{reason}'],\n")));
        repo.commit();
        // A real queue-direction merge pins the union order before submission.
        let parent = git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap();
        repo.command(&["git", "checkout", "-qb", "queue-preview", "main"]);
        repo.command(&["git", "-c", "commit.gpgsign=false", "merge", "--no-edit", branch]);
        let preview = fs::read_to_string(repo.directory.path().join("pieces.toml")).unwrap();
        repo.command(&["git", "checkout", "-q", branch]);
        repo.command(&["git", "branch", "-D", "queue-preview"]);
        assert_eq!(git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap(), parent);
        options.branch = branch.into();
        let result = submit(&options);
        assert!(result.passed, "{result:?}");
        let landed = git(repo.directory.path(), &["show", "main:pieces.toml"]).unwrap();
        assert_eq!(landed, preview.trim_end());
        assert_eq!(crate::pieces::ceilings(&landed).unwrap()["leaf"], expected);
    }
}

#[test]
fn shared_append_is_refused_before_the_queue_gate() {
    let base = piece("[2, 'retained'],\n");
    let both = piece("[2, 'retained'],\n[3, 'same'],\n");
    let (_repo, options) = branches("pieces.toml", &base, &both, &both);
    let result = submit_with(&options, |_, _| panic!("coalesced append reached the gate"));
    assert!(result.failures[0].reason.contains("changes line counts"), "{result:?}");
}

#[test]
fn seeded_old_growth_damage_is_refused_before_the_queue_gate() {
    let base = piece("[2, 'first'],\n[3, 'second'],\n");
    let valid = piece("[4, 'inserted'],\n[2, 'first'],\n[3, 'second'],\n");
    for seed in [
        base.replace("2, 'first'", "4, 'first'"),
        base.replace("'first'", "'edited'"),
        piece("[3, 'second'],\n"),
        piece("[3, 'second'],\n[2, 'first'],\n"),
    ] {
        let (repo, options) = branches("pieces.toml", &base, &valid, &seed);
        let before = git(repo.directory.path(), &["rev-parse", "main"]).unwrap();
        let result = submit_with(&options, |_, _| panic!("damaged growth reached the gate"));
        assert!(!result.passed, "{result:?}");
        assert!(result.failures[0].reason.contains("pieces.toml"), "{result:?}");
        assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), before);
    }
}

#[test]
fn union_scalar_format_seed_is_invalid_toml() {
    let before = "[[piece]]\npath='leaf'\nceiling=10\n";
    let (repo, _) =
        branches("pieces.toml", before, &before.replace("10", "12"), &before.replace("10", "13"));
    let tree = git(repo.directory.path(), &["merge-tree", "--write-tree", "main", "HEAD"]).unwrap();
    let text = git(repo.directory.path(), &["show", &format!("{tree}:pieces.toml")]).unwrap();
    let error = crate::pieces::validate(&text).unwrap_err();
    assert!(error.contains("piece[leaf]") && error.contains("duplicate key"), "{error}");
}

#[test]
fn union_apple_scalar_edits_duplicate_keys() {
    let before = "applier_lines=10\nswift_lines=20\n";
    let (repo, _) = branches(
        "apple/ratchets.toml",
        before,
        &before.replace("=10", "=12"),
        &before.replace("=10", "=13"),
    );
    let tree = git(repo.directory.path(), &["merge-tree", "--write-tree", "main", "HEAD"]).unwrap();
    let text =
        git(repo.directory.path(), &["show", &format!("{tree}:apple/ratchets.toml")]).unwrap();
    assert!(toml::from_str::<toml::Value>(&text)
        .unwrap_err()
        .to_string()
        .contains("duplicate key"));
}

#[test]
fn a_fold_alone_lands_through_the_queue() {
    let base = piece("[2, 'retained'],\n");
    let folded = piece("").replace("ceiling=10", "ceiling=12").replace("[\n]", "[]");
    let (repo, options) = branches("pieces.toml", &base, &base, &folded);
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    let merged = git(repo.directory.path(), &["show", "main:pieces.toml"]).unwrap();
    assert_eq!(crate::pieces::ceilings(&merged).unwrap()["leaf"], 12);
}

#[test]
fn a_fold_and_an_append_refuse_in_both_parent_orders() {
    let base = piece("[2, 'retained'],\n");
    let fold = piece("").replace("ceiling=10", "ceiling=12").replace("[\n]", "[]");
    let append = piece("[2, 'retained'],\n[3, 'appended'],\n");
    for (left, right) in [(&fold, &append), (&append, &fold)] {
        let (_repo, options) = branches("pieces.toml", &base, left, right);
        let result = submit_with(&options, |_, _| panic!("concurrent fold reached the gate"));
        assert!(result.failures[0].reason.contains("changes base lines"), "{result:?}");
    }
}

#[test]
fn recorded_timings_refuse_two_remeasurements_of_one_command() {
    let file = crate::hourly::timings::FILE;
    let row = |seconds, builds| {
        format!("{{\"command\":\"fixture\",\"seconds\":{seconds},\"build_seconds\":{builds}}}\n")
    };
    for (left, right) in [(row(3, 1), row(1, 3)), (row(1, 3), row(3, 1))] {
        let (repo, options) = branches(file, "", &left, &right);
        let root = repo.directory.path();
        let before = git(root, &["rev-parse", "main"]).unwrap();
        let result = submit_with(&options, |_, _| panic!("concurrent readings reached the gate"));
        assert!(!result.passed, "{result:?}");
        let reason = &result.failures[0].reason;
        assert!(
            reason.contains("fixture")
                && reason.contains(&format!("{file}:1"))
                && reason.contains(&format!("{file}:2")),
            "{result:?}"
        );
        assert_eq!(git(root, &["rev-parse", "main"]).unwrap(), before);
    }
}

#[test]
fn union_deletion_cannot_return_when_a_neighbour_changes() {
    let timing = |name, seconds| {
        format!("{{\"command\":\"{name}\",\"seconds\":{seconds},\"build_seconds\":0}}")
    };
    for (path, deleted, old, new) in [
        (crate::hourly::timings::FILE, timing("deleted", 1), timing("kept", 1), timing("kept", 2)),
        (
            "loop/tables/units.toml",
            "selection_margin_ms = 29000".into(),
            "simulator_limit = 2".into(),
            "simulator_limit = 3".into(),
        ),
        (
            "loop/src/hourly/replay-ceilings.toml",
            "[measured_seconds]\nceiling = 10".into(),
            "[seconds]\nceiling = 10".into(),
            "[seconds]\nceiling = 12".into(),
        ),
    ] {
        let base = format!("{deleted}\n{old}\n");
        let removed = format!("{old}\n");
        let edited = format!("{deleted}\n{new}\n");
        for (left, right) in [(&removed, &edited), (&edited, &removed)] {
            let (repo, options) = branches(path, &base, left, right);
            let root = repo.directory.path();
            let before = git(root, &["rev-parse", "main"]).unwrap();
            let result = submit_with(&options, |_, _| panic!("{path}: deletion reached the gate"));
            assert!(result.failures[0].reason.contains(path), "{result:?}");
            assert_eq!(git(root, &["rev-parse", "main"]).unwrap(), before);
        }
    }
}

#[test]
fn removing_a_replay_bound_is_refused_even_in_a_sole_edit() {
    let file = crate::pieces::REPLAY;
    let base =
        "[seconds]\nceiling=10\n[shared_writers]\nceiling=2\n[measured_seconds]\nceiling=8\n";
    let removed = base.split("[measured_seconds]").next().unwrap();
    let (_repo, options) = branches(file, base, base, removed);
    let result = submit_with(&options, |_, _| panic!("missing replay bound reached the gate"));
    assert!(
        result.failures[0].reason.contains("replay-ceilings.toml#measured_seconds"),
        "{result:?}"
    );
}

const TIMING_PATHS: [&str; 2] = ["loop/src/hourly/recorded.jsonl", "loop/tables/recorded.jsonl"];
const CEILING_PATHS: [&str; 2] =
    ["loop/src/hourly/replay-ceilings.toml", "loop/tables/replay-ceilings.toml"];
const UNUSED_READING: &str =
    "{\"command\":\"true # retained\",\"seconds\":1,\"build_seconds\":0}\n";
const CEILINGS: &str =
    "[seconds]\nceiling = 1000\n[shared_writers]\nceiling = 1000\n[measured_seconds]\nceiling = 1000\n";

fn timing_branch(place: usize) -> (Repo, SubmitOptions, String) {
    let (repo, options, _) = setup();
    let root = repo.directory.path();
    let units = crate::units::Units::load(root, None).unwrap();
    let mut records = UNUSED_READING.to_string();
    let rows = crate::hourly::timings::HOSTS.into_iter();
    for row in rows.flat_map(|host| crate::hourly::commands_for(&units, host)) {
        records.push_str(&format!(
            "{{\"command\":{:?},\"seconds\":1,\"build_seconds\":0}}\n",
            row.command
        ));
    }
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let attributes = fs::read_to_string(checkout.join(".gitattributes")).unwrap();
    repo.write(".gitattributes", &attributes);
    let owners = fs::read_to_string(root.join("owners.toml")).unwrap();
    repo.write(
        "owners.toml",
        &format!("{owners}\n[[owner]]\npath='.gitattributes'\nowner='fixture'\n"),
    );
    repo.write(TIMING_PATHS[place], &records);
    repo.write(CEILING_PATHS[place], CEILINGS);
    repo.commit();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &base]);
    (repo, options, records)
}

fn timing_preview(repo: &Repo, options: &SubmitOptions) -> QueueVerdict {
    repo.commit();
    let main = git(repo.directory.path(), &["rev-parse", "main"]).unwrap();
    let result = check_admission(options, false);
    assert_eq!(
        git(repo.directory.path(), &["rev-parse", "main"]).unwrap(),
        main,
        "admission changed main"
    );
    result
}

fn move_timings(repo: &Repo, from: usize, to: usize) {
    for paths in [TIMING_PATHS, CEILING_PATHS] {
        let root = repo.directory.path();
        fs::create_dir_all(root.join(paths[to]).parent().unwrap()).unwrap();
        fs::rename(root.join(paths[from]), root.join(paths[to])).unwrap();
    }
}

#[test]
fn timing_paths_admit_byte_identical_moves() {
    for (from, to) in [(0, 0), (0, 1), (1, 0)] {
        let (repo, options, _) = timing_branch(from);
        if from == to {
            repo.write(CEILING_PATHS[to], &format!("{CEILINGS}# Same bounds.\n"));
        } else {
            move_timings(&repo, from, to);
        }
        let result = timing_preview(&repo, &options);
        assert!(result.passed, "{from} -> {to}: {result:?}");
        assert_eq!(result.gate.unwrap().verdict.not_run.as_deref(), Some("admission only"));
    }
}

#[test]
fn timing_paths_retain_base_lines_across_moves() {
    for (from, to) in [(0, 0), (0, 1), (1, 1)] {
        for replacement in ["", &UNUSED_READING.replace("seconds\":1", "seconds\":2")] {
            let (repo, options, records) = timing_branch(from);
            if from != to {
                move_timings(&repo, from, to);
            }
            let rest = records.strip_prefix(UNUSED_READING).unwrap();
            repo.write(TIMING_PATHS[to], &format!("{replacement}{rest}"));
            let result = timing_preview(&repo, &options);
            let failures = result.gate.unwrap().verdict.failures;
            assert!(!result.passed && failures.len() == 1, "{failures:?}");
            assert!(failures[0].reason.contains(TIMING_PATHS[to]), "{failures:?}");
            assert!(failures[0].reason.contains("restore base timing line 1"), "{failures:?}");
        }
    }
}

#[test]
fn timing_paths_audit_configured_replay_on_unrelated_edits() {
    for configured in [false, true] {
        let (repo, options, _) = timing_branch(0);
        let root = repo.directory.path();
        fs::remove_file(root.join(TIMING_PATHS[0])).unwrap();
        if !configured {
            fs::remove_file(root.join(CEILING_PATHS[0])).unwrap();
        }
        repo.commit();
        repo.command(&["git", "update-ref", "refs/heads/main", "HEAD"]);
        repo.write("leaf/readme.md", "A documentation edit.\n");
        let result = timing_preview(&repo, &options);
        assert_eq!(result.passed, !configured, "{result:?}");
        let failures = result.gate.unwrap().verdict.failures;
        if configured {
            assert_eq!(failures.len(), 1, "{failures:?}");
            let reason = &failures[0].reason;
            assert!(TIMING_PATHS.iter().all(|path| reason.contains(path)), "{reason}");
            assert!(reason.contains("neither exists"), "{reason}");
        }
    }
}

#[test]
fn timing_paths_report_missing_ceilings_with_a_dropped_line() {
    let (repo, options, records) = timing_branch(0);
    move_timings(&repo, 0, 1);
    fs::remove_file(repo.directory.path().join(CEILING_PATHS[1])).unwrap();
    repo.write(TIMING_PATHS[1], records.strip_prefix(UNUSED_READING).unwrap());
    let result = timing_preview(&repo, &options);
    assert!(!result.passed, "{result:?}");
    let failures = result.gate.unwrap().verdict.failures;
    assert_eq!(failures.len(), 2, "{failures:?}");
    for (path, message) in
        [(TIMING_PATHS[1], "restore base timing line 1"), (CEILING_PATHS[0], "neither exists")]
    {
        assert!(
            failures.iter().any(|f| f.reason.contains(path) && f.reason.contains(message)),
            "{failures:?}"
        );
    }
}

#[test]
fn timing_paths_ignore_a_directory_at_an_alias_in_admission() {
    let (repo, options, records) = timing_branch(0);
    repo.write(&format!("{}/archive.md", TIMING_PATHS[1]), "An archive.\n");
    repo.write(TIMING_PATHS[0], &(records + &UNUSED_READING.replace("retained", "appended")));
    let result = timing_preview(&repo, &options);
    assert!(result.passed, "{result:?}");
}

#[test]
fn timing_paths_apply_the_same_ceiling_in_both_places() {
    let mut in_place = Vec::new();
    for (from, to) in [(0, 0), (0, 1), (1, 1)] {
        let (repo, options, _) = timing_branch(from);
        if from != to {
            move_timings(&repo, from, to);
        }
        repo.write(CEILING_PATHS[to], &CEILINGS.replace("1000", "0"));
        let result = timing_preview(&repo, &options);
        let failures = result.gate.unwrap().verdict.failures;
        assert!(!result.passed && !failures.is_empty(), "{from} -> {to}: {failures:?}");
        let reasons: Vec<_> = failures
            .iter()
            .map(|failure| {
                failure
                    .reason
                    .split_once(CEILING_PATHS[to])
                    .unwrap_or_else(|| panic!("{from} -> {to}: {:?}", failure.reason))
                    .1
                    .to_owned()
            })
            .collect();
        if from == 0 && to == 0 {
            assert!(
                reasons.iter().any(|reason| reason.contains("above the 0 s ceiling")),
                "{reasons:?}"
            );
            in_place = reasons;
        } else {
            assert_eq!(reasons, in_place);
        }
    }
}

#[test]
fn timing_paths_refuse_duplicates_and_missing_files() {
    for (paths, timing) in [(TIMING_PATHS, true), (CEILING_PATHS, false)] {
        for duplicate in [true, false] {
            let (repo, options, records) = timing_branch(0);
            if duplicate {
                repo.write(paths[1], if timing { &records } else { CEILINGS });
            } else {
                fs::remove_file(repo.directory.path().join(paths[0])).unwrap();
            }
            let result = timing_preview(&repo, &options);
            assert!(!result.passed, "{duplicate} {paths:?}: {result:?}");
            if duplicate {
                let expected = format!(
                    "check-failed: keep exactly one of {} and {}; both exist",
                    paths[0], paths[1]
                );
                assert_eq!(
                    result.failures.iter().filter(|f| f.reason == expected).count(),
                    1,
                    "{result:?}"
                );
                assert!(
                    result.failures.iter().all(|f| !f.reason.starts_with("merge-conflict:")),
                    "{result:?}"
                );
            }
            let gate = result.gate.unwrap();
            let problem = if duplicate { "both exist" } else { "neither exists" };
            assert!(
                gate.verdict.failures.iter().any(|f| {
                    paths.iter().all(|path| f.reason.contains(path))
                        && f.reason.contains("exactly one")
                        && f.reason.contains(problem)
                }),
                "{duplicate} {paths:?}: {:?}",
                gate.verdict.failures
            );
        }
    }
}

#[test]
fn timing_paths_union_preserves_a_main_append_during_the_move() {
    let (repo, options, records) = timing_branch(0);
    let root = repo.directory.path();
    for path in TIMING_PATHS.into_iter().chain(CEILING_PATHS) {
        assert_eq!(
            git(root, &["check-attr", "--source", "main", "merge", "--", path]).unwrap(),
            format!("{path}: merge: union")
        );
    }
    let base = git(root, &["rev-parse", "main"]).unwrap();
    let appended = records + &UNUSED_READING.replace("retained", "appended");
    repo.write(TIMING_PATHS[0], &appended);
    repo.commit();
    repo.command(&["git", "update-ref", "refs/heads/main", "HEAD"]);
    repo.command(&["git", "reset", "--hard", &base]);
    move_timings(&repo, 0, 1);
    let result = timing_preview(&repo, &options);
    assert!(result.passed, "{result:?}");
    let tree = result.gate.unwrap().verdict.tree.unwrap();
    let path = format!("{tree}:{}", TIMING_PATHS[1]);
    assert_eq!(capture(root, &["git", "show", &path], &[], None).unwrap(), appended);
}

#[test]
fn command_edits_cannot_pick_up_readings_made_for_the_old_command() {
    let file = "loop/tables/units/measured.toml";
    let base = "check = 'true # old'\nmeasured_ms = 5\nbudget_ms = 100\nreadings_ms = [1,2,3,4,5]\ngate = true\npaths = ['leaf']\n";
    let command = base.replace("# old", "# new");
    let measured = base.replace("[1,2,3,4,5]", "[2,3,4,5,5]");
    for (left, right) in [(&command, &measured), (&measured, &command)] {
        let (_repo, options) = branches(file, base, left, right);
        let result = submit_with(&options, |_, _| panic!("unmeasured command reached the gate"));
        assert!(result.failures[0].reason.contains("remeasure"), "{result:?}");
    }
}

#[test]
fn concurrent_readings_for_one_identity_are_refused_by_the_queue() {
    let (repo, options, records) = timing_branch(1);
    let root = repo.directory.path();
    let base = git(root, &["rev-parse", "main"]).unwrap();
    let first = records.clone() + &UNUSED_READING.replace("seconds\":1", "seconds\":2");
    repo.write(TIMING_PATHS[1], &first);
    repo.commit();
    repo.command(&["git", "update-ref", "refs/heads/main", "HEAD"]);
    repo.command(&["git", "reset", "--hard", &base]);
    // Another branch appends a different measured reading for the same identity atop the same base.
    let second = records.clone() + &UNUSED_READING.replace("seconds\":1", "seconds\":3");
    repo.write(TIMING_PATHS[1], &second);
    let refused = timing_preview(&repo, &options);
    assert!(!refused.passed, "{refused:?}");
    assert!(
        refused
            .failures
            .iter()
            .any(|f| f.reason.contains("append one reading of each evidence kind for an identity")),
        "{refused:?}"
    );
    // Appending a reading for a distinct identity atop the same base still merges cleanly, even
    // when main legally remeasured the first identity across two sequential commits.
    repo.command(&["git", "reset", "--hard", "main"]);
    let first_again = first + &UNUSED_READING.replace("seconds\":1", "seconds\":4");
    repo.write(TIMING_PATHS[1], &first_again);
    repo.commit();
    repo.command(&["git", "update-ref", "refs/heads/main", "HEAD"]);
    repo.command(&["git", "reset", "--hard", &base]);
    let distinct = records + &UNUSED_READING.replace("retained", "distinct");
    repo.write(TIMING_PATHS[1], &distinct);
    let admitted = timing_preview(&repo, &options);
    assert!(admitted.passed, "{admitted:?}");
}
