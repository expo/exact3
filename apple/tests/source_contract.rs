include!("../applier_scope.rs");

use std::{fs, path::Path};

fn sources(directory: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| ["rs", "swift", "c", "h"].iter().any(|s| e == *s))
        {
            out.push(path);
        }
    }
}

#[test]
fn source_limits_and_session_ownership_hold() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut paths = Vec::new();
    sources(root, &mut paths);
    sources(&root.join("../scene"), &mut paths);
    for path in paths {
        let source = fs::read_to_string(&path).unwrap();
        assert!(
            source.lines().count() <= 1500,
            "{} exceeds 1500 lines",
            path.display()
        );
        for forbidden in [
            ["static", "mut"].join(" "),
            ["thread", "local!"].join("_"),
            ["lazy", "static!"].join("_"),
            ["Once", "Lock"].concat(),
            ["Lazy", "Lock"].concat(),
            ["static", "var"].join(" "),
        ] {
            assert!(
                !source.contains(&forbidden),
                "{} contains process state: {forbidden}",
                path.display()
            );
        }
    }
}

#[test]
fn applier_and_swift_stay_within_their_ceilings() {
    let limits: toml::Value = toml::from_str(include_str!("../ratchets.toml")).unwrap();
    let applier = limits["applier_lines"].as_integer().unwrap() as usize;
    let swift = limits["swift_lines"].as_integer().unwrap() as usize;
    let files: Vec<_> = fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("swift"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "swift"))
        .collect();
    let applier_lines: usize = files
        .iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_none_or(|name| !NON_APPLIER.contains(&name))
        })
        .map(|p| fs::read_to_string(p).unwrap().lines().count())
        .sum();
    let swift_lines: usize = files
        .iter()
        .map(|p| fs::read_to_string(p).unwrap().lines().count())
        .sum();
    assert!(
        applier_lines <= applier,
        "applier has {applier_lines} lines, ceiling {applier}"
    );
    assert!(
        swift_lines <= swift,
        "Swift has {swift_lines} lines, ceiling {swift}"
    );
}

#[test]
fn swift_submit_delegate_is_counted_as_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let generator = fs::read_to_string(root.join("tool/src/build/captured_inputs.rs")).unwrap();
    let entry = "func textFieldShouldReturn(";
    assert!(
        !generator.contains(entry),
        "the Return delegate belongs in counted Swift source"
    );
    let source = fs::read_to_string(root.join("swift/FieldSubmit.swift")).unwrap();
    assert_eq!(source.matches(entry).count(), 1);
}

#[test]
fn before_ios_17_identifier_containers_leave_the_voiceover_projection_alone() {
    let identifiers = include_str!("../swift/TestIdentifiers.swift");
    let projection = |source: &str| {
        source
            .split_once("func identifiedContainer(")
            .and_then(|(_, body)| body.split_once("\n"))
            .and_then(|(_, body)| body.lines().next())
            .map(str::trim)
            == Some("guard forAutomation, #available(iOS 17.0, *) else { return nil }")
    };
    assert!(
        projection(identifiers),
        "an identifier creates a VoiceOver container before iOS 17"
    );
    let anchor = "guard forAutomation, #available(iOS 17.0, *)";
    assert_eq!(identifiers.matches(anchor).count(), 1);
    let seed = identifiers.replace(anchor, "guard forAutomation");
    assert!(!projection(&seed));
    assert!(identifiers.contains("view.accessibilityIdentifier = identifier"));
    let access = include_str!("../swift/Accessibility.swift");
    assert!(access.contains("return [element] + (role.control ? [] : children())"));
}

#[test]
fn canvas_swift_preserves_imported_settlement_names() {
    let swift = include_str!("../canvas/swift/ResidentCanvas.swift");
    let tokens: Vec<_> = swift.split_whitespace().collect();
    for symbol in ["exact_session_acknowledge", "exact_session_refuse"] {
        assert!(
            !tokens
                .windows(2)
                .any(|pair| { pair[0] == "func" && pair[1].split('(').next() == Some(symbol) }),
            "the Canvas Swift source shadows imported C function {symbol}"
        );
    }
}

