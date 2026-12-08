use super::{schedule::publisher_dependencies, Command, STORAGE_NAME};
use crate::units::{Platform, Unit, Units};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Deserialize, Serialize)]
pub struct Subset {
    pub units: Vec<String>,
    pub flags: Vec<String>,
}

impl Subset {
    pub(super) fn record_stem(&self, revision: &str) -> String {
        let digest = crate::tree::digest(self.units.iter().map(|unit| unit.as_bytes()));
        format!("{revision}-{}", &digest[..16])
    }
}

/// The rows a run takes: the hourly loop's, the daily tier's, or both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    #[default]
    Hourly,
    Daily,
    All,
}

impl Tier {
    pub const EVERY: [Self; 3] = [Self::Hourly, Self::Daily, Self::All];

    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "hourly" => Ok(Self::Hourly),
            "daily" => Ok(Self::Daily),
            "all" => Ok(Self::All),
            _ => Err(format!("--tier takes hourly, daily or all, not {text:?}")),
        }
    }

    /// Whether this tier runs a unit; the workspace commands belong to the hourly tier.
    pub(crate) fn runs(self, unit: Option<&Unit>) -> bool {
        let daily = unit.is_some_and(|u| u.daily);
        match self {
            Self::Hourly => !daily,
            Self::Daily => daily,
            Self::All => true,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Hourly => "hourly",
            Self::Daily => "daily",
            Self::All => "all",
        }
    }

    pub(super) fn records(self) -> &'static str {
        match self {
            Self::Hourly => STORAGE_NAME,
            Self::Daily => "daily",
            Self::All => "all-tiers",
        }
    }
}

pub(crate) struct Selection {
    pub commands: Vec<Command>,
    pub subset: Option<Subset>,
    pub tier: Tier,
    full_count: usize,
}

impl Selection {
    #[cfg(test)]
    pub(crate) fn full(commands: Vec<Command>) -> Self {
        Self::tiered(commands, Tier::Hourly)
    }

    pub(crate) fn tiered(commands: Vec<Command>, tier: Tier) -> Self {
        Self { full_count: commands.len(), commands, subset: None, tier }
    }

    pub(super) fn label(&self) -> String {
        match self.subset {
            Some(_) => format!(
                "{} subset ({} of {} commands)",
                self.tier.name(),
                self.commands.len(),
                self.full_count
            ),
            None => self.tier.name().into(),
        }
    }

    /// A tier's full record never replaces another tier's record of the same revision.
    pub(super) fn record_directory(&self) -> String {
        match &self.subset {
            Some(_) => format!("{}-subset", self.tier.records()),
            None => self.tier.records().into(),
        }
    }

    pub(crate) fn select(
        mut self,
        units: &Units,
        platform: Platform,
        only: &[String],
    ) -> Result<Self, String> {
        if only.is_empty() {
            return Ok(self);
        }

        let rows: BTreeMap<_, _> = units.units.iter().map(|u| (u.id.as_str(), u)).collect();
        let positions: BTreeMap<_, _> = self
            .commands
            .iter()
            .enumerate()
            .flat_map(|(i, c)| c.units.iter().map(move |id| (id.as_str(), i)))
            .collect();
        let host = platform_name(platform);
        let mut selected = BTreeSet::new();
        let mut errors = BTreeSet::new();
        for id in only.iter().flat_map(|ids| ids.split(',')) {
            let refusal = match rows.get(id) {
                None => "unknown unit".into(),
                Some(unit) if unit.gate() && unit.workspaces.shell_prepare.is_none() => {
                    "blocking unit (use scripts/gate)".into()
                }
                Some(unit) if !self.tier.runs(Some(unit)) => {
                    let tier = if unit.daily { "daily" } else { "hourly" };
                    format!("{tier} unit (use --tier {tier} or --tier all)")
                }
                Some(unit) if !positions.contains_key(id) => {
                    format!("assigned to {}", platform_name(unit.hourly_host()))
                }
                Some(_) => {
                    selected.insert(id);
                    continue;
                }
            };
            errors.insert(format!("{id}: {refusal}"));
        }
        if !errors.is_empty() {
            let errors = errors.into_iter().collect::<Vec<_>>().join(", ");
            return Err(format!("hourly subset on {host} cannot select {errors}. Choose hourly units assigned to this host."));
        }

        let after = publisher_dependencies(self.commands.iter().map(|command| {
            // Grouping requires the same publisher and reader declarations on every unit.
            command.units.first().map(|id| rows[id.as_str()])
        }));
        let keep = closure(&after, selected.iter().map(|id| positions[id]), || {});
        let tier = (self.tier != Tier::Hourly).then(|| ["--tier".into(), self.tier.name().into()]);
        let flags = only
            .iter()
            .flat_map(|ids| ["--only".into(), ids.clone()])
            .chain(tier.into_iter().flatten())
            .collect();
        self.subset =
            Some(Subset { units: selected.into_iter().map(str::to_owned).collect(), flags });
        self.commands = self
            .commands
            .into_iter()
            .zip(keep)
            .filter_map(|(command, keep)| keep.then_some(command))
            .collect();
        Ok(self)
    }
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Linux => "linux",
        Platform::Macos => "macos",
    }
}

fn closure(
    after: &[Vec<usize>],
    selected: impl Iterator<Item = usize>,
    mut visit: impl FnMut(),
) -> Vec<bool> {
    let mut keep = vec![false; after.len()];
    let mut pending = Vec::new();
    for i in selected {
        visit();
        if !std::mem::replace(&mut keep[i], true) {
            pending.push(i);
        }
    }
    while let Some(i) = pending.pop() {
        visit();
        for &publisher in &after[i] {
            visit();
            if !std::mem::replace(&mut keep[publisher], true) {
                pending.push(publisher);
            }
        }
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::closure;
    use std::time::Instant;

    #[test]
    fn closure_visits_only_requests_kept_commands_and_their_edges() {
        // After its command index is initialized, the walk may visit S starting
        // indices, K kept commands and E publisher links from those commands.
        const BOUND: usize = 2 + 2 + 1;
        for size in [4, 32] {
            let mut after = vec![vec![]; size];
            after[0].push(1);
            let run = |seed: bool| {
                let start = Instant::now();
                let mut visits = 0;
                let mut visit = || visits += 1;
                if seed {
                    for row in &after {
                        std::hint::black_box(row);
                        visit();
                    }
                }
                let keep = closure(&after, [0, 0].into_iter(), visit);
                assert_eq!(&keep[..2], &[true, true]);
                assert!(keep[2..].iter().all(|&kept| !kept));
                println!("{size} commands, {visits} visits in {:?}", start.elapsed());
                visits <= BOUND
            };
            assert!(run(false));
            assert!(!run(true), "accepted an extra scan over the full host list");
        }
    }
}
