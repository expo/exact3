#[path = "../navigation_forms/observer.rs"]
mod observer;

use exact_apple_tool::{
    build::{self, Options, Product},
    root,
    simulator::{self, simctl},
    Result,
};
use std::path::Path;

#[test]
#[cfg(debug_assertions)]
fn authored_inert_gate_scene_reads_follow_nodes() {
    use exact_scene::{flag, Header, Host, Kind, Node, Revision, Snapshot, Table, Tier, SCHEMA};
    use std::{cell::Cell, time::Instant};

    let mut failures = Vec::new();
    for depth in [1, 8, 64] {
        let started = Instant::now();
        let rows = 65;
        let mut revision = Revision {
            header: Header {
                schema: SCHEMA,
                session: 1,
                revision: 1,
                generation: 1,
                whole: 1,
                roots: 1,
                tables: 1 << Table::Node as u32,
                ..Header::default()
            },
            children: vec![1],
            ..Revision::default()
        };
        for node in 1..=rows {
            let children = match node {
                1 => (2..=rows)
                    .filter(|child| *child == 2 || *child > depth + 1)
                    .collect(),
                2.. if node <= depth => vec![node + 1],
                _ => vec![],
            };
            revision.nodes.push(Node {
                node,
                generation: 1,
                kind: Kind::Button as u32,
                flags: if node == 1 { flag::AUTHOREDINERT } else { 0 },
                children_offset: revision.children.len() as u32,
                children_count: children.len() as u32,
                ..Node::default()
            });
            revision.children.extend(children);
        }
        let mut snapshot = Snapshot::default();
        snapshot.apply(&revision).unwrap();
        let work = Cell::new([0; 3]);
        for node in snapshot.all_reading_order() {
            assert_eq!(snapshot.tier(node, Host::Uikit), Some(Tier::View));
            assert!(snapshot.counted_inert(node, &work));
        }
        let [reads, _, _] = work.get();
        eprintln!(
            "inert gates: {rows} mounted, depth {depth}, {reads} scene reads in {:?}",
            started.elapsed()
        );
        if reads > 4 * rows as usize {
            failures.push((depth, reads));
        }
    }
    // The Apple gate's per-node ancestor-walk seed is pinned to the scene's real reads.
    assert_eq!(
        failures,
        [(64, 4225)],
        "the old gate must exceed four reads per node"
    );
}

fn inert_source(held: usize, retained: usize, starts_held: bool, can_uncover: bool) -> String {
    inert_source_with_depth(held, retained, starts_held, can_uncover, 0)
}

fn inert_source_with_depth(
    held: usize,
    retained: usize,
    starts_held: bool,
    can_uncover: bool,
    depth: usize,
) -> String {
    let has_work = depth != 0;
    let mut work = String::from("component InertWork\n  view\n    scroll width=0 height=0\n");
    for level in 1..depth {
        work.push_str(&format!(
            "{}scroll width=0 height=0\n",
            "  ".repeat(level + 2)
        ));
    }
    for _ in depth.max(1)..65 {
        work.push_str("      scroll width=0 height=0\n");
    }
    format!(
        "component App\n  view\n    InertFixture(heldRows={held}, retainedRows={retained}, startsHeld={starts_held}, canUncover={can_uncover}, hasWork={has_work})\n{}\n{work}",
        include_str!("authored-inert.contract"),
    )
}

fn inert_descendants(scene: &exact_scene::Snapshot) -> Result<(u32, u32)> {
    use exact_scene::Role;

    let order = scene.all_reading_order();
    let status = order
        .iter()
        .copied()
        .find(|&id| scene.role(id) == Some(Role::Status))
        .ok_or("missing status")?;
    let control = order
        .into_iter()
        .find(|&id| {
            scene.content_name(id).as_deref() == Some("Count item")
                && scene.role(id) == Some(Role::Button)
        })
        .ok_or("missing child button")?;
    Ok((status, control))
}

