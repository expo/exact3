//! Development source locations and mounted nodes for session readers.
use super::*;
use exact_session_host::selection::Place;
use exact_session_host::{Located, SourcePosition};

pub type DevelopmentLocations<'a> = (
    &'a contract::DevelopmentTable,
    Option<&'a contract::ComponentLocations>,
);

impl<S: SessionCalls> Provenance for Calling<S> {
    fn detail(&self, turn: u64) -> Option<exact_engine_interim::Detail> {
        (**self).detail(turn).cloned()
    }
    fn declared(&self, kind: exact_engine_interim::Declaration, name: &str) -> Option<String> {
        (**self).declared(kind, name).map(|p| p.to_string())
    }
    fn place(&self, source: exact_engine_api::Source) -> Option<String> {
        (**self).place(source).map(|p| p.to_string())
    }
    fn mounted(&self, sites: &[u64]) -> Vec<exact_engine_api::Mounted> {
        (**self).mounted(sites)
    }
    fn mounted_at(&self, at: &SourcePosition) -> Option<Located> {
        mounted_at(self, at)
    }
    fn enclosing_callers(&self, use_id: u32) -> Option<Vec<Place>> {
        enclosing_callers(self, use_id)
    }
    fn development_locations(&self) -> Option<DevelopmentLocations<'_>> {
        (**self).development_locations()
    }
    fn plain_mounts(&self) -> Option<Vec<(u64, Vec<String>)>> {
        (**self).plain_mounts()
    }
    fn scene(&self) -> Vec<exact_engine_api::Mounted> {
        (**self).scene()
    }
    fn selection_scene(&self) -> Vec<exact_engine_interim::SelectionMount> {
        (**self).selection_scene()
    }
    fn located(&mut self, kind: u8, id: u64) -> Option<String> {
        (**self).located(kind, id).map(|p| p.to_string())
    }
    fn excluded(&self, test_id: &str) -> Option<Vec<exact_engine_interim::Exclusion>> {
        (**self).excluded(test_id)
    }
}

/// What an engine's development provenance adds to its turn records, for the record's
/// reader (LLP 1172.025 A3): read only, so reading it moves nothing.
pub trait Provenance {
    /// Turn `turn`'s detail; none where the engine keeps none.
    fn detail(&self, turn: u64) -> Option<exact_engine_interim::Detail>;
    /// `file:line:col` of the slot, resource or action `name`.
    fn declared(&self, kind: exact_engine_interim::Declaration, name: &str) -> Option<String>;
    /// `file:line:col` of a source range's start.
    fn place(&self, source: exact_engine_api::Source) -> Option<String>;
    /// Every node of the current scene these plan sites made, with its row keys.
    fn mounted(&self, sites: &[u64]) -> Vec<exact_engine_api::Mounted>;
    /// Resolve a source position against the mounted plan and find its nodes.
    fn mounted_at(&self, at: &SourcePosition) -> Option<Located>;
    /// The enclosing callers of a uniquely expanded compiled use.
    fn enclosing_callers(&self, use_id: u32) -> Option<Vec<Place>>;
    /// Development locations from the same plan as the scene's ordinals.
    fn development_locations(&self) -> Option<DevelopmentLocations<'_>>;
    /// Mount identities without shared use ordinals, for plans with no shared uses.
    fn plain_mounts(&self) -> Option<Vec<(u64, Vec<String>)>>;
    /// Every node of the current scene.
    fn scene(&self) -> Vec<exact_engine_api::Mounted>;
    /// Every mounted node of the current scene with its mounted parent.
    fn selection_scene(&self) -> Vec<exact_engine_interim::SelectionMount>;
    /// `file:line:col` of plan node `id` (kind 0) or plan region `id` (kind 2).
    fn located(&mut self, kind: u8, id: u64) -> Option<String>;
    /// The regions that keep out each node whose test id is this literal; none when the
    /// plan declares no such node.
    fn excluded(&self, test_id: &str) -> Option<Vec<exact_engine_interim::Exclusion>>;
}

impl<S: Answering> Provenance for Interim<S>
where
    Interim<S>: Engine<Capability = exact_engine_interim::Capability>,
{
    fn detail(&self, turn: u64) -> Option<exact_engine_interim::Detail> {
        Interim::detail(self, turn).cloned()
    }
    fn declared(&self, kind: exact_engine_interim::Declaration, name: &str) -> Option<String> {
        Interim::declared(self, kind, name).map(|p| p.to_string())
    }
    fn place(&self, source: exact_engine_api::Source) -> Option<String> {
        Interim::place(self, source).map(|p| p.to_string())
    }
    fn mounted(&self, sites: &[u64]) -> Vec<exact_engine_api::Mounted> {
        Interim::mounted(self, sites)
    }
    fn mounted_at(&self, at: &SourcePosition) -> Option<Located> {
        mounted_at(self, at)
    }
    fn enclosing_callers(&self, use_id: u32) -> Option<Vec<Place>> {
        enclosing_callers(self, use_id)
    }
    fn development_locations(&self) -> Option<DevelopmentLocations<'_>> {
        Interim::development_locations(self)
    }
    fn plain_mounts(&self) -> Option<Vec<(u64, Vec<String>)>> {
        Interim::plain_mounts(self)
    }
    fn scene(&self) -> Vec<exact_engine_api::Mounted> {
        Interim::scene(self)
    }
    fn selection_scene(&self) -> Vec<exact_engine_interim::SelectionMount> {
        Interim::selection_scene(self)
    }
    fn located(&mut self, kind: u8, id: u64) -> Option<String> {
        Interim::located(self, kind, id).map(|p| p.to_string())
    }
    fn excluded(&self, test_id: &str) -> Option<Vec<exact_engine_interim::Exclusion>> {
        Interim::excluded(self, test_id)
    }
}

pub(super) fn mounted_at<S: Answering>(
    engine: &Interim<S>,
    at: &SourcePosition,
) -> Option<Located> {
    let (place, sites, nodes) = engine.mounted_at(&at.file, at.line, at.col?)?;
    Some(Located {
        file: place.path,
        range: place.range,
        position: place.position,
        sites,
        nodes,
    })
}

pub(super) fn enclosing_callers<S: Answering>(
    engine: &Interim<S>,
    use_id: u32,
) -> Option<Vec<Place>> {
    engine
        .enclosing_callers(use_id)?
        .map(|(file, [start, end])| {
            Some(Place {
                file: file.to_str()?.into(),
                start,
                end,
            })
        })
        .collect()
}
