use crate::units::{Platform, Unit, Units};
use std::collections::{BTreeMap, BTreeSet};

#[derive(serde::Deserialize)]
struct Former {
    id: String,
    #[serde(flatten)]
    unit: Unit,
}

fn census<'a>(units: &Units, baseline: &'a [Former]) -> (usize, Vec<&'a str>) {
    let by_name: BTreeMap<_, _> = units.units.iter().map(|row| (row.id.as_str(), row)).collect();
    let mut by_command = BTreeMap::<_, Vec<_>>::new();
    for row in &units.units {
        by_command.entry(row.copy_signature()).or_default().push(row);
    }
    let scheduled: BTreeMap<_, _> = [Platform::Macos, Platform::Linux]
        .into_iter()
        .flat_map(|host| {
            crate::hourly::commands_for(units, host.clone()).into_iter().flat_map(move |job| {
                job.units.into_iter().map({
                    let host = host.clone();
                    move |id| (id, (host.clone(), job.command.clone()))
                })
            })
        })
        .collect();
    let mut demoted = 0;
    let mut missing = Vec::new();
    for old in baseline {
        let row = by_name
            .get(old.id.as_str())
            .copied()
            .filter(|row| row.copy_signature() == old.unit.copy_signature())
            .or_else(|| {
                old.id
                    .starts_with("default:")
                    .then(|| {
                        by_command
                            .get(&old.unit.copy_signature())
                            .and_then(|rows| rows.first().copied())
                    })
                    .flatten()
            });
        if row.is_some_and(|row| row.gate()) {
            continue;
        }
        let retained = row.is_some_and(|row| {
            row.build_prepare == old.unit.build_prepare
                && row.tool_build == old.unit.tool_build
                && row.requires == old.unit.requires
                && row.unavailable_exit == old.unit.unavailable_exit
                && row.awaited == old.unit.awaited
                && row.prebuilt == old.unit.prebuilt
                && row.publishes == old.unit.publishes
                && row.hourly_host() == old.unit.hourly_host()
                && scheduled.get(&row.id) == Some(&(row.hourly_host(), crate::gate::text(row)))
        });
        if retained {
            demoted += 1;
        } else {
            missing.push(old.id.as_str());
        }
    }
    (demoted, missing)
}

#[test]
fn census_accounts_for_every_baseline_blocker() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut units = Units::load(root, None).unwrap();
    let baseline: Vec<Former> =
        serde_json::from_str(include_str!("fixtures/blocking-baseline.json")).unwrap();
    assert_eq!(baseline.iter().map(|old| &old.id).collect::<BTreeSet<_>>().len(), baseline.len());

    let (demoted, missing) = census(&units, &baseline);
    let current = units.units.iter().filter(|row| row.gate()).count();
    println!("blocking before={} after={current} demoted={demoted}", baseline.len());
    assert!(missing.is_empty(), "baseline commands omitted or changed: {missing:?}");
    // The fixture is every row that blocked before the cut; 60 of them now run hourly.
    assert_eq!((baseline.len(), demoted), (266, 60), "baseline or demotion count changed");

    let copied = "copied/kernel.toml";
    let mut table: toml::Value =
        toml::from_str(&std::fs::read_to_string(root.join(copied)).unwrap()).unwrap();
    let former_check = table["copy"][2].as_table_mut().unwrap().remove("check").unwrap();
    let mut declarations = Vec::new();
    crate::units::visit("", &table, &mut declarations);
    let at = "copy[2]";
    assert!(!declarations.iter().any(|(location, _)| location == at));
    let copied_row = format!("{copied}#{at}");
    let index = units.units.iter().position(|u| u.id == copied_row).unwrap();
    let removed = units.units.remove(index);
    assert_eq!(former_check.as_str(), Some(removed.check.as_str()));
    assert_eq!(census(&units, &baseline).1, [copied_row.as_str()]);
    units.units.insert(index, removed);

    let index = units.units.iter().position(|u| u.id == "apple-origin-package-tests").unwrap();
    let removed = units.units.remove(index);
    assert_eq!(census(&units, &baseline).1, ["default:exact-apple-origin"]);
    units.units.insert(index, removed);

    let index = units.units.iter().position(|u| u.id == "agent-mcp").unwrap();
    let removed = units.units.remove(index);
    assert_eq!(census(&units, &baseline).1, ["agent-mcp"]);
    units.units.insert(index, removed);

    let id = "collection-first-sync";
    let index = units.units.iter().position(|row| row.id == id).unwrap();
    units.units[index].platform = Some(Platform::Linux);
    assert_eq!(census(&units, &baseline).1, [id], "changed hourly host");
    units.units[index].platform = Some(Platform::Macos);
    units.units[index].requires.push("false".into());
    assert_eq!(census(&units, &baseline).1, [id], "permanently absent prerequisite");
}
