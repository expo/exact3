use super::*;
use exact_plan::{Code, Opcode, Stdlib};
use std::{collections::BTreeSet, path::Path};

fn hello() -> Plan {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap()
}

#[test]
fn seeded_opcode_claim_is_refused_by_translation() {
    let mut p = hello();
    let start = p.code.len();
    p.code
        .to_mut()
        .extend([Opcode::Sub as u8, Opcode::Return as u8]);
    p.bindings.to_mut()[0].expr = Code {
        offset: start as u32,
        len: 2,
    };
    let plan = Plan::decode(&p.encode()).unwrap();
    let report = admit(&plan).unwrap();
    assert_eq!(report.missing, Counts::from([("opcode.Sub".into(), 1)]));
    let claimed = |key: &str| {
        if key == "opcode.Sub" {
            Some(Lower::Literal)
        } else {
            support::lookup(key)
        }
    };
    assert!(inspect(
        &plan,
        claimed,
        &mut code::Scan::default(),
        Links {
            styles: None,
            regions: None,
            ..DYNAMIC
        }
    )
    .unwrap()
    .missing
    .is_empty());
    let reason = translate::with_support(
        &plan,
        Constraints::new(640, 640),
        claimed,
        &mut code::Scan::default(),
        DYNAMIC,
    )
    .unwrap_err();
    assert_eq!(reason, "translation lacks opcode.Sub");
    println!("{reason}");
}

#[test]
fn schema_entries_have_one_disposition_and_no_stale_positive_rows() {
    let format: serde_json::Value =
        serde_json::from_str(include_str!("../../../plan/tables/format.json")).unwrap();
    let p = hello();
    let mut keys = BTreeSet::new();
    for (kind, group) in [
        ("opcode", "opcodes"),
        ("stdlib", "stdlib"),
        ("table", "tables"),
        ("header", "header"),
    ] {
        for row in format[group].as_array().unwrap() {
            assert!(keys.insert(format!("{kind}.{}", row["name"].as_str().unwrap())));
        }
    }
    for (kind, schema) in [
        ("node", catalog::NODES),
        ("style", catalog::STYLES),
        ("prop", catalog::PROPS),
    ] {
        for &(id, name) in schema {
            assert!(keys.insert(ordinal(kind, schema, id)));
            assert_eq!(catalog::name(schema, id), Some(name));
        }
    }
    keys.extend(["pool.code", "pool.strings", "pool.data"].map(String::from));
    for op in Opcode::ALL {
        assert!(keys.contains(&format!("opcode.{op:?}")));
    }
    for f in Stdlib::ALL {
        assert!(keys.contains(&format!("stdlib.{}", f.name())));
    }
    let sections = catalog::section_counts(&p);
    let known: BTreeSet<_> = keys
        .iter()
        .map(String::as_str)
        .filter(|key| key.starts_with("table.") || key.starts_with("pool."))
        .collect();
    assert_eq!(
        sections
            .iter()
            .map(|(key, _)| *key)
            .collect::<BTreeSet<_>>(),
        known
    );
    // The corpus independently inventories active field values and derived constructs.
    keys.extend(
        include_str!("../tests/census.tsv")
            .lines()
            .filter_map(|line| {
                let mut columns = line.split('\t');
                (columns.next()? == "used").then(|| columns.next().unwrap().to_owned())
            })
            .filter(|key| support::SUPPORT.iter().any(|(name, _)| *name == key)),
    );
    let source = include_str!("../tests/fixtures/declared-source.contract");
    let plan = contract::compile(source).unwrap();
    let plan = Plan::decode(&plan.encode()).unwrap();
    let fixture = Links {
        fetches: Some(exact_core_fetch::FETCHES),
        ..DYNAMIC
    }
    .admit(&plan)
    .unwrap();
    assert!(fixture.missing.is_empty(), "{:?}", fixture.missing);
    for key in ["fetches.document", "mutations.mode.parallel"] {
        assert_eq!(fixture.used.get(key), Some(&1), "{key}");
        keys.insert(key.into());
    }
    let mut classified = Admission::default();
    for k in &keys {
        classified.count(k.clone(), 1, support::lookup(&k).is_some());
    }
    let mut positive = BTreeSet::new();
    for &(key, _) in support::SUPPORT {
        assert!(keys.contains(key), "stale support declaration {key}");
        assert!(
            positive.insert(key.to_owned()),
            "duplicate support declaration {key}"
        );
    }
    positive.extend(
        Opcode::ALL
            .into_iter()
            .filter(|op| exact_core_eval::handler(*op).is_some())
            .map(|op| format!("opcode.{op:?}")),
    );
    positive.insert("opcode.Call".into());
    positive.extend(
        Stdlib::ALL
            .into_iter()
            .filter(|f| exact_core_eval::calls::handler(*f).is_some())
            .map(|f| format!("stdlib.{}", f.name())),
    );
    assert_eq!(classified.used.len(), keys.len());
    assert_eq!(
        classified.missing.keys().cloned().collect::<BTreeSet<_>>(),
        keys.difference(&positive).cloned().collect()
    );
}