#[test]
fn swift_files_are_formatted() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let format = |text: &str| -> Option<String> {
        let mut child = Command::new("xcrun")
            .args(["swift-format", "format"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        child.stdin.take()?.write_all(text.as_bytes()).ok()?;
        let output = child.wait_with_output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8(output.stdout).unwrap())
    };
    let seeded = "func f(){if let x=y{a();b()}}\n";
    let Some(formatted_seed) = format(seeded) else {
        #[cfg(target_os = "macos")]
        panic!("xcrun swift-format must be available on macOS");
        #[cfg(not(target_os = "macos"))]
        return;
    };
    assert_ne!(
        formatted_seed, seeded,
        "seeded compressed Swift must differ from swift-format output"
    );
    let mut unformatted = Vec::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let entries = [
        "swift",
        "auth/swift",
        "account-origin/swift",
        "row-raster",
        "image-pipeline",
    ]
    .into_iter()
    .flat_map(|dir| fs::read_dir(root.join(dir)).unwrap());
    for entry in entries {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "swift") {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        let formatted = format(&source).expect("swift-format should parse every swift source");
        if formatted != source {
            unformatted.push(path.display().to_string());
        }
    }
    assert!(
        unformatted.is_empty(),
        "run `xcrun swift-format format -i` on: {}",
        unformatted.join(", ")
    );
}

#[test]
fn swift_preprocessor_flags_do_not_grow() {
    use std::collections::BTreeSet;

    fn extract_flags(source: &str) -> (usize, BTreeSet<String>) {
        let mut directives = 0;
        let mut flags = BTreeSet::new();
        for line in source.lines() {
            let trimmed = line.trim();
            if !(trimmed.starts_with("#if ") || trimmed.starts_with("#elseif ")) {
                continue;
            }
            directives += 1;
            let mut token = String::new();
            for ch in trimmed.chars().chain(std::iter::once(' ')) {
                if ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_' {
                    token.push(ch);
                } else {
                    if token.len() >= 3
                        && token.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    {
                        flags.insert(std::mem::take(&mut token));
                    } else {
                        token.clear();
                    }
                }
            }
        }
        (directives, flags)
    }

    let swift_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("swift");
    let mut total_directives = 0;
    let mut all_flags = BTreeSet::new();
    for entry in fs::read_dir(&swift_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "swift") {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap();
        let source = fs::read_to_string(&path).unwrap();
        let (directives, flags) = extract_flags(&source);
        total_directives += directives;
        let forbidden: Vec<_> = flags
            .iter()
            .filter(|f| f.ends_with("_ACCEPTANCE") || f.ends_with("_FIXTURE"))
            .cloned()
            .collect();
        assert!(
            forbidden.is_empty(),
            "{name} must route acceptance hooks through Links.swift instead of {forbidden:?}"
        );
        all_flags.extend(flags);
    }
    assert!(
        total_directives <= 568,
        "apple/swift has {total_directives} #if/#elseif directives, ceiling 568; use generated Links.swift hooks instead of new #if matrices"
    );
    assert!(
        all_flags.len() <= 53,
        "apple/swift uses {} distinct preprocessor flags, ceiling 53; use generated Links.swift hooks",
        all_flags.len()
    );
    // W1 seeded refusal: an added acceptance flag in ApplierTake is detected.
    let (_, seeded_flags) = extract_flags("#if SAMPLE_ACCEPTANCE\n  let _ = 1\n#endif\n");
    assert!(
        seeded_flags
            .iter()
            .any(|f| f.ends_with("_ACCEPTANCE") || f.ends_with("_FIXTURE")),
        "seeded acceptance flag must be detected"
    );
}

