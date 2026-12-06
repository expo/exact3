//! Price single-path changes by sweeping prefix and package-owner ranges.
use super::{control, copy_signature, BudgetDistribution, Command, Units, EVERY_PATH_MS};
use crate::receipt::partial;
use crate::work::count_selection;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

pub(crate) type PricedPath = (String, u64, Vec<usize>);

#[derive(Default)]
struct Prefix<'a> {
    children: BTreeMap<&'a str, Self>,
    name: Option<&'a str>,
    declared: bool,
    owner: Option<&'a str>,
}

impl<'a> Prefix<'a> {
    fn at(&mut self, path: &'a str) -> &mut Self {
        let mut node = self;
        if !path.is_empty() {
            for component in path.split('/') {
                node = node.children.entry(component).or_default();
            }
        }
        node.name = Some(path);
        node
    }

    fn ranges(&self, units: &Units, owner: Option<&'a str>, declared: bool, paths: &mut Paths<'a>) {
        let start = paths.names.len();
        let owner = self.owner.or(owner);
        let declared = declared || self.declared;
        count_selection!(units.work.steps(1));
        if let Some(name) = self.name.filter(|name| {
            ![".", "owners.toml", "pieces.toml"].contains(name)
                && !control(name)
                && !partial(name)
                && (declared || owner.is_some_and(|p| units.inputs.contains_key(p)))
        }) {
            paths.names.push(name);
            if let Some(owner) = owner {
                let spans = paths.owners.entry(owner).or_default();
                if let Some(span) = spans.last_mut().filter(|span| span.end == start) {
                    span.end += 1;
                } else {
                    spans.push(start..start + 1);
                }
            }
        }
        for child in self.children.values() {
            child.ranges(units, owner, declared, paths);
        }
        if let Some(name) = self.name {
            paths.prefixes.insert(name, start..paths.names.len());
        }
    }
}

#[derive(Default)]
struct Paths<'a> {
    names: Vec<&'a str>,
    prefixes: HashMap<&'a str, Range<usize>>,
    owners: HashMap<&'a str, Vec<Range<usize>>>,
}

type Event = (usize, bool);
struct Cases<'a> {
    names: Vec<&'a str>,
    events: Vec<Vec<Event>>,
}

impl Cases<'_> {
    fn add(&mut self, span: &Range<usize>, index: usize) {
        if !span.is_empty() {
            self.events[span.start].push((index, true));
            self.events[span.end].push((index, false));
        }
    }
}

// A unit may read a path through several rules. Its command is charged once,
// even when several selected units run it. The last row supplies the price
// for inconsistent declarations, which the budget report refuses separately.
struct Active<'a> {
    units: &'a Units,
    rows: BTreeMap<usize, (usize, usize)>,
    commands: HashMap<Command<'a>, BTreeSet<usize>>,
    coverage: Vec<usize>,
    sum: u64,
}

impl<'a> Active<'a> {
    fn new(units: &'a Units) -> Self {
        count_selection!(units.work.steps(units.units.len() as u64));
        Self {
            units,
            rows: BTreeMap::new(),
            commands: HashMap::new(),
            coverage: vec![0; units.units.len()],
            sum: 0,
        }
    }

    fn apply(&mut self, position: usize, (index, entering): Event) {
        count_selection!(self.units.work.steps(1));
        if entering {
            let (_, depth) = self.rows.entry(index).or_insert((position, 0));
            *depth += 1;
            if *depth > 1 {
                return;
            }
        } else {
            let (start, depth) = self.rows.get_mut(&index).unwrap();
            *depth -= 1;
            if *depth > 0 {
                return;
            }
            self.coverage[index] += position - *start;
            self.rows.remove(&index);
        }
        let members = self.commands.entry(self.units.units[index].command()).or_default();
        let cost =
            |members: &BTreeSet<usize>| members.last().map_or(0, |&i| self.units.units[i].price());
        self.sum -= cost(members);
        if entering {
            members.insert(index);
        } else {
            members.remove(&index);
        }
        self.sum += cost(members);
    }
}