#[test]
fn census_and_lowering_counts_charge_each_reference_to_a_shared_body() {
    let mut p = hello();
    let one = p.bindings.get(0).unwrap();
    for n in [8, 64] {
        p.bindings.to_mut().resize(n, one);
        p.nodes.to_mut()[0].bindings.len = n as u32;
        // For I instructions across referenced bodies and B in mapped binding
        // rows, the census and literal check decode I+B after Plan::validate.
        // Translation adds the N instructions attached to emitted nodes.
        let mut scan = code::Scan::default();
        let start = std::time::Instant::now();
        let usage = inspect(&p, support::lookup, &mut scan, DYNAMIC)
            .unwrap()
            .used;
        assert_eq!(usage["opcode.Str"] + usage["opcode.Return"], 2 * n);
        let within_admission = |scan: &code::Scan| scan.instructions <= 4 * n;
        assert!(within_admission(&scan));
        assert_eq!(scan.instructions, 4 * n);
        println!(
            "{n} shared bindings, {} census and literal decodes after validation, {:?}",
            scan.instructions,
            start.elapsed()
        );
        p.each_code(&mut |c| scan.walk(p.code(c), |_| {}));
        assert!(
            !within_admission(&scan),
            "a second census of every body exceeds I+B"
        );
        let mut scan = code::Scan::default();
        let start = std::time::Instant::now();
        translate::with_support(
            &p,
            Constraints::new(640, 640),
            support::lookup,
            &mut scan,
            DYNAMIC,
        )
        .unwrap();
        assert_eq!(scan.instructions, 6 * n);
        println!(
            "{n} shared bindings, {} census and lowering decodes after validation, {:?}",
            scan.instructions,
            start.elapsed()
        );
    }
}

#[test]
fn schema_mismatch_and_out_of_catalog_ordinals_are_named() {
    let mut p = hello();
    p.nodes.to_mut()[0].node_type = 255;
    p.bindings.to_mut()[0].id = u16::MAX;
    let gaps = admit(&p).unwrap().missing;
    assert_eq!(gaps.get("node.unknown-255"), Some(&1));
    assert_eq!(gaps.get("prop.unknown-65535"), Some(&1));
    p.kernel_schema_digest ^= 1;
    assert!(admit(&p).unwrap_err().contains("kernel schema digest"));
}