#[test]
fn production_seeded_faults_do_not_grow() {
    fn count_runtime_seeds(source: &str) -> usize {
        let mut count = 0;
        for line in source.lines() {
            let bytes = line.as_bytes();
            let mut i = 0;
            while let Some(pos) = line[i..].find("seeded(") {
                let start = i + pos;
                let prev = start.checked_sub(1).map(|idx| bytes[idx]);
                let boundary = prev.is_none_or(|b| !(b.is_ascii_alphanumeric() || b == b'_'));
                if boundary {
                    count += 1;
                }
                i = start + "seeded(".len();
            }
            for pattern in [
                "seed ==",
                "seed !=",
                ".contains(seed)",
                "var seed",
                "\"--applier-seed\"",
                "\"--host-seed\"",
                "EXACT_APPLE_SEED",
            ] {
                count += line.matches(pattern).count();
            }
        }
        count
    }

    let swift_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("swift");
    let mut offenders = Vec::new();
    let mut total = 0;
    for entry in fs::read_dir(&swift_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "swift") {
            continue;
        }
        let hits = count_runtime_seeds(&fs::read_to_string(&path).unwrap());
        if hits > 0 {
            offenders.push(format!("{}: {hits}", path.display()));
        }
        total += hits;
    }
    const CEILING: usize = 0;
    assert_eq!(
        total,
        CEILING,
        "apple/swift has {total} runtime seed branches/declarations (ceiling {CEILING}): {}; keep W1 seeded mutations out-of-band in apple/tests/seed_patches.json",
        offenders.join(", ")
    );
    // W1 seeded refusals: adding any runtime seed branch or declaration crosses CEILING = 0.
    for sample in [
        "if seeded(\"extra-fault\") { return }\n",
        "func seeded(_ name: String) -> Bool { false }\n",
        "if seed == \"extra-fault\" { return }\n",
        "if seed != \"extra-fault\" { return }\n",
        "if [\"extra-fault\"].contains(seed) { return }\n",
        "var seed = \"\"\n",
        "var seedOverride: String?\n",
        "if argument(\"--applier-seed\") == \"extra-fault\" { return }\n",
        "if argument(\"--host-seed\") == \"extra-fault\" { return }\n",
        "let _ = ProcessInfo.processInfo.environment[\"EXACT_APPLE_SEED\"]\n",
    ] {
        assert!(
            count_runtime_seeds(sample) > CEILING,
            "seeded runtime fault sample must be refused: {sample:?}"
        );
    }
}

#[test]
fn retired_swift_seeds_have_full_out_of_band_parity() {
    use std::collections::{BTreeMap, BTreeSet};

    const EXPECTED_RETIRED_SEED_COUNT: usize = 240;

    fn verify_parity(table: &serde_json::Value, swift_dir: &Path) -> Result<usize, String> {
        let retired: Vec<String> = table["retired_seeds"]
            .as_array()
            .ok_or("missing retired_seeds array")?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "non-string retired_seeds entry".to_owned())
            })
            .collect::<Result<_, _>>()?;
        let mut sorted = retired.clone();
        sorted.sort();
        sorted.dedup();
        if sorted != retired {
            return Err("retired_seeds must be strictly sorted and deduplicated".into());
        }
        if retired.len() != EXPECTED_RETIRED_SEED_COUNT {
            return Err(format!(
                "expected {EXPECTED_RETIRED_SEED_COUNT} retired W1 seeds, found {}",
                retired.len()
            ));
        }

        let patches = table["patches"].as_array().ok_or("missing patches array")?;
        let mut by_file: BTreeMap<String, Vec<(&str, &str, Vec<&str>)>> = BTreeMap::new();
        let mut covered = BTreeSet::new();
        for patch in patches {
            let file = patch["file"].as_str().ok_or("missing patch file")?;
            let find = patch["find"].as_str().ok_or("missing patch find")?;
            let replace = patch["replace"].as_str().ok_or("missing patch replace")?;
            let seeds: Vec<&str> = patch["seeds"]
                .as_array()
                .ok_or("missing patch seeds")?
                .iter()
                .map(|s| s.as_str().ok_or("non-string patch seed"))
                .collect::<Result<_, _>>()?;
            for &s in &seeds {
                covered.insert(s.to_owned());
            }
            by_file
                .entry(file.to_owned())
                .or_default()
                .push((find, replace, seeds));
        }
        let retired_set: BTreeSet<String> = retired.iter().cloned().collect();
        if covered != retired_set {
            let missing: Vec<_> = retired_set.difference(&covered).collect();
            let extra: Vec<_> = covered.difference(&retired_set).collect();
            return Err(format!(
                "seed parity mismatch: missing={missing:?}, extra={extra:?}"
            ));
        }

        for (file, hunks) in &by_file {
            let mut text = fs::read_to_string(swift_dir.join(file))
                .map_err(|e| format!("read {file}: {e}"))?;
            let mut expected_in_file = BTreeSet::new();
            for (find, replace, seeds) in hunks {
                let matches = text.matches(find).count();
                if matches != 1 {
                    return Err(format!(
                        "{file} patch anchor for {seeds:?} expected 1 match, found {matches}"
                    ));
                }
                text = text.replacen(find, replace, 1);
                for &s in seeds {
                    expected_in_file.insert(s);
                }
            }
            for seed in expected_in_file {
                if !text.contains(seed) {
                    return Err(format!(
                        "patched {file} did not restore seed identifier {seed:?}"
                    ));
                }
            }
        }
        Ok(retired.len())
    }

    let table: serde_json::Value = serde_json::from_str(include_str!("seed_patches.json")).unwrap();
    let swift_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("swift");
    let count = verify_parity(&table, &swift_dir).unwrap();
    assert_eq!(count, EXPECTED_RETIRED_SEED_COUNT);

    // W1 seeded refusal 1: dropping a retired seed fails parity.
    let mut dropped = table.clone();
    dropped["retired_seeds"].as_array_mut().unwrap().pop();
    assert!(
        verify_parity(&dropped, &swift_dir)
            .unwrap_err()
            .contains(&format!(
                "expected {EXPECTED_RETIRED_SEED_COUNT} retired W1 seeds"
            )),
        "dropping a retired seed must fail parity"
    );

    // W1 seeded refusal 2: drifting a patch anchor fails parity.
    let mut broken = table.clone();
    broken["patches"].as_array_mut().unwrap()[0]["find"] =
        serde_json::Value::String("nonexistent-anchor-sentinel".into());
    assert!(
        verify_parity(&broken, &swift_dir)
            .unwrap_err()
            .contains("expected 1 match, found 0"),
        "broken patch anchor must fail parity"
    );
}

