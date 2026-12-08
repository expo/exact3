//! Canonical save-adoption classification shared by `exact-game-session` and
//! `exact-game-playtest` (`LLP 1183.009` O10, `LLP 1229` D4 Slice 1, `P11`).

use super::*;
use crate::data::LoadReport;

/// Why a candidate build refused to adopt a held save directly (`LLP 1183.009` O10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdoptRefusal {
    pub reason: String,
    pub saved_identity: Option<Identity>,
    pub identity_changed: bool,
}

impl fmt::Display for AdoptRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

/// Canonical `LLP 1183.009` O10 outcome of adopting a held save in a candidate build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdoptOutcome {
    /// Save identity and schema description match the candidate with zero migration changes.
    Continued,
    /// Save loaded under a declared continuation or schema evolution with `LoadReport` details.
    Restored(LoadReport),
    /// Save was refused; candidate restarted from session start (carrying the refusal detail).
    Restarted(String),
}

impl AdoptOutcome {
    /// Wire label used by `LLP 1183.009` O10 / `O14` / `O15` reports.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Continued => "continued",
            Self::Restored(_) => "restored",
            Self::Restarted(_) => "restarted",
        }
    }

    /// Refusal detail when the outcome is [`AdoptOutcome::Restarted`].
    pub fn refusal(&self) -> Option<&str> {
        match self {
            Self::Restarted(why) => Some(why.as_str()),
            Self::Continued | Self::Restored(_) => None,
        }
    }

    /// Migration report when the outcome is [`AdoptOutcome::Restored`].
    pub fn report(&self) -> Option<&LoadReport> {
        match self {
            Self::Restored(report) => Some(report),
            Self::Continued | Self::Restarted(_) => None,
        }
    }
}

fn report_has_changes(report: &LoadReport) -> bool {
    report
        .records
        .iter()
        .any(|r| r.migrated > 0 || r.changed > 0 || r.defaulted > 0 || r.removed > 0)
        || report
            .fields
            .iter()
            .any(|f| f.changed > 0 || f.defaulted > 0 || f.removed > 0)
}

fn shape_wire(shape: &Shape) -> Vec<u8> {
    let mut w = Writer::new();
    shape.encode(&mut w);
    w.into_bytes()
}

fn shapes_match(a: &[(u64, Shape)], b: &[(u64, Shape)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|((id_a, s_a), (id_b, s_b))| id_a == id_b && shape_wire(s_a) == shape_wire(s_b))
}

fn descriptions_match(saved: &crate::Description, current: &crate::Description) -> bool {
    saved.tick_rate == current.tick_rate
        && saved.chance == current.chance
        && saved.content == current.content
        && shape_wire(&saved.arguments) == shape_wire(&current.arguments)
        && shapes_match(&saved.columns, &current.columns)
        && shapes_match(&saved.resources, &current.resources)
}

impl Sim {
    /// Single-source save-adoption classifier (`LLP 1183.009` O10, `LLP 1229` D4 Slice 1, `P11`).
    ///
    /// Inspects the save header, checks `Registration::accepts_identity` before loading or
    /// running `setup`, loads via `Sim::load_reported_with`, and classifies `Continued` vs.
    /// `Restored` by comparing `Identity`, canonical wire `Description` (catching zero-row schema
    /// evolution), and `LoadReport` deltas.
    pub fn adopt_save<G: Game>(
        bytes: &[u8],
        current_identity: Identity,
        content: Option<&crate::Content>,
    ) -> Result<(Sim, AdoptOutcome), AdoptRefusal> {
        let header = Sim::inspect(bytes).map_err(|e| AdoptRefusal {
            reason: e.to_string(),
            saved_identity: None,
            identity_changed: false,
        })?;
        let identity_changed = header.identity != current_identity;
        let registration = G::registration();
        if !registration.accepts_identity(header.identity, current_identity) {
            return Err(AdoptRefusal {
                reason: format!(
                    "held save identity {:?} does not match candidate {:?} and no migration upgraded it",
                    header.identity, current_identity
                ),
                saved_identity: Some(header.identity),
                identity_changed: true,
            });
        }
        let (sim, report) =
            Sim::load_reported_with::<G>(bytes, content).map_err(|e| AdoptRefusal {
                reason: e.to_string(),
                saved_identity: Some(header.identity),
                identity_changed,
            })?;
        let same_schema = !identity_changed
            && descriptions_match(&header.description, &Sim::describe::<G>())
            && !report_has_changes(&report);
        let outcome = if same_schema {
            AdoptOutcome::Continued
        } else {
            AdoptOutcome::Restored(report)
        };
        Ok((sim, outcome))
    }
}
