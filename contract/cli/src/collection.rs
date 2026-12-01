//! The mapped compile for a target that carries the origin collection port (LLP 1172.026.006
//! §9): the development session. It runs every check the ordinary mapped compile runs, on
//! the same path (`lowered.rs`). Every other compile entry refuses a source that declares a
//! collection with `lower-collection-port`, since no other target carries the port.

use super::*;
use exact_plan::collection::CollectionPlan;

/// An app whose source declares an origin collection, compiled once with its development
/// map: the envelope a collection engine opens, the plan and declaration it carries, and
/// the map of the nodes it produces.
pub struct CompiledCollection {
    /// The encoded envelope, as `CollectionPlan::decode` opens it.
    pub envelope: Vec<u8>,
    /// The envelope's plan and the collection's declaration.
    pub plan: CollectionPlan,
    /// The development map of the plan's nodes, writes and regions.
    pub map: SourceMap,
    /// The app's directory, canonical, against which the map's sources are named.
    pub directory: PathBuf,
}

/// Compile `path`, an app's `app.contract` that declares an origin collection, for a target
/// that carries the collection port, with the development map of its plan. A source with no
/// collection is refused by name: [`compile_path_mapped`] compiles it.
pub fn compile_path_collection_mapped(path: &Path) -> Result<CompiledCollection, CompileError> {
    let src = read_source(path)?;
    let (capture, profile, port) = (CaptureSites::from(true), contract_lower::Profile::Web, true);
    let lowered = lowered::compile_path_lowered(path, &src, capture, true, profile, None, port);
    let (lowered, map) = lowered.map_err(first)?;
    let contract_lower::LoweredPlan::Collection(plan, envelope) = lowered else {
        return Err(CompileError {
            pass: "lower",
            id: "lower-no-collection".into(),
            message: "the app declares no origin collection; compile it with the ordinary entry"
                .into(),
            span: Span::default(),
            file: Some(path.into()),
            related: Box::new([]),
        });
    };
    Ok(CompiledCollection {
        envelope,
        plan,
        map: map.expect("a mapped compile has a map"),
        directory: app_root(path).map_err(first)?,
    })
}