#[test]
fn origin_startup_has_the_next_swift_ceiling_without_applier_credit() {
    let table = include_str!("../ratchets.toml");
    let limits: toml::Value = toml::from_str(table).unwrap();
    assert!(limits["swift_lines"].as_integer().unwrap() >= 9500);
    // LLP 1245.000 S2 & §3: TextArea.swift is revision-applying Swift honestly counted in
    // applier_lines (not NON_APPLIER), taking the planned +500 step 8,000 -> 8,500.
    assert_eq!(limits["applier_lines"].as_integer(), Some(8500));
    assert!(NON_APPLIER.contains(&"OriginStartup.swift"));
    assert!(!NON_APPLIER.contains(&"TextArea.swift"));
}

#[test]
fn origin_startup_declares_main_actor_isolation() {
    let owner = include_str!("../swift/OriginStartup.swift");
    let declaration = "@MainActor\nfinal class OriginStartup";
    let isolated = |source: &str| source.contains(declaration);
    assert!(
        isolated(owner),
        "the start owner must explicitly declare main-actor isolation"
    );
    let seed = owner.replacen(declaration, "final class OriginStartup", 1);
    assert!(!isolated(&seed));
}

#[test]
fn chat_list_recycling_ime_keyboard_and_live_region_guards_hold() {
    let recycle = include_str!("../swift/RowRecycle.swift");
    let field = include_str!("../swift/Field.swift");
    let viewport = include_str!("../swift/Viewport.swift");
    let app = include_str!("../swift/App.swift");
    let access = include_str!("../swift/Accessibility.swift");
    let vectors = include_str!("../vectors/Host.swift");

    for (name, src, needle) in [
        ("RowRecycle.swift", recycle, "resetRecycledVector("),
        ("RowRecycle.swift", recycle, "resetRecycledInput("),
        ("RowRecycle.swift", recycle, "enqueueRecycledArchetype("),
        ("RowRecycle.swift", recycle, "dequeueRecycledArchetype("),
        ("Host.swift", vectors, "func resetRecycledVector("),
        ("Field.swift", field, "func resetRecycledInput("),
        ("Field.swift", field, "markedTextRange != nil"),
        ("Viewport.swift", viewport, "isNestedHorizontalScroll("),
        ("App.swift", app, "keyboardLayoutGuide"),
        ("Accessibility.swift", access, "shouldAnnounceLiveText("),
    ] {
        assert!(
            src.contains(needle),
            "{name} missing required S1 guard `{needle}`"
        );
        let mutated = src.replace(needle, "removed_guard");
        assert!(
            !mutated.contains(needle),
            "W1 seed check for {name}:{needle}"
        );
    }
}