impl Units {
    fn path_cases(&self) -> Cases<'_> {
        count_selection!(self.work.projection_builds(1));
        let mut prefixes = Prefix::default();
        for (name, package) in &self.packages {
            count_selection!(self.work.path_checks(package.directory.split('/').count() as u64));
            prefixes.at(&package.directory).owner = Some(name);
        }
        let mut named = BTreeSet::new();
        for unit in &self.units {
            for path in unit.paths.iter().filter(|p| p.as_str() != ".") {
                count_selection!(self.work.path_checks(path.split('/').count() as u64));
                if crate::hourly::timings::is_data(path) {
                    named.insert(path.as_str());
                } else {
                    prefixes.at(path).declared = true;
                }
            }
        }
        let mut paths = Paths::default();
        prefixes.ranges(self, None, false, &mut paths);
        let all = 0..paths.names.len();
        // Keep named files outside the ranges for directories and package ownership.
        for path in named {
            let at = paths.names.len();
            paths.prefixes.insert(path, at..at + 1);
            paths.names.push(path);
        }
        let mut cases =
            Cases { names: Vec::new(), events: vec![Vec::new(); paths.names.len() + 1] };
        for (i, unit) in self.units.iter().enumerate().filter(|(_, u)| u.gate()) {
            count_selection!(self.work.steps(1));
            let workspace = unit.paths.iter().any(|path| path == ".");
            for path in &unit.paths {
                count_selection!(self.work.path_checks(1));
                match path.as_str() {
                    "." => cases.add(&all, i),
                    path if !workspace || crate::hourly::timings::is_data(path) => {
                        cases.add(&paths.prefixes[path], i);
                    }
                    _ => {}
                }
            }
            if workspace {
                continue;
            }
            for package in self.selection_packages(unit) {
                for span in paths.owners.get(package).into_iter().flatten() {
                    count_selection!(self.work.steps(1));
                    cases.add(span, i);
                }
            }
        }
        cases.names = paths.names;
        cases
    }

    fn copy_costs(&self, mut visit: impl FnMut(&str, u64)) {
        let mut readers = HashMap::<_, Vec<_>>::new();
        let mut active = Active::new(self);
        for (i, unit) in self.units.iter().enumerate().filter(|(_, u)| u.gate()) {
            count_selection!(self.work.steps(1));
            if unit.whole_tables {
                active.apply(0, (i, true));
            } else {
                readers.entry(unit.copy_signature()).or_default().push(i);
            }
        }
        let mut declarations = HashMap::<_, Vec<_>>::new();
        for (file, rows) in &self.copy_rows {
            for (at, row) in rows {
                count_selection!(self.work.steps(1));
                if let Some(readers) = readers.get(&copy_signature(row)) {
                    declarations.entry((file.as_str(), at.as_str())).or_default().push(readers);
                }
            }
        }
        for unit in self.units.iter().filter(|u| u.id.starts_with("copied/")) {
            let file = unit.source.as_deref().unwrap();
            let at = &unit.id[file.len() + 1..];
            let ancestors = std::iter::once(at).chain(
                at.match_indices('.').map(|(i, _)| &at[..i]).chain((!at.is_empty()).then_some("")),
            );
            let selected = ancestors.flat_map(|ancestor| {
                count_selection!(self.work.steps(1));
                declarations
                    .get(&(file, ancestor))
                    .into_iter()
                    .flatten()
                    .flat_map(|rows| rows.iter())
            });
            for &i in selected.clone() {
                active.apply(0, (i, true));
            }
            visit(&unit.id, active.sum);
            for &i in selected {
                active.apply(0, (i, false));
            }
        }
    }

    pub(crate) fn budget_report(&self) -> (BudgetDistribution, Vec<String>) {
        self.budget_report_for(None)
    }

    pub(crate) fn budget_report_for(
        &self,
        mut rows: Option<&mut Vec<PricedPath>>,
    ) -> (BudgetDistribution, Vec<String>) {
        let mut commands = HashMap::new();
        let mut errors = Vec::new();
        for u in self.units.iter().filter(|u| u.gate()) {
            count_selection!(self.work.steps(1));
            if commands
                .insert(u.command(), (u.measured_ms, u.budget_ms))
                .is_some_and(|b| b != (u.measured_ms, u.budget_ms))
            {
                errors.push(format!(
                    "{}: identical commands need identical measured_ms and budget_ms",
                    u.id
                ));
            }
        }
        let paths = self.path_cases();
        let count = paths.names.len();
        let mut cases = Vec::new();
        let mut path_errors = Vec::new();
        let mut record = |path: &str, sum: u64, units: &mut dyn Iterator<Item = usize>| {
            if sum > self.selection_margin_ms {
                let checks: Vec<_> = units.map(|i| &self.units[i].check).collect();
                count_selection!(self.work.steps(checks.len() as u64));
                path_errors.push((path.to_string(), format!("{path}: blocking measurements sum to {sum} ms; ceiling 30000 ms; margin {} ms; units: {checks:?}; move dependent checks hourly or split the blocking subset", self.selection_margin_ms)));
            }
            cases.push((path.to_string(), sum));
        };
        let mut active = Active::new(self);
        for (position, events) in paths.events.into_iter().enumerate() {
            for event in events {
                active.apply(position, event);
            }
            let Some(&path) = paths.names.get(position) else { break };
            count_selection!(self.work.steps(1));
            if let Some(rows) = rows.as_deref_mut() {
                count_selection!(self.work.steps(active.rows.len() as u64));
                rows.push((path.into(), active.sum, active.rows.keys().copied().collect()));
            }
            record(path, active.sum, &mut active.rows.keys().copied());
        }
        let everywhere = |i: usize| count != 0 && active.coverage[i] == count;
        for (i, u) in self.units.iter().enumerate() {
            count_selection!(self.work.steps(1));
            if let Some(ms) = u.measured_ms.filter(|&ms| everywhere(i) && ms > EVERY_PATH_MS) {
                errors.push(format!("{} {:?}: every path selects it and it measures {ms} ms, over {EVERY_PATH_MS} ms; declare it gate = false and its blocking subset as its own row", u.id, u.check));
            }
        }
        path_errors.sort_by(|a, b| a.0.cmp(&b.0));
        errors.extend(path_errors.into_iter().map(|(_, error)| error));
        self.copy_costs(|name, sum| {
            if sum > self.selection_margin_ms {
                errors.push(format!("{name}: copied declaration selects {sum} measured ms; ceiling 30000 ms; margin {} ms; split its blocking subset", self.selection_margin_ms));
            }
            cases.push((name.into(), sum));
        });
        count_selection!(self.work.steps(cases.len() as u64));
        let count = cases.len();
        let median_ms = if count == 0 {
            0.0
        } else {
            let (higher, (_, hi), _) =
                cases.select_nth_unstable_by_key(count / 2, |(_, ms)| Reverse(*ms));
            let lo =
                if count % 2 == 0 { higher.iter().map(|(_, ms)| *ms).min().unwrap() } else { *hi };
            (*hi + lo) as f64 / 2.0
        };
        let order =
            |a: &(String, u64), b: &(String, u64)| (Reverse(a.1), &a.0).cmp(&(Reverse(b.1), &b.0));
        if count > 5 {
            cases.select_nth_unstable_by(5, order);
            cases.truncate(5);
        }
        cases.sort_by(order);
        let wide_ms = commands.values().map(|(m, b)| m.or(*b).unwrap()).sum();
        (BudgetDistribution { largest: cases, median_ms, count, wide_ms }, errors)
    }
}
