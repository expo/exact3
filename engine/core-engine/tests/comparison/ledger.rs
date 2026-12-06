//! The census's admitted plans and the reference programs, each booted in both engines
//! and classed against the host ledger recorded for the selected admission catalogue.
use super::*;

include!("census.rs");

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
        let name = format!("{app}/{entry}");
        let mut run = Run::default();
        if scrolled::PLANS.contains(&name.as_str()) {
            run.rows.push(scrolled::SCROLL);
        }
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
        // The home panel's list, scrolled to its end and to an offset, with the visits of
        // two later tabs beside it: the core takes both and the current engine neither.
        let expected = match scrolled::PLANS.contains(&name.as_str()) && !cfg!(exact_native) {
            true => 2,
            false => 0,
        };
        assert_eq!(run.named(), expected, "{name}");
        runs.push((name, run));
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
        let past = run.past_unit();
        if past.is_empty() {
            let detail = run.geometry.as_deref().unwrap_or(if run.refused {
                "both hosts refused the document at boot"
            } else {
                "applied scenes agree"
            });
            writeln!(details, "{family}\t{case}\t{class}\t{detail}").unwrap();
        } else {
            for detail in past {
                writeln!(details, "{family}\t{case}\t{class}\t{detail}").unwrap();
            }
        }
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
    let mut launch_unverified = 0;
    let mut launches = String::new();
    for (family, case) in cases {
        let compiled =
            contract_difftest::compile(&case).unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let plan = Plan::decode(&compiled.encode()).unwrap();
        if !exact_core_link::admit(&plan).unwrap().missing.is_empty() || !plan.fetches.is_empty() {
            oracle_refused += 1;
            continue;
        }
        *admitted.entry(family.clone()).or_default() += 1;
        if case.prerendered {
            launch_unverified += 1;
            writeln!(
                launches,
                "{family}\t{}\tunverified\tlaunch.prerendered",
                case.name
            )
            .unwrap();
            continue;
        }
        let run = program(&plan, &case);
        totals[run.class()] += 1;
        note(&family, &case.name, run);
    }
    assert_eq!(
        admitted, expected,
        "account for every admitted case counted by the semantics ledger"
    );
    let mut hello_totals = [0; 4];
    hello_totals[hello_class] = 1;
    let row = |name: &str, counts: [usize; 4], unverified, key_refused| {
        let [equal, geometry, other, refused] = counts;
        format!("{name}\t{equal}\t{geometry}\t{other}\t{unverified}\t{refused}\t{key_refused}\n")
    };
    let header = "script\tequal\tunit\tdiffers\tunverified\tjoint_refusal\tkey_refusal\n";
    let key_refused = plan_census()
        .lines()
        .filter(|line| line.starts_with("plan\t"))
        .filter(|line| line.split('\t').nth(3) != Some("0"))
        .count();
    let rows = row("hello", hello_totals, 0, 0)
        + &row("oracle", totals, launch_unverified, oracle_refused)
        + &row("plans", census_totals, 0, key_refused);
    (format!("{header}{rows}{details}{launches}"), totals)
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
    // Typography rows add each text's first-line baseline to what the hosts compare, and
    // where it is a case's first difference within the unit the case's line names it. The
    // image catalogue is recorded with those rows; the native one has a ledger for each.
    let typography = cfg!(exact_typography) && exact_core_plan::CATALOGUE == "-native";
    if let Some(path) = std::env::var_os("EXACT_CORE_HOST_LEDGER_OUTPUT") {
        let name = if typography {
            "ledger-typography.tsv".to_owned()
        } else {
            format!("ledger{}.tsv", exact_core_plan::CATALOGUE)
        };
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
    let native = if typography {
        include_str!("../ledger-typography.tsv")
    } else {
        include_str!("../ledger-native.tsv")
    };
    let expected = catalogue(
        include_str!("../ledger.tsv"),
        native,
        include_str!("../ledger-fields.tsv"),
        include_str!("../ledger-images.tsv"),
    );
    check_ledger(&actual, expected).unwrap();
    // A program of several measured texts may sum their units. One program differs
    // otherwise and is held by name: both engines refuse its document at boot for one
    // reason, and word the refusal's detail and repair apart. Two plans differ by a named
    // difference, at each of their list's two scrolls.
    let differing = actual
        .lines()
        .filter(|l| l.split('\t').nth(2) == Some("differs"));
    let other: Vec<_> = differing
        .filter(|l| !l.ends_with(coordinate::SUMMED))
        .map(|l| l.split('\t').nth(1).unwrap())
        .collect();
    let mut held = Vec::new();
    if !cfg!(exact_native) {
        held.extend(scrolled::PLANS.iter().flat_map(|plan| [*plan; 2]));
    }
    held.push("corpus/edge/boot-refused-with-source.contract: boot refused");
    assert_eq!(other, held, "reference programs differ between hosts");
    let _ = counts;
}
