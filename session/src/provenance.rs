//! Development source locations and mounted nodes for session readers.
use exact_core_engine::{CoreEngine, Declaration, Detail, Exclusion, SelectionMount};
use exact_session_host::selection::Place;
use exact_session_host::{Located, SourcePosition};

pub type DevelopmentLocations<'a> = (
    &'a contract::DevelopmentTable,
    Option<&'a contract::ComponentLocations>,
);

/// What an engine's development provenance adds to its turn records, for the record's
/// reader (LLP 1172.025 A3): read only, so reading it moves nothing.
pub trait Provenance {
    /// Turn `turn`'s detail; none where the engine keeps none.
    fn detail(&self, turn: u64) -> Option<Detail>;
    /// `file:line:col` of the slot, resource or action `name`.
    fn declared(&self, kind: Declaration, name: &str) -> Option<String>;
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
    fn selection_scene(&self) -> Vec<SelectionMount>;
    /// `file:line:col` of plan node `id` (kind 0) or plan region `id` (kind 2).
    fn located(&mut self, kind: u8, id: u64) -> Option<String>;
    /// The regions that keep out each node whose test id is this literal; none when the
    /// plan declares no such node.
    fn excluded(&self, test_id: &str) -> Option<Vec<Exclusion>>;
}

impl Provenance for CoreEngine {
    fn detail(&self, turn: u64) -> Option<Detail> {
        CoreEngine::detail(self, turn).cloned()
    }
    fn declared(&self, kind: Declaration, name: &str) -> Option<String> {
        CoreEngine::declared(self, kind, name).map(|p| p.to_string())
    }
    fn place(&self, source: exact_engine_api::Source) -> Option<String> {
        CoreEngine::source_place(self, source).map(|p| p.to_string())
    }
    fn mounted(&self, sites: &[u64]) -> Vec<exact_engine_api::Mounted> {
        CoreEngine::mounted(self, sites)
    }
    fn mounted_at(&self, at: &SourcePosition) -> Option<Located> {
        mounted_at(self, at)
    }
    fn enclosing_callers(&self, use_id: u32) -> Option<Vec<Place>> {
        enclosing_callers(self, use_id)
    }
    fn development_locations(&self) -> Option<DevelopmentLocations<'_>> {
        CoreEngine::development_locations(self)
    }
    fn plain_mounts(&self) -> Option<Vec<(u64, Vec<String>)>> {
        CoreEngine::plain_mounts(self)
    }
    fn scene(&self) -> Vec<exact_engine_api::Mounted> {
        CoreEngine::scene(self)
    }
    fn selection_scene(&self) -> Vec<SelectionMount> {
        CoreEngine::selection_scene(self)
    }
    fn located(&mut self, kind: u8, id: u64) -> Option<String> {
        CoreEngine::located(self, kind, id).map(|p| p.to_string())
    }
    fn excluded(&self, test_id: &str) -> Option<Vec<Exclusion>> {
        CoreEngine::excluded(self, test_id)
    }
}

pub(super) fn mounted_at(engine: &CoreEngine, at: &SourcePosition) -> Option<Located> {
    let (place, sites, nodes) = engine.mounted_at(&at.file, at.line, at.col?)?;
    Some(Located {
        file: place.path,
        range: place.range,
        position: place.position,
        sites,
        nodes,
    })
}

pub(super) fn enclosing_callers(engine: &CoreEngine, use_id: u32) -> Option<Vec<Place>> {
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
