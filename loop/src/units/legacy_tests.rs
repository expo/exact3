//! The exhaustive selection and pricing walk, kept as an independent oracle.
use super::{BudgetDistribution, Selection, Unit, Units, EVERY_PATH_MS};
use crate::{receipt::partial, under};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Walk<'a>(pub(super) &'a Units);

impl<'a> Walk<'a> {
    fn owner(&self, path: &str) -> Option<&'a str> {
        self.0
            .packages
            .iter()
            .filter(|(_, p)| {
                self.0.work.path_checks(1);
                under(path, &p.directory)
            })
            .max_by_key(|(_, p)| p.directory.len())
            .map(|(name, _)| name.as_str())
    }

    fn dependencies(&self, package: &'a str) -> BTreeSet<&'a str> {
        self.0.work.closures(1);
        let mut seen = BTreeSet::new();
        let mut remaining = vec![package];
        while let Some(name) = remaining.pop() {
            for edge in self.0.packages.get(name).into_iter().flat_map(|p| &p.dependencies) {
                self.0.work.dependency_edges(1);
                if seen.insert(edge.as_str()) {
                    remaining.push(edge);
                }
            }
        }
        seen
    }

    fn reads(&self, unit: &Unit, path: &str) -> bool {
        if super::file_unit(path).is_some() {
            return unit.reads_unit_file(path);
        }
        if crate::hourly::timings::is_data(path) {
            return unit.paths.iter().any(|input| input == path);
        }
        let mut packages: BTreeSet<_> = unit.package_names().collect();
        if unit.block_on_dependency_change {
            for name in unit.package_names() {
                packages.extend(self.dependencies(name));
            }
        }
        unit.paths
            .iter()
            .chain(
                packages
                    .iter()
                    .filter(|_| !unit.gate())
                    .flat_map(|p| self.0.inputs.get(*p).into_iter().flatten()),
            )
            .any(|prefix| {
                self.0.work.path_checks(1);
                if prefix == "." {
                    !matches!(path, "pieces.toml" | "owners.toml")
                } else {
                    under(path, prefix)
                }
            })
            || unit.source.as_deref() == Some(path)
            || self.owner(path).is_some_and(|name| packages.contains(name))
    }

    fn declared(&self, path: &str) -> bool {
        crate::hourly::timings::is_data(path)
            || partial(path)
            || super::file_unit(path).is_some()
            || matches!(path, "pieces.toml" | "owners.toml")
            || self.owner(path).is_some_and(|name| {
                self.0.units.iter().any(|u| u.package_names().any(|n| n == name))
            })
            || self.0.units.iter().any(|u| {
                u.source.as_deref() == Some(path)
                    || u.paths.iter().any(|p| p != "." && under(path, p))
            })
    }

    pub(super) fn select(
        &self,
        paths: &BTreeSet<String>,
        controls: Option<&BTreeMap<String, Vec<bool>>>,
    ) -> Selection {
        let widened = paths
            .iter()
            .find(|path| {
                super::control(path)
                    && controls
                        .and_then(|m| m.get(*path))
                        .is_none_or(|rows| *path == "Cargo.lock" && rows.iter().all(|read| *read))
            })
            .map(|path| format!("{path} is a workspace control file"))
            .or_else(|| {
                paths.iter().find(|path| !self.declared(path)).map(|path| {
                    format!("{path} is in no unit's paths and is not prose; declare its reader")
                })
            });
        let owners: Vec<_> = paths
            .iter()
            .filter(|path| !crate::hourly::timings::is_data(path))
            .filter_map(|path| self.owner(path))
            .collect();
        let mut selection = Selection { gate: Vec::new(), hourly: Vec::new(), widened };
        for (i, unit) in self.0.units.iter().enumerate() {
            let hit = paths.iter().any(|p| match controls.and_then(|m| m.get(p)) {
                Some(rows) => rows[i],
                None => self.reads(unit, p),
            });
            if hit && !unit.gate() {
                selection.hourly.push((i, "declared gate = false".into()));
            } else if unit.gate() && (hit || selection.widened.is_some()) {
                selection.gate.push(i);
            } else if let Some(owner) = unit.package_names().find_map(|name| {
                let dependencies = self.dependencies(name);
                owners.iter().find(|owner| dependencies.contains(*owner)).copied()
            }) {
                selection.hourly.push((
                    i,
                    format!("depends on changed package {owner}; it does not block on that"),
                ));
            }
        }
        selection
    }

    pub(super) fn paths(&self) -> BTreeSet<&'a str> {
        self.0
            .packages
            .values()
            .map(|p| p.directory.as_str())
            .chain(self.0.units.iter().flat_map(|u| u.paths.iter().map(String::as_str)))
            .collect()
    }

    pub(super) fn rows(&self) -> Vec<(Vec<usize>, String)> {
        self.paths()
            .into_iter()
            .filter(|p| {
                !matches!(*p, "." | "pieces.toml" | "owners.toml")
                    && !partial(p)
                    && !super::control(p)
                    && self.declared(p)
            })
            .map(|path| {
                let selected = self
                    .0
                    .units
                    .iter()
                    .enumerate()
                    .filter_map(|(i, unit)| {
                        self.0.work.steps(1);
                        (unit.gate() && self.reads(unit, path)).then_some(i)
                    })
                    .collect();
                (selected, path.into())
            })
            .collect()
    }

    pub(super) fn price(&self, selected: &[usize]) -> u64 {
        selected
            .iter()
            .map(|&i| {
                let unit = &self.0.units[i];
                ((&unit.prepare, &unit.check), unit.measured_ms.or(unit.budget_ms).unwrap())
            })
            .collect::<BTreeMap<_, _>>()
            .values()
            .sum()
    }

    fn copied(&self, file: &str, location: &str) -> Vec<usize> {
        self.0
            .units
            .iter()
            .enumerate()
            .filter_map(|(i, unit)| {
                let reads = unit.whole_tables
                    || self.0.copy_rows[file].iter().any(|(at, row)| {
                        (location == at
                            || at.is_empty()
                            || location.strip_prefix(at).is_some_and(|tail| tail.starts_with('.')))
                            && row.get("check").and_then(toml::Value::as_str) == Some(&unit.check)
                            && row.get("package").and_then(toml::Value::as_str)
                                == unit.package.as_deref()
                            && row.get("prepare").and_then(toml::Value::as_str)
                                == unit.prepare.as_deref()
                    });
                (unit.gate() && reads).then_some(i)
            })
            .collect()
    }

    pub(super) fn report(&self) -> (BudgetDistribution, Vec<String>) {
        let mut errors = Vec::new();
        let mut commands = BTreeMap::new();
        for unit in self.0.units.iter().filter(|u| u.gate()) {
            let price = (unit.measured_ms, unit.budget_ms);
            if commands.insert((&unit.prepare, &unit.check), price).is_some_and(|old| old != price)
            {
                errors.push(format!(
                    "{}: identical commands need identical measured_ms and budget_ms",
                    unit.id
                ));
            }
        }
        let rows = self.rows();
        let everywhere = rows
            .iter()
            .map(|(indices, _)| indices.iter().copied().collect::<BTreeSet<_>>())
            .reduce(|a, b| &a & &b)
            .unwrap_or_default();
        for &i in &everywhere {
            let unit = &self.0.units[i];
            if let Some(ms) = unit.measured_ms.filter(|&ms| ms > EVERY_PATH_MS) {
                errors.push(format!("{} {:?}: every path selects it and it measures {ms} ms, over {EVERY_PATH_MS} ms; declare it gate = false and its blocking subset as its own row", unit.id, unit.check));
            }
        }

        let mut cases = Vec::new();
        let margin = self.0.selection_margin_ms;
        for (selected, path) in rows {
            let (mut own, mut common) = (0, selected);
            if let Some(e) = self
                .0
                .exception
                .as_ref()
                .filter(|_| path == "loop" || crate::hourly::timings::is_data(&path))
            {
                let (local, wide): (Vec<_>, Vec<_>) =
                    common.into_iter().partition(|i| !everywhere.contains(i));
                common = wide;
                own = self.price(&local);
                if own > e.bound_ms() {
                    errors.push(e.exceeded(&path, own));
                }
            }
            let sum = self.price(&common);
            if sum > margin {
                let checks: Vec<_> = common.iter().map(|&i| &self.0.units[i].check).collect();
                errors.push(format!("{path}: blocking measurements sum to {sum} ms; ceiling 30000 ms; margin {margin} ms; units: {checks:?}; move dependent checks hourly or split the blocking subset"));
            }
            cases.push((path, sum + own));
        }
        for unit in &self.0.units {
            if let Some(file) = unit.source.as_ref().filter(|_| unit.id.starts_with("copied/")) {
                let sum = self.price(&self.copied(file, &unit.id[file.len() + 1..]));
                if sum > margin {
                    errors.push(format!("{}: copied declaration selects {sum} measured ms; ceiling 30000 ms; margin {margin} ms; split its blocking subset", unit.id));
                }
                cases.push((unit.id.clone(), sum));
            }
        }
        cases.sort_by_key(|(p, sum)| (Reverse(*sum), p.clone()));
        let count = cases.len();
        let median_ms = cases
            .get(count / 2)
            .map_or(0.0, |(_, hi)| (hi + cases[(count - 1) / 2].1) as f64 / 2.0);
        let wide_ms = commands.values().map(|(m, b)| m.or(*b).unwrap()).sum();
        cases.truncate(5);
        (BudgetDistribution { largest: cases, median_ms, count, wide_ms }, errors)
    }
}