#[test]
fn authored_inert_in_the_scene() -> Result<()> {
    use exact_engine_api::{
        Acknowledgement, Answered, Engine, Event, Metrics, Platform, Question, Verdict, Viewport,
    };
    use exact_engine_interim::{Interim, Links};
    use exact_scene::{Entry, Snapshot, Table, Text};

    struct Measure;
    impl Platform for Measure {
        fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
            let advance = (text.len() as f32 * size).min(width);
            Metrics {
                width: advance,
                height: size,
                baseline: size,
            }
        }
    }

    let open = |held, retained, depth| -> Result<_> {
        let plan = contract::compile(&inert_source_with_depth(held, retained, true, true, depth))
            .map_err(|error| error.to_string())?;
        assert!(plan.bindings.iter().any(|binding| {
            binding.kind == exact_plan::BindingKind::Prop
                && binding.id == exact_kernel::PropId::Inert as u16
        }));
        let mut engine = Interim::from_plan(
            &plan.encode(),
            1,
            Box::new(Measure),
            Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            Links::ALL,
        )?;
        engine.open("/").map_err(|error| error.detail)?;
        let revision = engine
            .take_revision()?
            .ok_or("missing authored inert publication")?;
        let mut scene = Snapshot::default();
        scene.apply(&revision)?;
        Ok((engine, scene, revision))
    };
    let (mut engine, mut scene, revision) = open(0, 0, 0)?;
    let base = scene.all_reading_order().len();
    for (held, retained) in [(0, 0), (40, 0), (0, 128), (40, 128)] {
        let (_, fixture, _) = open(held, retained, 0)?;
        let mounted = fixture.all_reading_order();
        let gated = mounted.iter().filter(|&&id| fixture.inert(id)).count();
        assert_eq!(mounted.len(), base + held + retained);
        assert_eq!(gated, 5 + held);
        eprintln!(
            "inert fixture: {gated} scoped nodes of {} mounted",
            mounted.len()
        );
    }
    for depth in [8, 64] {
        use exact_scene::{Host, Tier};
        let (_, fixture, _) = open(0, 0, depth)?;
        let mounted = fixture.all_reading_order();
        assert_eq!(mounted.len(), base + 65);
        let gates = mounted
            .iter()
            .filter(|&&id| fixture.inert(id) && fixture.tier(id, Host::Uikit) == Some(Tier::View))
            .count();
        assert!(
            gates >= 65,
            "depth {depth} only has {gates} mounted gate views"
        );
    }
    let (status, control) = inert_descendants(&scene)?;
    assert_eq!(
        scene.row::<Text>(status).map(|(_, s)| s.as_str()),
        Some("Inventory ready")
    );
    let intermediate = scene
        .parent(status)
        .ok_or("missing intermediate container")?;
    let ancestor = scene
        .parent(intermediate)
        .ok_or("missing inert container")?;
    let find = |engine: &mut Interim, test_id: &str| match engine.sync(Question::Find {
        test_id: test_id.into(),
    }) {
        Ok(Answered::Node(Some(node))) => node,
        other => panic!("missing {test_id}: {other:?}"),
    };
    assert_eq!(scene.parent(control), Some(intermediate));
    let mut covered_revision = revision.clone();
    covered_revision.header.tables |= 1 << Table::Entry as u32;
    covered_revision.entries = vec![
        Entry::new(1, ancestor, 0, 0, 0, 0, 0, 0),
        Entry::new(2, 0, 0, 1, 0, 0, 0, 0),
    ];
    let mut covered_scene = Snapshot::default();
    covered_scene.apply(&covered_revision)?;
    let covered_order = covered_scene.reading_order();
    assert!(!covered_order.contains(&status) && !covered_order.contains(&control));
    assert_eq!(inert_descendants(&covered_scene)?, (status, control));
    eprintln!(
        "covered scene seed: both descendants are structural and absent from live reading order"
    );
    let live_order = scene.reading_order();
    let initial = [
        scene.inert(ancestor),
        scene.inert(status),
        scene.inert(control),
        !scene.takes_input(control),
        !live_order.contains(&status),
        !live_order.contains(&control),
    ];
    eprintln!(
        "authored inert scene: gates={initial:?} tables={:#x}",
        revision.header.tables,
    );
    #[cfg(exact_native)]
    eprintln!(
        "inert ancestor Covered={:?} Effect={:?}",
        scene.row::<exact_scene::Covered>(ancestor),
        scene.row::<exact_scene::Effect>(ancestor)
    );
    let h = revision.header;
    let acknowledgement = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(engine.acknowledge(acknowledgement), Verdict::Accepted);
    let reveal = find(&mut engine, "uncover");
    assert_eq!(engine.post(Event::Press { node: reveal }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let revision = engine
        .take_revision()?
        .ok_or("missing uncovered publication")?;
    scene.apply(&revision)?;
    assert!(!scene.inert(status) && scene.takes_input(control));
    let uncovered_order = scene.reading_order();
    assert!(uncovered_order.contains(&status) && uncovered_order.contains(&control));
    assert_eq!(initial, [true; 6], "scene gates and live reading order");
    Ok(())
}

fn with_status_device<T>(
    session: &str,
    body: impl FnOnce(&mut simulator::Simulator) -> Result<T>,
) -> Result<T> {
    // Dropping the owned device deletes it, so a panic below leaves no device behind.
    let mut device = simulator::Simulator::fresh_named(session)?;
    let result = body(&mut device);
    let cleanup = device.delete();
    result.and_then(|value| cleanup.map(|()| value))
}

#[test]
fn status_device_is_deleted_when_body_panics() {
    use std::os::unix::fs::PermissionsExt as _;
    const CHILD_ENV: &str = "EXACT_STATUS_PANIC_DELETE_CHILD";
    if std::env::var_os(CHILD_ENV).is_some() {
        let unwound = std::panic::catch_unwind(|| {
            let _: Result<()> =
                with_status_device("status-panic-test", |_| panic!("forced status unwind"));
        });
        assert!(unwound.is_err(), "expected forced panic");
        return;
    }
    let dir = std::env::temp_dir().join(format!("exact-status-panic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let trace = dir.join("simctl.trace");
    let pin = simulator::pin();
    let inventory = format!(
        r#"{{"devicetypes":[{{"identifier":"{dt}"}}],"runtimes":[{{"identifier":"{rt}","isAvailable":true,"version":"26.0","buildversion":"26A1","supportedDeviceTypes":[{{"identifier":"{dt}"}}]}}]}}"#,
        dt = pin.device_type,
        rt = pin.runtime,
    );
    let xcrun = dir.join("xcrun");
    std::fs::write(
        &xcrun,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = simctl ] && [ \"$2\" = list ]; then\n  printf '%s\\n' '{}'\nelif [ \"$1\" = simctl ] && [ \"$2\" = create ]; then\n  echo FAKE-STATUS-UDID\nfi\nexit 0\n",
            trace.display(),
            inventory,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&xcrun, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut path = std::ffi::OsString::from(&dir);
    if let Some(existing) = std::env::var_os("PATH") {
        path.push(":");
        path.push(existing);
    }
    let exe = std::env::current_exe().unwrap();
    let status = std::process::Command::new(exe)
        .args([
            "--exact",
            "status::status_device_is_deleted_when_body_panics",
            "--nocapture",
        ])
        .env(CHILD_ENV, "1")
        .env("PATH", path)
        .status()
        .unwrap();
    let log = std::fs::read_to_string(&trace).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(status.success(), "child failed: {status}\n{log}");
    assert!(
        log.lines()
            .any(|l| l.starts_with("simctl create exact3-status-panic-test")),
        "missing create in trace:\n{log}"
    );
    assert!(
        log.lines().any(|l| l == "simctl delete FAKE-STATUS-UDID"),
        "missing delete of created device ID on panic unwind:\n{log}"
    );
}

#[test]
#[ignore = "builds status fixtures and reads their transitions on an owned simulator"]
fn status_announcements_follow_accessibility_exposure() -> Result<()> {
    super::hourly::catalogue(true)?;
    let out = root()
        .join("target/status-observer")
        .join(std::process::id().to_string());
    let fixtures = status_products(&out)?;
    with_status_device(&format!("status-{}", std::process::id()), |device| {
        let id = device.id.clone();
        for (_, product) in &fixtures {
            observer::install(&id, &product.bundle)?;
        }
        let identifier = |name| {
            fixtures
                .iter()
                .find(|(fixture, _)| *fixture == name)
                .unwrap()
                .1
                .identifier
                .as_str()
        };
        let profiles = fixtures
            .iter()
            .map(|(name, product)| (*name, product.identifier.as_str(), None))
            .chain([
                (
                    "status-seed",
                    identifier("status-large"),
                    Some("status-posts-every-revision"),
                ),
                (
                    "status-hidden-seed",
                    identifier("status-small"),
                    Some("status-ignores-exposure"),
                ),
                (
                    "inert-gates-seed",
                    identifier("inert-small"),
                    Some("misses-inert-gates"),
                ),
                (
                    "inert-status-seed",
                    identifier("inert-small"),
                    Some("misses-inert-status"),
                ),
                (
                    "inert-exposure-seed",
                    identifier("inert-small"),
                    Some("omits-released-status"),
                ),
                (
                    "inert-work-seed",
                    identifier("inert-large-document"),
                    Some("visits-retained-inert-gates"),
                ),
                (
                    "inert-ancestor-seed",
                    identifier("inert-depth-64"),
                    Some("walks-inert-ancestors"),
                ),
                (
                    "inert-voiceover-seed",
                    identifier("inert-small"),
                    Some("duplicates-voiceover-status"),
                ),
                (
                    "inert-rehold-seed",
                    identifier("inert-small"),
                    Some("keeps-rehold-gates"),
                ),
                (
                    "closed-status-seed",
                    identifier("closed-status-development"),
                    Some("announces-closed-dialog-status"),
                ),
                (
                    "alert-held-seed",
                    identifier("alert-held-development"),
                    Some("alert-allows-inert-action"),
                ),
            ]);
        let mut swift = include_str!("Status.swift").to_owned();
        swift.push_str(
            "\nprivate let profiles: [(name: String, identifier: String, seed: String?)] = [\n",
        );
        for (name, identifier, seed) in profiles {
            let seed = seed.map_or_else(|| "nil".into(), |seed| format!("{seed:?}"));
            swift.push_str(&format!("    ({name:?}, {identifier:?}, {seed}),\n"));
        }
        swift.push_str("]\n");
        let log = observer::observe(&id, &out.join("observation"), &swift, "STATUS ")?;
        let checks = [alert_receipts(&log), status_receipts(&id, &log)];
        let failures: Vec<_> = checks
            .into_iter()
            .filter_map(Result::err)
            .map(|error| error.to_string())
            .collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("\n").into())
        }
    })
}

fn status_products(out: &Path) -> Result<Vec<(&'static str, Product)>> {
    use std::fs;
    let status = [
        ("status-small", 8, true),
        ("status-large", 256, true),
        ("status-release", 8, false),
    ]
    .into_iter()
    .map(|(name, retained, development)| {
        let source = format!(
            "{}      for row in range({retained}) key=row\n        box width=0 height=0\n",
            include_str!("status.contract")
        );
        (name, source, development)
    });
    let inert = [
        ("inert-small", 0, 0, true, true),
        ("inert-large-subtree", 40, 0, true, true),
        ("inert-large-document", 0, 128, true, true),
        ("inert-large-both", 40, 128, true, true),
        ("inert-release", 0, 0, true, false),
        ("inert-release-post-removed", 0, 0, true, false),
        ("inert-cold-open", 0, 0, false, false),
        ("inert-uncover-seed", 0, 0, true, true),
    ]
    .into_iter()
    .map(|(name, held, retained, starts_held, development)| {
        (
            name,
            inert_source(held, retained, starts_held, name != "inert-uncover-seed"),
            development,
        )
    });
    status
        .chain(inert)
        .chain(
            [("inert-depth-8", 8), ("inert-depth-64", 64)].map(|(name, depth)| {
                (name, inert_source_with_depth(0, 0, true, true, depth), true)
            }),
        )
        .chain(
            [
                ("alert-open-control", false, false),
                ("alert-held-development", true, true),
                ("alert-held-release", true, false),
            ]
            .map(|(name, held, development)| {
                let source = format!(
                    "component App\n  view\n    AlertFixture(held={held})\n{}",
                    include_str!("held-alert.contract")
                );
                (name, source, development)
            }),
        )
        .chain([(
            "order-development",
            include_str!("status-order.contract").to_owned(),
            true,
        )])
        .chain(
            [
                ("closed-status-development", true),
                ("closed-status-release", false),
            ]
            .map(|(name, development)| {
                (
                    name,
                    include_str!("closed-status.contract").to_owned(),
                    development,
                )
            }),
        )
        .map(|(name, source, development)| {
            let dir = out.join(name);
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let manifest = serde_json::json!({
                "app": {"id": "org.exact.status", "name": "Status"},
                "host": {"ios": {"minimumOS": "17.0"}}
            });
            fs::write(dir.join("app.json"), manifest.to_string()).map_err(|e| e.to_string())?;
            let path = dir.join("app.contract");
            fs::write(&path, source).map_err(|e| e.to_string())?;
            let options = Options {
                simulator: true,
                development,
                reference: false,
            };
            Ok((name, build::build_app_from(options, name, &path)?))
        })
        .collect()
}

fn alert_receipts(log: &str) -> Result<()> {
    let awaited: toml::Value =
        toml::from_str(include_str!("../../../awaited.toml")).map_err(|error| error.to_string())?;
    let held = if awaited
        .get("accessibility")
        .and_then(|table| table.get("held_native_alert_action_is_hidden"))
        .is_some()
    {
        "true false true false"
    } else {
        "false false true false"
    };
    let mut failures = Vec::new();
    for (name, expected) in [
        ("alert-open-control", "true true false true"),
        ("alert-held-development", held),
        ("alert-held-release", held),
        ("alert-held-seed", "true true false false"),
    ] {
        let prefix = format!("STATUS ALERT {name} ");
        let actual = log
            .lines()
            .find_map(|line| line.trim_start().strip_prefix(&prefix));
        eprintln!("{name}: exposed, enabled, presented after tap, chose: {actual:?}");
        if actual != Some(expected) {
            failures.push(format!("{name}: expected {expected}, read {actual:?}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n").into())
    }
}

fn status_receipts(device: &str, log: &str) -> Result<()> {
    let native = simctl(&[
        "spawn",
        device,
        "log",
        "show",
        "--last",
        "10m",
        "--style",
        "compact",
        "--predicate",
        "eventMessage BEGINSWITH \"Exact status \"",
    ])?;
    let mut cold_candidates = Vec::new();
    let mut failures = Vec::new();
    for name in [
        "status-small",
        "status-large",
        "status-release",
        "status-seed",
        "status-hidden-seed",
    ] {
        let prefix = format!("STATUS {name} ");
        let token = log
            .lines()
            .find_map(|line| line.trim_start().strip_prefix(&prefix))
            .and_then(|line| line.split_whitespace().next())
            .ok_or_else(|| format!("missing outside status transition result for {name}"))?;
        let marker = format!("Exact status {token} ");
        let rows: Vec<_> = native
            .lines()
            .filter_map(|line| line.split_once(&marker).map(|(_, tail)| tail))
            .collect();
        let posts = status_posts(&rows);
        let work = status_law(&rows);
        match name {
            "status-release" => {
                if let Err(error) = posts {
                    failures.push(format!("{name}: {error}"));
                }
                if rows.iter().any(|row| row.starts_with("work ")) {
                    return Err("release included development status work receipts".into());
                }
            }
            "status-seed"
                if work
                    .as_ref()
                    .is_err_and(|error| error.starts_with("candidate work"))
                    && posts
                        .as_ref()
                        .is_err_and(|error| error.starts_with("unrelated posted")) =>
            {
                eprintln!(
                    "STATUS seed refused: {}; {}",
                    work.unwrap_err(),
                    posts.unwrap_err()
                );
            }
            "status-seed" => {
                return Err(format!(
                    "every-revision seed was not refused for excess work and posts: {rows:?}"
                )
                .into());
            }
            "status-hidden-seed" => {
                work?;
                match posts {
                    Err(error)
                        if error == "hidden-mount posted [\"First status\"], expected []" =>
                    {
                        eprintln!("STATUS exposure seed refused: {error}");
                    }
                    _ => {
                        return Err(format!(
                            "exposure seed did not announce the hidden mount: {rows:?}"
                        )
                        .into());
                    }
                }
            }
            _ => {
                cold_candidates.push(work?);
                posts?;
            }
        }
        eprintln!("STATUS {name} receipts: {rows:?}");
    }
    if cold_candidates.len() != 2 || cold_candidates[1] < 8 * cold_candidates[0] {
        return Err(format!(
            "status fixtures must differ eightfold in mounted candidates: {cold_candidates:?}"
        )
        .into());
    }
    failures.extend(
        [
            inert_receipts(log, &native),
            closed_status_receipts(log, &native),
            order_receipts(log, &native),
        ]
        .into_iter()
        .filter_map(Result::err)
        .map(|error| error.to_string()),
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n").into())
    }
}

/// Two statuses whose texts change in one revision are posted in the scene's order. The
/// upper one was mounted after the lower, so its id is the greater, and its text row
/// follows the lower one's in the revision.
fn order_receipts(log: &str, native: &str) -> Result<()> {
    let token = log
        .lines()
        .find_map(|line| {
            line.trim_start()
                .strip_prefix("STATUS ORDER order-development ")
        })
        .ok_or("missing outside status order result")?
        .trim();
    let marker = format!("Exact status {token} ");
    let rows: Vec<_> = native
        .lines()
        .filter_map(|line| line.split_once(&marker).map(|(_, tail)| tail))
        .collect();
    let posted = |phase: &str| -> Vec<&str> {
        let marker = format!("phase {phase}");
        (rows.iter().skip_while(|row| **row != marker).skip(1))
            .take_while(|row| !row.starts_with("phase "))
            .filter_map(|row| row.strip_prefix("post "))
            .collect()
    };
    let (mount, change) = (posted("mount"), posted("change"));
    if mount != ["Upper first"] || change != ["Upper second", "Lower second"] {
        return Err(format!(
            "statuses are announced in the scene's order: mount {mount:?}, change {change:?}"
        )
        .into());
    }
    eprintln!("STATUS order receipts: {rows:?}");
    Ok(())
}

fn closed_status_receipts(log: &str, native: &str) -> Result<()> {
    let mut failures = Vec::new();
    for name in [
        "closed-status-development",
        "closed-status-release",
        "closed-status-seed",
    ] {
        let prefix = format!("STATUS CLOSED {name} ");
        let result = log
            .lines()
            .find_map(|line| line.trim_start().strip_prefix(&prefix))
            .ok_or_else(|| format!("missing closed dialog result for {name}"))?;
        let (token, exposed) = result
            .split_once(' ')
            .ok_or("missing closed status reading")?;
        let marker = format!("Exact status {token} ");
        let rows: Vec<_> = native
            .lines()
            .filter_map(|line| line.split_once(&marker).map(|(_, row)| row))
            .collect();
        let phases: Vec<_> = rows
            .iter()
            .filter_map(|row| row.strip_prefix("phase "))
            .collect();
        let posts: Vec<_> = rows
            .iter()
            .filter_map(|row| row.strip_prefix("post "))
            .collect();
        let expected: &[&str] = if name == "closed-status-seed" {
            &["Closed inventory ready"]
        } else {
            &[]
        };
        eprintln!("{name}: exposed {exposed}, posts {posts:?}");
        if phases != ["initial", "uncover"] || exposed != "false" || posts != expected {
            failures.push(format!(
                "{name}: closed status exposed {exposed}, posted {posts:?}"
            ));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n").into())
    }
}

fn inert_receipts(log: &str, native: &str) -> Result<()> {
    let mut failures = Vec::new();
    for (name, subtree, seed) in [
        ("inert-small", 5, ""),
        ("inert-large-subtree", 45, ""),
        ("inert-large-document", 5, ""),
        ("inert-large-both", 45, ""),
        ("inert-release", 0, ""),
        ("inert-release-post-removed", 0, "announcements"),
        ("inert-cold-open", 0, ""),
        ("inert-gates-seed", 5, "interaction"),
        ("inert-status-seed", 5, "announcements"),
        ("inert-exposure-seed", 5, "order"),
        ("inert-work-seed", 5, "work"),
        ("inert-depth-8", 70, ""),
        ("inert-depth-64", 70, ""),
        ("inert-ancestor-seed", 70, "work"),
        ("inert-voiceover-seed", 5, "voiceover"),
        ("inert-rehold-seed", 5, "mounted gates"),
    ] {
        let prefix = format!("STATUS INERT {name} ");
        let result = log
            .lines()
            .find_map(|line| line.trim_start().strip_prefix(&prefix))
            .ok_or_else(|| format!("missing outside inert result for {name}"))?;
        let fields: Vec<_> = result.split_whitespace().collect();
        let [token, cold, open, held, tap, milliseconds] = fields.as_slice() else {
            return Err(format!("invalid outside inert result: {result}").into());
        };
        let marker = format!("Exact status {token} ");
        let mut phase = "";
        let mut phases = Vec::new();
        let mut posts = Vec::new();
        let mut work = Vec::new();
        let mut gate_reads = Vec::new();
        let mut voiceover = std::collections::BTreeMap::new();
        let mut mounted = std::collections::BTreeMap::new();
        for row in native
            .lines()
            .filter_map(|line| line.split_once(&marker).map(|(_, tail)| tail))
        {
            if let Some(next) = row.strip_prefix("phase ") {
                phase = next;
                phases.push(phase);
            }
            if let Some(post) = row.strip_prefix("post ") {
                posts.push((phase, post));
            }
            if let Some(count) = row.strip_prefix("inert ") {
                work.push((phase, count));
            }
            if let Some(reads) = row.strip_prefix("gate-reads ") {
                let (direct, ancestors) = reads.split_once(' ').ok_or("missing ancestor count")?;
                let direct = direct.parse::<usize>().map_err(|error| error.to_string())?;
                let ancestors = ancestors
                    .parse::<usize>()
                    .map_err(|error| error.to_string())?;
                gate_reads.push((phase, direct, ancestors));
            }
            if let Some(order) = row.strip_prefix("voiceover ") {
                voiceover.insert(phase, voiceover_order(order)?);
            }
            if let Some(gates) = row.strip_prefix("mounted-gate ") {
                mounted.insert(phase, gates);
            }
        }
        let expected_phases: &[&str] = if name == "inert-cold-open" {
            &["initial"]
        } else {
            &["initial", "uncover", "cover", "uncover-again", "unrelated"]
        };
        if phases != expected_phases {
            return Err(
                format!("{name}: expected phases {expected_phases:?}, got {phases:?}").into(),
            );
        }
        let mut refused = Vec::new();
        if name == "inert-cold-open" {
            if *cold != "uncover,cover,status,child,open" {
                refused.push("order");
            }
        } else {
            if [*cold, *open, *held]
                != [
                    "uncover,cover,held",
                    "uncover,cover,status,child,open",
                    "uncover,cover,held",
                ]
            {
                refused.push("order");
            }
            if *tap != "held,acted" {
                refused.push("interaction");
            }
        }
        if name != "inert-gates-seed" {
            let expected = if name == "inert-cold-open" {
                vec![("initial", *cold, "1 1")]
            } else {
                vec![
                    ("initial", *cold, "0 0"),
                    ("uncover", *open, "1 1"),
                    ("cover", *held, "0 0"),
                    ("uncover-again", *open, "1 1"),
                    ("unrelated", *open, "1 1"),
                ]
            };
            if expected
                .iter()
                .any(|(phase, order, _)| voiceover.get(phase).map(String::as_str) != Some(*order))
            {
                refused.push("voiceover");
            }
            if expected
                .iter()
                .any(|(phase, _, gates)| mounted.get(phase).copied() != Some(*gates))
            {
                refused.push("mounted gates");
            }
        }
        let expected: &[(&str, &str)] = if name == "inert-cold-open" {
            &[("initial", "Inventory ready")]
        } else {
            &[
                ("uncover", "Inventory ready"),
                ("uncover-again", "Inventory ready"),
            ]
        };
        if posts != expected {
            refused.push("announcements");
        }
        let gate_law = gate_reads.iter().all(|&(phase, direct, ancestors)| {
            matches!(phase, "uncover" | "cover" | "uncover-again")
                && direct <= 2 * subtree
                && ancestors <= 1
        }) && (subtree == 0 || gate_reads.len() == 3);
        if !inert_work(&work, subtree)? || !gate_law {
            refused.push("work");
        }
        eprintln!(
            "{name}: automation {cold} / {open} / {held}; VoiceOver {voiceover:?}; mounted gates {mounted:?}; tap {tap}; posts {posts:?}; work {work:?}; gate reads {gate_reads:?}; {milliseconds} ms; refused {refused:?}"
        );
        let expected: &[&str] = match seed {
            "" => &[],
            "interaction" => &["order", "interaction"],
            _ => &[seed],
        };
        if refused != expected {
            failures.push(format!(
                "{name}: refused {refused:?}, expected {expected:?}"
            ));
        } else if name == "inert-exposure-seed" {
            use std::io::Write;
            let mut stderr = std::io::stderr();
            let _ = writeln!(stderr);
            let _ = writeln!(
                stderr,
                "seed refused: omits-released-status :: order refused"
            );
        }
    }
    let prefix = "STATUS INERT uncover seed refused:";
    if log
        .lines()
        .filter(|line| line.trim_start().starts_with(prefix))
        .count()
        != 1
    {
        failures.push("the no-op Uncover escaped the outside transition check".into());
    }
    if !failures.is_empty() {
        return Err(failures.join("\n").into());
    }
    Ok(())
}

fn inert_work(rows: &[(&str, &str)], subtree: usize) -> Result<bool> {
    if subtree == 0 {
        return Ok(rows.is_empty());
    }
    let mut counts = [0usize; 5];
    let mut attempts = [0usize; 5];
    for &(phase, count) in rows {
        let index = match phase {
            "initial" => 0,
            "uncover" => 1,
            "cover" => 2,
            "uncover-again" => 3,
            "unrelated" => 4,
            _ => return Err(format!("unexpected inert work phase {phase}").into()),
        };
        let count = count.parse::<usize>().map_err(|error| error.to_string())?;
        counts[index] += count;
        attempts[index] += 1;
    }
    // Each changed subtree is visited once on each side of the publication.
    Ok(attempts.iter().all(|&count| count > 0)
        && counts
            .into_iter()
            .zip([0, 2 * subtree, 2 * subtree, 2 * subtree, 0])
            .all(|(count, limit)| count <= limit))
}

fn voiceover_order(row: &str) -> Result<String> {
    let labels: Vec<String> = serde_json::from_str(row).map_err(|error| error.to_string())?;
    Ok(labels
        .iter()
        .filter_map(|label| match label.as_str() {
            "Uncover" => Some("uncover"),
            "Cover" => Some("cover"),
            "Inventory ready" => Some("status"),
            "Count item" => Some("child"),
            "Covered" => Some("held"),
            "Uncovered" => Some("open"),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(","))
}

fn status_posts(rows: &[&str]) -> std::result::Result<(), String> {
    let expected: [(&str, &[&str]); 9] = [
        ("initial", &[]),
        ("mount", &["First status"]),
        ("unrelated", &[]),
        ("change", &["Second status"]),
        ("remove", &[]),
        ("conceal", &[]),
        ("hidden-mount", &[]),
        ("hidden-change", &[]),
        ("reveal", &["Second status"]),
    ];
    let phases: Vec<_> = rows
        .iter()
        .filter_map(|row| row.strip_prefix("phase "))
        .collect();
    if phases != expected.map(|(phase, _)| phase) {
        return Err(format!(
            "expected status transition markers, got {phases:?}"
        ));
    }
    let mut phases = rows.split(|row| row.starts_with("phase "));
    if phases.next().is_some_and(|before| !before.is_empty()) {
        return Err("status receipts preceded the initial phase".into());
    }
    for ((phase, posts), receipts) in expected.into_iter().zip(phases) {
        let actual: Vec<_> = receipts
            .iter()
            .filter_map(|row| row.strip_prefix("post "))
            .collect();
        if actual != posts {
            return Err(format!("{phase} posted {actual:?}, expected {posts:?}"));
        }
    }
    Ok(())
}

fn status_law(rows: &[&str]) -> std::result::Result<usize, String> {
    let mut cold = None;
    let mut attempts = 0;
    let mut ordinary = [0, 0];
    let mut phase = "";
    for row in rows {
        if let Some(next) = row.strip_prefix("phase ") {
            phase = next;
        }
        let Some(work) = row.strip_prefix("work ") else {
            continue;
        };
        let dimensions: Vec<usize> = work
            .split_whitespace()
            .map(|field| field.parse::<usize>().map_err(|error| error.to_string()))
            .collect::<std::result::Result<_, _>>()?;
        let [input, before_scope, before, after_scope, after] = dimensions.as_slice() else {
            return Err(format!(
                "expected five status work counts, got {dimensions:?}"
            ));
        };
        for (visits, scope) in [(before, before_scope), (after, after_scope)] {
            if *visits > input.saturating_add(*scope) {
                return Err(format!(
                    "candidate work {visits} exceeds {input} input rows and {scope} scoped nodes"
                ));
            }
        }
        attempts += 1;
        cold.get_or_insert(*after);
        match phase {
            "unrelated" => ordinary[0] += before + after,
            "change" => ordinary[1] += before + after,
            _ => {}
        }
    }
    if attempts < 9 || cold.unwrap_or(0) == 0 {
        return Err(format!(
            "expected a cold mount and eight accepted changes, got {attempts} attempts"
        ));
    }
    if ordinary != [2, 2] {
        return Err(format!(
            "candidate work for the unrelated and text-only edits was {ordinary:?}, expected two visits each"
        ));
    }
    Ok(cold.unwrap())
}

#[test]
fn status_receipt_requires_real_posts_and_changed_candidate_work() {
    let rows = [
        "phase initial",
        "work 9 0 4 0 4",
        "phase mount",
        "work 3 0 2 0 2",
        "post First status",
        "phase unrelated",
        "work 1 0 1 0 1",
        "phase change",
        "work 1 0 1 0 1",
        "post Second status",
        "phase remove",
        "work 1 0 1 0 1",
        "phase conceal",
        "work 1 0 1 0 1",
        "phase hidden-mount",
        "work 1 0 1 0 1",
        "phase hidden-change",
        "work 1 0 1 0 1",
        "phase reveal",
        "work 1 0 1 0 1",
        "post Second status",
    ];
    status_posts(&rows).unwrap();
    let mut silent_mount = rows;
    silent_mount[4] = "work 0 0 0 0 0";
    assert_eq!(
        status_posts(&silent_mount).unwrap_err(),
        "mount posted [], expected [\"First status\"]"
    );
    status_law(&rows).unwrap();
    for work in ["work 1 0 8 0 1", "work 1 0 1 0 8"] {
        assert_eq!(
            status_law(&[&rows[..], &[work]].concat()).unwrap_err(),
            "candidate work 8 exceeds 1 input rows and 0 scoped nodes"
        );
    }
}
