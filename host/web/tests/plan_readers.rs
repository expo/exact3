//! The generated decoder and the copied route reader read the same emitted plans. An app
//! with an origin collection, which the ordinary compile refuses for want of the
//! collection port, is read as the plan its ported envelope carries.

use exact_plan::{builder::PlanBuilder, Plan, TypeKind};
use std::{
    fs,
    io::Write,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn app_sources(dir: &Path, sources: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            if matches!(
                entry.file_name().to_str(),
                Some("assets" | "dist" | "target" | "node_modules")
            ) {
                continue;
            }
            let dir = entry.path();
            let source = dir.join("app.contract");
            if dir.join("app.json").is_file() && source.is_file() {
                sources.push(source);
            }
            app_sources(&dir, sources);
        }
    }
}

fn copied_reads(root: &Path, plans: &[(String, Vec<u8>)], accept: bool) -> bool {
    let mut child = Command::new("bun")
        .arg("host/web/tests/plan-readers.mjs")
        .arg(if accept { "accept" } else { "refuse" })
        .args(plans.iter().map(|(name, _)| name))
        .current_dir(root)
        .stdin(Stdio::piped())
        .spawn()
        .expect("start Bun for the copied plan reader");
    let mut input = child.stdin.take().unwrap();
    for (_, bytes) in plans {
        input
            .write_all(&u32::try_from(bytes.len()).unwrap().to_le_bytes())
            .unwrap();
        input.write_all(bytes).unwrap();
    }
    drop(input);
    child
        .wait()
        .expect("wait for the copied plan reader")
        .success()
}

#[test]
#[ignore = "the plan-readers gate unit runs this cross-runtime app census"]
fn every_public_app_plan_decodes_in_both_readers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = Vec::new();
    app_sources(&root.join("apps"), &mut sources);
    sources.sort();
    assert!(sources.len() >= 65, "retain the public app census");

    let (mut rust, mut ported) = (0, 0);
    let mut plans = Vec::new();
    let mut failures = Vec::new();
    for source in &sources {
        let name = source.strip_prefix(&root).unwrap().display();
        let bytes = match contract::compile_path_all(source, false) {
            Ok((plan, _)) => plan.encode(),
            // An app with an origin collection: the plan its envelope carries.
            Err(errors) if errors.len() == 1 && errors[0].id == "lower-collection-port" => {
                match contract::compile_path_ported(source) {
                    Ok(contract::PortCompiled::Collection(app)) => {
                        ported += 1;
                        app.plan.plan().encode()
                    }
                    other => {
                        let other = other.map(|_| "an ordinary plan");
                        failures.push(format!("{name}: the ported compile gives {other:?}"));
                        continue;
                    }
                }
            }
            Err(errors) => {
                failures.extend(
                    errors
                        .iter()
                        .map(|error| format!("{name}: compiler: {error}")),
                );
                continue;
            }
        };
        match Plan::decode(&bytes) {
            Ok(_) => rust += 1,
            Err(error) => failures.push(format!("{name}: generated decoder: {error}")),
        }
        plans.push((name.to_string(), bytes));
    }
    println!(
        "{} public apps: {} emitted plans ({ported} from a ported envelope), {rust} decoded in Rust",
        sources.len(),
        plans.len()
    );
    if !copied_reads(&root, &plans, true) {
        failures.push("the copied reader refused an emitted plan (see Bun output)".into());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "the plan-readers gate unit tests Format-7 directory and mask framing"]
