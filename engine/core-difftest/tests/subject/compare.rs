//! Equality needs every line the reference prints, its refusal reasons included.
//! A reason the core does not state in the reference's terms, an event it cannot
//! take or a launch fact it cannot receive leaves the case unverified, never equal.
use super::observe::{Gap, Observation};
use std::fmt;

#[derive(Debug, PartialEq)]
pub enum Disposition {
    Equal,
    Differ(String),
    Unverified(String),
    Refused(String),
}

impl fmt::Display for Disposition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Equal => write!(f, "equal"),
            Self::Differ(why) => write!(f, "differ\t{why}"),
            Self::Unverified(why) => write!(f, "unverified\t{why}"),
            Self::Refused(key) => write!(f, "refused\t{key}"),
        }
    }
}

impl Disposition {
    pub fn column(&self) -> usize {
        match self {
            Self::Equal => 0,
            Self::Differ(_) => 1,
            Self::Unverified(_) => 2,
            Self::Refused(_) => 3,
        }
    }
}

/// The reference's lines for the first `steps` steps.
fn prefix(reference: &[String], steps: usize) -> Vec<&str> {
    let mut seen = 0;
    reference
        .iter()
        .flat_map(|s| s.lines())
        .take_while(|line| {
            seen += usize::from(line.starts_with("== "));
            seen <= steps
        })
        .collect()
}

/// The first unequal line, and the first reason the core did not state in the
/// reference's terms.
pub fn walk(subject: &[String], reference: &[&str]) -> (Option<String>, Option<String>) {
    let mut unstated = None;
    let mut actual = subject.iter().map(String::as_str);
    let mut expected = reference.iter().copied();
    for line in 1.. {
        let (a, b) = (actual.next(), expected.next());
        match (a, b) {
            (None, None) => break,
            (Some(cause), Some(reason)) if cause.starts_with("#! ") && reason.starts_with("# ") => {
                unstated.get_or_insert_with(|| {
                    format!(
                        "refusal-reason: core `{}`, reference `{}`",
                        &cause[3..],
                        &reason[2..]
                    )
                });
            }
            (a, b) if a == b => {}
            (a, b) => {
                return (
                    Some(format!("line {line}: core {a:?}, reference {b:?}")),
                    unstated,
                )
            }
        }
    }
    (None, unstated)
}

/// Equal needs every compared line, the reference's reasons included, and the
/// case's authored expectations to hold against the core.
pub fn compare(
    observation: &Observation,
    reference: &[String],
    expectations: impl FnOnce() -> Result<(), String>,
) -> Disposition {
    let steps = observation.gap.as_ref().map_or(usize::MAX, |(n, _)| *n);
    let reference = prefix(reference, steps);
    let (difference, unstated) = walk(&observation.lines, &reference);
    if let Some(difference) = difference {
        return Disposition::Differ(difference);
    }
    if let Some((_, Gap::Publication(e))) = &observation.gap {
        if !e.contains("unambiguous") {
            return Disposition::Differ(format!("publication: {e}"));
        }
    }
    if let Some((_, gap)) = &observation.gap {
        return Disposition::Unverified(match gap {
            Gap::Delivery(event) => {
                format!("delivery: the session has no entry point for `{event}`")
            }
            Gap::Launch => "launch: the hostless boot takes no wall time, place or share".into(),
            Gap::Publication(e) => format!("publication: {e}"),
        });
    }
    if let Some(unstated) = unstated {
        return Disposition::Unverified(unstated);
    }
    match expectations() {
        Ok(()) => Disposition::Equal,
        Err(e) => Disposition::Differ(format!(
            "authored expectation: {}",
            e.lines().next().unwrap_or("")
        )),
    }
}
