//! Selection reads the same authored site and row keys as lookup (LLP 1172.020 E7).
use exact_engine_api::{Mounted, Site};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    TestId(String),
    Node(u32),
    Point([f64; 2]),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Mount {
    pub site: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_id: Option<u32>,
    pub keys: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Query {
    Select(Target),
    Deselect,
    Current,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Candidate {
    Target(Target),
    Site(Identity),
}

/// The authored identity held across presentations and checkpoints.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub place: Place,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<SourceIdentity>,
    /// Enclosing callers when the source map can prove a unique expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enclosing: Option<Vec<SourceIdentity>>,
    pub revision: String,
    pub keys: Vec<String>,
    pub anchor: Option<(String, String)>,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut fields = f.debug_struct("Identity");
        fields
            .field("place", &self.place)
            .field("revision", &self.revision)
            .field("keys", &self.keys)
            .field("anchor", &self.anchor);
        if let Some(id) = self.use_id {
            fields.field("use_id", &id);
        }
        if let Some(call) = &self.call {
            fields.field("call", call);
        }
        fields.finish()
    }
}

/// A caller's authored extent in a specific revision of its source file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceIdentity {
    pub place: Place,
    pub revision: String,
    /// The caller text within its saved extent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slice: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stale {
    #[serde(rename = "selection.stale")]
    Declaration,
    #[serde(rename = "selection.use-changed")]
    ComponentUse,
}

/// The candidate as found in one presented revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub node: Mounted,
    pub file: String,
    pub site: Site,
    pub source_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Identity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Absence {
    Unselected,
    NotMounted,
    Ambiguous,
    ForeignPublication,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub file: String,
    pub start: u32,
    pub end: u32,
}

impl Place {
    pub fn at(file: String, site: &Site) -> Self {
        Self {
            file,
            start: site.source.start,
            end: site.source.end,
        }
    }
}

impl Found {
    pub fn place(&self) -> Place {
        Place::at(self.file.clone(), &self.site)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaleSelection {
    pub reason: Stale,
    pub file: String,
    pub from_revision: String,
    pub to_revision: String,
}

impl StaleSelection {
    pub fn use_changed(caller: &Place, from: &str, to: &str) -> Self {
        Self {
            reason: Stale::ComponentUse,
            file: caller.file.clone(),
            from_revision: from.into(),
            to_revision: to.into(),
        }
    }

    pub fn message(&self) -> String {
        let (id, changed) = match self.reason {
            Stale::Declaration => ("selection.stale", format!("{} changed", self.file)),
            Stale::ComponentUse => (
                "selection.use-changed",
                "the selected component use could not be identified".into(),
            ),
        };
        format!(
            "{id}: {changed} from {} to {}; select a mounted declaration",
            self.from_revision, self.to_revision,
        )
    }

    pub fn new(identity: &Identity, revision: &str) -> Self {
        Self::at(&identity.place, &identity.revision, revision)
    }

    pub fn at(place: &Place, from: &str, revision: &str) -> Self {
        Self {
            reason: Stale::Declaration,
            file: place.file.clone(),
            from_revision: from.into(),
            to_revision: revision.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selected {
    pub node: Mounted,
    pub place: Place,
    pub source_revision: String,
    pub presented_revision: u64,
}

/// The presentation that a follow-up inspection or style read must still see.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentedNode {
    pub node: u32,
    pub site: u64,
    pub keys: Vec<String>,
    pub presented: u64,
    pub source_revision: String,
}

impl Selected {
    pub fn presented_node(&self) -> Result<PresentedNode, String> {
        Ok(PresentedNode {
            node: self
                .node
                .node
                .ok_or("The selection has no node number. Select a mounted element.")?,
            site: self.node.site,
            keys: self
                .node
                .keys
                .clone()
                .ok_or("The selection has no row keys. Select a mounted element.")?,
            presented: self.presented_revision,
            source_revision: self.source_revision.clone(),
        })
    }
}

impl PresentedNode {
    pub fn matches(&self, node: &Mounted) -> bool {
        node.node == Some(self.node)
            && node.site == self.site
            && node.keys.as_ref() == Some(&self.keys)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Selection {
    Mounted(Selected),
    Absent { reason: Absence },
    Stale(StaleSelection),
}

impl std::fmt::Display for Mount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "site {} [{}]", self.site, self.keys.join(", "))?;
        if let Some(id) = self.use_id {
            write!(f, " use {id}")?;
        }
        Ok(())
    }
}

impl Target {
    pub fn matches(&self, node: &Mounted) -> bool {
        match self {
            Self::TestId(id) => node.test_id.as_ref() == Some(id),
            Self::Node(number) => node.node == Some(*number),
            Self::Point(_) => false,
        }
    }
}

impl Query {
    pub fn candidate(&self, selected: Option<&Identity>) -> Option<Candidate> {
        match self {
            Self::Select(target) => Some(Candidate::Target(target.clone())),
            Self::Current => selected.cloned().map(Candidate::Site),
            Self::Deselect => None,
        }
    }

    /// The journal receives a change only after the carrier has answered.
    pub fn change(
        &self,
        identity: Option<Identity>,
        current: Option<&Identity>,
    ) -> Option<Option<Identity>> {
        let change = match self {
            Self::Select(_) => Some(identity?),
            Self::Deselect => None,
            Self::Current => return None,
        };
        (change.as_ref() != current).then_some(change)
    }
}

impl Selection {
    pub fn from_read(
        found: Result<Found, Absence>,
        presented_revision: u64,
    ) -> Result<Self, String> {
        match found {
            Ok(Found {
                node,
                file,
                site,
                source_revision,
                ..
            }) => {
                if node.node.is_none() || node.keys.is_none() {
                    return Err(
                        "the node has no mounted identity; rebuild with development sites".into(),
                    );
                }
                Ok(Self::Mounted(Selected {
                    node,
                    place: Place::at(file, &site),
                    source_revision,
                    presented_revision,
                }))
            }
            Err(reason) => Ok(Self::Absent { reason }),
        }
    }

    pub fn unselected() -> Self {
        Self::Absent {
            reason: Absence::Unselected,
        }
    }
}