fn both_readers_check_extended_plan_framing() {
    use exact_plan::{bytes::Writer, table_id, FORMAT_DIGEST, MAGIC};

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let raw_v7 = |header_mask: u8,
                  header_payload: &[u8],
                  pool_mask: u8,
                  pool_payload: &[u8],
                  table_count: u8,
                  dir: &[u32],
                  payload: &[u8]| {
        let mut w = Writer::default();
        w.bytes(MAGIC);
        w.u32(exact_plan::FORMAT_VERSION);
        w.u64(FORMAT_DIGEST);
        w.u64(0);
        w.string("");
        w.u8(header_mask);
        w.bytes(header_payload);
        w.u8(pool_mask);
        w.bytes(pool_payload);
        w.u8(table_count);
        for &entry in dir {
            w.u32(entry);
        }
        w.bytes(payload);
        w.into_vec()
    };

    let mut builder = PlanBuilder::new(1, 1);
    let number = builder.primitive(TypeKind::Number);
    let mut base_trailing = builder.plan().encode();
    base_trailing.push(0);

    builder.list_with_maximum(number, NonZeroU32::new(2));
    let mut invalid = vec![
        ("trailing byte after final table".into(), base_trailing),
        (
            "zero-row directory entry".into(),
            raw_v7(0, &[], 0, &[], 1, &[u32::from(table_id::TYPES) << 24], &[]),
        ),
        (
            "descending directory table_id".into(),
            raw_v7(
                0,
                &[],
                0,
                &[],
                2,
                &[
                    (u32::from(table_id::FIELDS) << 24) | 1,
                    (u32::from(table_id::TYPES) << 24) | 1,
                ],
                &[],
            ),
        ),
        (
            "reserved header_mask bit".into(),
            raw_v7(0x80, &[], 0, &[], 0, &[], &[]),
        ),
        (
            "set opt header bit with default u32::MAX".into(),
            raw_v7(1, &u32::MAX.to_le_bytes(), 0, &[], 0, &[], &[]),
        ),
        (
            "reserved pool_mask bit".into(),
            raw_v7(0, &[], 0x08, &[], 0, &[], &[]),
        ),
        (
            "set pool_mask bit with zero length".into(),
            raw_v7(0, &[], 0x02, &0u32.to_le_bytes(), 0, &[], &[]),
        ),
    ];
    let components = contract::compile(
        "component App\n  view\n    column\n      Badge(label=\"a\")\n      Badge(label=\"b\")\ncomponent Badge\n  props\n    label: string\n  view\n    text label\n",
    )
    .unwrap();
    assert_eq!(components.component_defs.len(), 1);
    assert_eq!(components.component_uses.len(), 2);
    assert!(components.list_maxima.is_empty());
    let component_bytes = components.encode();
    let mut missing_use_tail = component_bytes.clone();
    missing_use_tail.pop();
    invalid.push(("component use row is truncated".into(), missing_use_tail));
    let mut defs_only = components.clone();
    let view = exact_plan::PlanView::new(&defs_only);
    let node_sites: Vec<_> = (0..defs_only.nodes.len())
        .map(|i| {
            let id = exact_plan::NodesId(i as u32);
            exact_plan::SitePlacement {
                parent: view.node_parent(id),
                arm: view.node_arm(id),
                order: view.node_order(id),
            }
        })
        .collect();
    let region_sites: Vec<_> = (0..defs_only.regions.len())
        .map(|i| {
            let id = exact_plan::RegionsId(i as u32);
            (
                exact_plan::SitePlacement {
                    parent: view.region_parent(id),
                    arm: view.region_arm(id),
                    order: view.region_order(id),
                },
                view.region_arms(id).to_vec(),
            )
        })
        .collect();
    defs_only.component_uses.clear();
    defs_only.view = exact_plan::Rows::from(exact_plan::build_view_from_upward(
        &node_sites,
        &region_sites,
        &[],
    ));
    let defs_bytes = defs_only.encode();
    let mut with_maxima = PlanBuilder::from_plan(components);
    let number = with_maxima.primitive(TypeKind::Number);
    with_maxima.list_with_maximum(number, NonZeroU32::new(2));
    let with_maxima = with_maxima.finish().unwrap().encode();

    let copied_invalid = copied_reads(&root, &invalid, false);
    let accepted: Vec<_> = invalid
        .iter()
        .filter(|(_, bytes)| Plan::decode(bytes).is_ok())
        .map(|(name, _)| name)
        .collect();
    builder.query_param("q");
    let valid = [
        (
            "extended includes a query row".into(),
            builder.finish().unwrap().encode(),
        ),
        ("component plan without list maxima".into(), component_bytes),
        ("component plan with definitions alone".into(), defs_bytes),
        ("component plan with list maxima".into(), with_maxima),
    ];
    let refused: Vec<_> = valid
        .iter()
        .filter_map(|(name, bytes)| Plan::decode(bytes).err().map(|error| (name, error)))
        .collect();
    let copied_valid = copied_reads(&root, &valid, true);
    assert!(
        copied_valid && copied_invalid && accepted.is_empty() && refused.is_empty(),
        "generated decoder accepted {accepted:?} and refused {refused:?}"
    );
}
