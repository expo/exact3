use super::{error, growth_error, rows, Rows};
use std::collections::{BTreeMap, BTreeSet};

pub struct Revision {
    rows: Rows,
    pub checked_ceilings: BTreeMap<String, usize>,
    pub failures: Vec<String>,
}

impl Revision {
    /// The longest declared prefix owns each file, including exception rows.
    pub fn source_owner(&self, file: &str) -> Option<&str> {
        let path = owner(&self.rows, file)?;
        self.checked_ceilings.contains_key(path).then_some(path)
    }
}

fn parent(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(parent, _)| parent)
}

fn owner<'a>(rows: &'a Rows, path: &str) -> Option<&'a str> {
    std::iter::successors(Some(path), |path| parent(path))
        .find_map(|prefix| rows.get_key_value(prefix).map(|(path, _)| path.as_str()))
}

/// Check a revision's table changes and select the ceilings to compare with source.
pub fn revision_transition(before: &str, after: &str, message: &str) -> Result<Revision, String> {
    revision_transition_retiring(before, after, message, &BTreeSet::new())
}

/// Check table changes while permitting removal of rows whose directories were fully retired.
pub fn revision_transition_retiring(
    before: &str,
    after: &str,
    message: &str,
    retired: &BTreeSet<&str>,
) -> Result<Revision, String> {
    let old = rows(before)?;
    let new = rows(after)?;
    let has_reason = message.lines().any(|line| {
        line.strip_prefix("Ceiling-Reason:")
            .is_some_and(|reason| !reason.trim().is_empty())
    });
    let mut failures = Vec::new();
    let mut absorbed = BTreeMap::<_, u128>::new();
    let mut divided = BTreeMap::<_, u128>::new();
    let mut checked_ceilings = BTreeMap::new();

    for (path, previous) in &old {
        if new
            .get(path)
            .is_some_and(|row| row.total.is_some() || previous.total.is_none())
        {
            continue;
        }
        let covering = parent(path)
            .and_then(|path| owner(&new, path))
            .filter(|&path| previous.total.is_none() || new[path].total.is_some());
        if let Some(covering) = covering {
            *absorbed.entry(covering).or_default() += previous.total.unwrap_or(0) as u128;
        } else if retired.contains(path.as_str()) {
            continue;
        } else {
            let ceiling = if previous.total.is_some() {
                " with a ceiling"
            } else {
                ""
            };
            failures.push(error(
                path,
                &format!("retain the row or name a covering parent{ceiling}"),
            ));
        }
    }

    for (path, row) in &new {
        let Some(limit) = row.total else { continue };
        let previous = old.get(path);
        let prior_limit = previous.and_then(|row| row.total);
        if let Some(previous) = previous.filter(|row| row.total.is_some()) {
            if matches!((&previous.growth, &row.growth), (Some(entries), None) if !entries.is_empty())
            {
                if limit < prior_limit.unwrap() || !has_reason {
                    failures.push(error(path, "retain grow or fold at least its effective ceiling and give a Ceiling-Reason in the commit message"));
                }
            } else if row.growth.is_some() && row.growth != previous.growth {
                if !previous.retains_growth(row) {
                    failures.push(growth_error(path));
                }
            } else if limit > prior_limit.unwrap() && !has_reason {
                failures.push(error(
                    path,
                    "give a Ceiling-Reason in the commit message for the increase",
                ));
            }
        } else {
            if row.growth.is_some() {
                failures.push(error(
                    path,
                    "give the new row a single ceiling without grow",
                ));
            }
            if let Some(covering) = parent(path).and_then(|path| owner(&old, path)) {
                if old[covering].total.is_some() {
                    *divided.entry(covering).or_default() += limit as u128;
                }
            }
        }
        if prior_limit.is_none_or(|old| limit < old) || absorbed.contains_key(path.as_str()) {
            checked_ceilings.insert(path.clone(), limit);
        }
    }

    for (path, children) in absorbed {
        let minimum = children + old.get(path).and_then(|row| row.total).unwrap_or(0) as u128;
        if new[path]
            .total
            .is_some_and(|limit| (limit as u128) < minimum)
        {
            failures.push(error(
                path,
                &format!("raise the ceiling to at least the combined ceiling {minimum}"),
            ));
        }
    }
    for (path, children) in divided {
        let covering = owner(&new, path);
        let remaining = covering.and_then(|path| new[path].total).unwrap_or(0) as u128;
        let previous = old[path].total.unwrap() as u128;
        let total = remaining + children;
        if total > previous && !has_reason {
            failures.push(error(path, &format!("the split leaves {total} lines of allowance from {previous}; transfer the child ceilings or give a Ceiling-Reason for the increase")));
        }
    }
    Ok(Revision {
        rows: new,
        checked_ceilings,
        failures,
    })
}
