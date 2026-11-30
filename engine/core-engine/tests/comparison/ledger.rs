//! The census's admitted plans and the reference programs, each booted in both engines
//! and classed against the host ledger recorded for the selected admission catalogue.
use super::*;

/// The recorded file of the selected catalogue: default, native, native with field
/// events, or image nodes.
fn catalogue(
    default: &'static str,
    native: &'static str,
    fields: &'static str,
    images: &'static str,
) -> &'static str {
    match exact_core_plan::CATALOGUE {
        "" => default,
        "-native" => native,
        "-fields" => fields,
        "-images" => images,
        other => panic!("record a census and a ledger for the catalogue {other:?}"),
    }
}

pub(super) fn compile_entry(apps: &Path, app: &str, entry: &str) -> Plan {
    let dir = apps.join(app);
    if entry == "app" || entry.ends_with(".contract") {
        let path = dir.join(if entry == "app" {
            "app.contract"
        } else {
            entry
        });
        Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap()
    } else {
        let manifest = contract::Manifest::read(&dir).unwrap();
        let entries = contract::snapshot::compile_entries(&dir, &manifest).unwrap();
        let plan = &entries.get(entry).unwrap().plan;
        if plan.snapshot_entry.is_empty() {
            Plan::decode(&plan.encode()).unwrap()
        } else {
            Plan::decode_snapshot(&plan.encode(), entry).unwrap()
        }
    }
}

pub(super) fn plan_census() -> &'static str {
    catalogue(
        include_str!("../../../core-plan/tests/census.tsv"),
        include_str!("../../../core-plan/tests/census-native.tsv"),
        include_str!("../../../core-plan/tests/census-fields.tsv"),
        include_str!("../../../core-plan/tests/census-images.tsv"),
    )
}

pub(super) fn census_plans() -> Vec<(String, Run)> {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut runs = Vec::new();
    let catalogue = plan_census();
    for row in catalogue.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        if fields.first() != Some(&"plan") || fields[3] != "0" {
            continue;
        }
        let (app, entry) = (fields[1], fields[2]);
        let plan = compile_entry(&apps, app, entry);
        let (mut core, mut interim) = pair(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        let scrolls = |snapshot: &Snapshot, ids: &scene::Identities| {
            snapshot
                .tables()
                .items
                .into_iter()
                .filter(|item| item.node.flags & exact_scene::flag::SCROLLS != 0)
                .map(|item| (ids.get(item.node.node), item.node.node))
                .collect::<BTreeMap<_, _>>()
        };
        let reference = scrolls(&interim.scene, &interim.identities);
        for (normalized, node) in scrolls(&core.scene, &core.identities) {
            if let Some(&other) = reference.get(&normalized) {
                compare_scroll(
                    &mut run,
                    &format!("scroll {normalized}"),
                    node,
                    other,
                    &mut core,
                    &mut interim,
                );
            }
        }
        assert!(
            !core.scene.tables().items.is_empty(),
            "{app}/{entry} must publish"
        );
        assert!(run.other.is_none(), "{app}/{entry}: {:?}", run.other);
        runs.push((format!("{app}/{entry}"), run));
    }
    assert!(runs.len() > 1);
    runs
}