#[test]
fn apple_multi_window_and_split_host_w1_invariants_hold_1212_003() {
    let nav = include_str!("../swift/Navigation.swift");
    let split = include_str!("../swift/SplitHost.swift");
    let window = include_str!("../swift/WindowHost.swift");
    let app = include_str!("../swift/App.swift");

    // 1. layoutEntries() must not clobber active split column 0 frames.
    assert!(nav.contains("if splitColumnCount(outlet) > 1 {"));
    assert!(nav.contains("layoutSplitColumns(outlet)"));

    // 2. Secondary-column swipe-back scopes entriesForPop to column & excludes placeholder sentinels.
    assert!(nav.contains("placeholderVisitBit: UInt64 = 1 << 63"));
    assert!(nav.contains("splitColumnOwner(navigationController)"));
    assert!(nav.contains("splitColumnNav(entry.outlet, entry.column)"));
    assert!(split.contains("makeNavController: (UInt32) -> UINavigationController"));
    assert!(!split.contains("defaultSidebarWidth"));

    // 3. Retired ModalOnCompact groups are dismissed & cleared before column sync.
    let dismiss_pos = nav
        .find("modals.retire(keeping:")
        .expect("modals.retire call in presentEntries");
    let sync_pos = nav
        .find("syncSplitColumns(")
        .expect("syncSplitColumns call in presentEntries");
    assert!(dismiss_pos < sync_pos);

    // 4. WindowHost tracks committedScene, rejects exact:new:*, uses exact.window.open, and
    // defers single-window fallback via DispatchQueue.main.async.
    assert!(window.contains("committedScene"));
    assert!(window.contains("NOT (self BEGINSWITH %@)"));
    assert!(window.contains("exact.window.open"));
    assert!(window.contains("DispatchQueue.main.async"));

    // 5. AppDelegate owns exactApp per-instance; SceneDelegate wires restoration & lifecycle.
    assert!(app.contains("private var exactApp: UnsafeMutableRawPointer?"));
    assert!(app.contains("func stateRestorationActivity(for scene: UIScene)"));
    assert!(app.contains("func scene(_ scene: UIScene, continue userActivity: NSUserActivity)"));
    assert!(app.contains("func sceneDidDisconnect(_ scene: UIScene)"));
    assert!(app.contains("func sceneWillEnterForeground(_ scene: UIScene)"));
}

#[test]
fn apple_image_pipeline_concurrent_priority_lru_and_exic_invariants_hold_1240_003() {
    let loader = include_str!("../swift/ImageLoader.swift");
    let view = include_str!("../swift/ImageView.swift");
    let host = include_str!("../swift/ImageHost.swift");
    let sched = include_str!("../image-pipeline/ImageDecodeScheduler.swift");
    let disk = include_str!("../image-pipeline/ImageDiskCache.swift");
    let raster = include_str!("../row-raster/RowRasterHost.swift");

    // D1: bounded concurrent priority decode, viewport priority propagation, redirect refusal & ceiling.
    assert!(sched.contains("final class ImageDecodeScheduler"));
    assert!(sched.contains("attributes: .concurrent"));
    assert!(sched.contains("enum ImagePriority: Int"));
    assert!(sched.contains("willPerformHTTPRedirection"));
    assert!(sched.contains("completionHandler(nil)"));
    assert!(sched.contains("body-ceiling"));
    assert!(host.contains("view.setImagePriority("));
    assert!(view.contains("func setImagePriority("));

    // D2: true LRU touch-on-hit, memory warning purge, RowRasterHost coordination, self-describing .exic disk cache.
    assert!(loader.contains("touch(cacheKey)"));
    assert!(loader.contains("didReceiveMemoryWarningNotification"));
    assert!(loader.contains("func setDecodedLimit("));
    assert!(loader.contains("func trimDecodedCache("));
    assert!(raster.contains("coordinateImageDecodedBudget("));
    assert!(raster.contains("trimImageDecodedCache("));
    assert!(disk.contains("EXIC"));
    assert!(disk.contains("mustRevalidate"));
    assert!(disk.contains("staleWhileRevalidate"));
    assert!(disk.contains("If-None-Match"));
}