#[test]
fn shared_text_uses_one_wire_constant() {
    let mut plan = hello();
    let text = "a".repeat(32 * 1024);
    let binding = plan.bindings.get(0).unwrap();
    let code = plan.code(binding.expr);
    let string = u32::from_le_bytes(code[1..5].try_into().unwrap()) as usize;
    plan.strings.set(string, text.clone());
    let node = plan.nodes.get(0).unwrap();
    for n in [8, 128] {
        let mut candidate = plan.clone();
        let nodes = candidate.nodes.to_mut();
        nodes.resize(n, node);
        for (order, node) in nodes.iter_mut().enumerate() {
            node.order = order as u32;
        }
        let candidate = Plan::decode(&candidate.encode()).unwrap();
        let start = std::time::Instant::now();
        let bytes = translate(&candidate, Constraints::new(640, 640), DYNAMIC).unwrap();
        let pool = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(pool, text.len() + 5, "one constant for {n} references");
        assert_eq!(
            u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
            10 * n as u32
        );
        println!(
            "{n} text references, {pool} pool bytes, {n} constant loads, {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn request_and_timer_features_follow_active_plan_fields() {
    let source = r#"shape Result
  value: string

source get() as shape Result
  url "https://requests.example/read"

component App
  state tick = 0
  resource result = get() as shape Result
  action advance
    tick = tick + 1
  task beat mount
    every(1000, advance)
  view
    text result.value
"#;
    let inspect = |source: &str| {
        let plan = contract::compile(source).unwrap();
        admit(&Plan::decode(&plan.encode()).unwrap()).unwrap().used
    };
    let plain = inspect(source);
    let request = source.replace(
        "read\"\n",
        "read\"\n  method \"POST\"\n  header \"X-Client\" \"page\"\n  body json\n  pointer \"/value\"\n",
    );
    let active =
        inspect(&request.replace("task beat mount\n", "task beat when tick < 2 key=tick\n"));
    for feature in [
        "fetches.method",
        "fetches.headers",
        "fetches.body",
        "fetches.pointer",
        "timers.gate",
        "timers.key",
    ] {
        assert_eq!(plain.get(feature), None, "plain {feature}");
        assert_eq!(active.get(feature), Some(&1), "active {feature}");
    }
}

#[test]
fn decimal_percent_parses_exact_basis_points_and_admits() {
    let source = "component App\n  view\n    view width=\"0.29%\"\n";
    let inspect = |source: &str| {
        let plan = contract::compile(source).unwrap();
        admit(&Plan::decode(&plan.encode()).unwrap())
            .unwrap()
            .missing
    };
    for value in ["0.29%", ".2900%", "29e-2%", "21474836.47%"] {
        let missing = inspect(&source.replace("0.29%", value));
        assert!(missing.is_empty(), "{value}: {missing:?}");
    }
    for value in ["0.291%", "21474836.48%"] {
        assert!(
            inspect(&source.replace("0.29%", value)).contains_key("value.style.width"),
            "{value}"
        );
    }
}

#[test]
fn each_schema_property_reaches_its_wire_disposition() {
    use exact_core::scene_delta::columns::Kind;
    let mut p = hello();
    let check = |plan: &Plan, id, name: &str, lookup: fn(&str) -> Option<Lower>| {
        let key = format!("prop.{name}");
        let report = inspect(plan, lookup, &mut code::Scan::default(), DYNAMIC).unwrap();
        assert_eq!(plan.bindings.get(0).unwrap().id, id);
        report.used.get(&key) == Some(&1)
            && report.missing.contains_key(&key)
                == (support::lookup(&key).is_none() && support::carried(id).is_none())
    };
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json")).unwrap();
    let (mut carried, mut refused) = (0, vec![]);
    for row in schema["props"].as_array().unwrap() {
        let id = u16::try_from(row["id"].as_u64().unwrap()).unwrap();
        let name = row["name"].as_str().unwrap();
        p.bindings.to_mut()[0].id = id;
        let wire = Plan::decode(&p.encode()).unwrap();
        assert!(check(&wire, id, name, support::lookup), "{name}");
        // A carried property is a column of its own ordinal and of the schema's kind.
        match crate::rule_of(&wire.bindings.get(0).unwrap(), Some(&crate::COLUMNS)) {
            Some(Lower::Column(column, kind)) => {
                let named = match kind {
                    Kind::Str => "str",
                    Kind::Bool => "bool",
                    Kind::Int => "int",
                    Kind::Float => "float",
                };
                assert_eq!(
                    (column, named),
                    (id, row["kind"].as_str().unwrap()),
                    "{name}"
                );
                assert_eq!(crate::carried_kind(id), Some(kind), "{name}");
                carried += 1;
            }
            Some(_) => assert_eq!(crate::carried_kind(id), None, "{name}"),
            None => refused.push(name),
        }
        if name == "accessibilityRole" {
            assert!(!check(&wire, id, name, |key| {
                if key == "prop.accessibilityRole" {
                    None
                } else {
                    support::lookup(key)
                }
            }));
        }
    }
    // Every refused property is named with its reason in the awaited record, by its own
    // row or in a row for its group; a property that joins the schema is carried unless a
    // row of the admission table refuses it.
    let awaited = include_str!("../tests/awaited.tsv");
    for name in &refused {
        let (key, word) = (format!("prop.{name}\t"), format!("`{name}`"));
        let stated = (awaited.lines().filter(|l| l.starts_with("prop.")))
            .any(|l| l.starts_with(&key) || l.contains(&word));
        assert!(stated, "{name} is refused for no stated reason");
    }
    assert_eq!(
        carried + refused.len() + 16,
        306 - usize::from(catalog::IMAGE_NODES)
    );
}