fn ledger() -> (String, [usize; 4]) {
    let oracle = include_str!("../../../core-difftest/tests/programs.tsv");
    let expected: BTreeMap<_, _> = oracle
        .lines()
        .skip(1)
        .take_while(|line| !line.starts_with("case\t"))
        .filter_map(|line| {
            let [family, equal, unit, diff, unverified, _] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let admitted = equal.parse::<usize>().unwrap()
                + unit.parse::<usize>().unwrap()
                + diff.parse::<usize>().unwrap()
                + unverified.parse::<usize>().unwrap();
            (admitted != 0).then_some((family.to_owned(), admitted))
        })
        .collect();
    assert!(
        !expected.is_empty(),
        "the oracle ledger must require admitted cases"
    );

    let (_project, cases) = oracle::oracle_programs();
    let mut admitted = BTreeMap::<String, usize>::new();
    let mut totals = [0; 4];
    let mut details = String::new();
    let mut note = |family: &str, case: &str, run: Run| {
        let class = ["equal", "unit", "differs", "refused"][run.class()];
        let detail = match (run.other.or(run.summed), run.geometry) {
            (Some(other), _) if run.differences > 1 => {
                format!("{other} (and {} more)", run.differences - 1)
            }
            (Some(detail), _) | (None, Some(detail)) => detail,
            (None, None) if run.refused => "both hosts refused the document at boot".into(),
            (None, None) => "applied scenes agree".into(),
        };
        writeln!(details, "{family}\t{case}\t{class}\t{detail}").unwrap();
    };
    let h = hello();
    let hello_class = h.class();
    note("hello", "hello", h);
    let mut census_totals = [0; 4];
    for (name, run) in census_plans() {
        census_totals[run.class()] += 1;
        note("plan", &name, run);
    }
    let mut oracle_refused = 0;
    for (family, case) in cases {
        let compiled =
            contract_difftest::compile(&case).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let plan = Plan::decode(&compiled.encode()).unwrap();
        if !exact_core_link::admit(&plan).unwrap().missing.is_empty() || !plan.fetches.is_empty() {
            oracle_refused += 1;
            continue;
        }
        *admitted.entry(family.clone()).or_default() += 1;
        let run = program(&plan, &case);
        totals[run.class()] += 1;
        note(&family, &case.name, run);
    }
    assert_eq!(
        admitted, expected,
        "run every family and admitted case counted by the semantics ledger"
    );
    let mut hello_totals = [0; 4];
    hello_totals[hello_class] = 1;
    let row = |name: &str, counts: [usize; 4], key_refused: usize| {
        let [equal, geometry, other, refused] = counts;
        format!("{name}\t{equal}\t{geometry}\t{other}\t{refused}\t{key_refused}\n")
    };
    let header = "script\tequal\tunit\tdiffers\tjoint_refusal\tkey_refusal\n";
    let key_refused = plan_census()
        .lines()
        .filter(|line| line.starts_with("plan\t"))
        .filter(|line| line.split('\t').nth(3) != Some("0"))
        .count();
    let rows = row("hello", hello_totals, 0)
        + &row("oracle", totals, oracle_refused)
        + &row("plans", census_totals, key_refused);
    (format!("{header}{rows}{details}"), totals)
}

pub(super) fn check_ledger(actual: &str, expected: &str) -> Result<(), String> {
    let mut actual = actual.lines();
    let mut expected = expected.lines();
    for index in 1.. {
        let (a, e) = (actual.next(), expected.next());
        if a != e {
            return Err(format!(
                "ledger line {index}: observed {a:?}, recorded {e:?}"
            ));
        }
        if a.is_none() {
            return Ok(());
        }
    }
    unreachable!()
}

#[test]
fn host_comparison_matches_its_ledger() {
    let (actual, counts) = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(ledger)
        .unwrap()
        .join()
        .unwrap();
    if let Some(path) = std::env::var_os("EXACT_CORE_HOST_LEDGER_OUTPUT") {
        let name = format!("ledger{}.tsv", exact_core_plan::CATALOGUE);
        let stored = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(name);
        assert_ne!(
            Path::new(&path).canonicalize().ok(),
            stored.canonicalize().ok()
        );
        std::fs::write(path, &actual).unwrap();
    }
    println!("applied scenes {counts:?}");
    let expected = catalogue(
        include_str!("../ledger.tsv"),
        include_str!("../ledger-native.tsv"),
        include_str!("../ledger-fields.tsv"),
        include_str!("../ledger-images.tsv"),
    );
    check_ledger(&actual, expected).unwrap();
    // A program of several measured texts may sum their units, and differs by nothing
    // else.
    let differing = actual
        .lines()
        .filter(|l| l.split('\t').nth(2) == Some("differs"));
    let other: Vec<_> = differing
        .filter(|l| !l.ends_with(coordinate::SUMMED))
        .collect();
    assert!(
        other.is_empty(),
        "reference programs differ between hosts: {other:?}"
    );
    let _ = counts;
}
