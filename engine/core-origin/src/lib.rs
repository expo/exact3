//! Host-edge origin collection and `ibex3` actor orchestration on `engine/core`
//! (LLP 1210.003 D1).
//!
//! Keeps `engine/core-data/` strictly pure (zero `store/collection` or `exact-js-api`
//! dependencies, preserving its `112,000 B` link-map ratchet) while allowing one
//! `engine/core` session to co-host a declared durable origin collection and an
//! `app.ts` `ibex3` module speaking `actor_v2` framing and `IBSL` v1 `TypedSlab`
//! row windows.
#![forbid(unsafe_code)]

pub mod catalog;
pub mod collecting;
#[cfg(feature = "development")]
pub mod development;
pub mod door;
pub mod links;
pub mod session;

pub use catalog::{catalog, descriptor, field_number, port_write, shape_id, SOURCE};
pub use collecting::{
    Capability, Collecting, DrawRefusal, OriginCounts, RecordedDraw, ServedCounts, SourceCapability,
};
#[cfg(feature = "development")]
pub use development::Development;
pub use door::{CollectionCapability, Draws, Origin, OriginDoor};
pub use links::{CollectionLinks, SelectedCollection};
pub use session::{CoreOriginError, CoreOriginSession, MountedCollection, OriginWindowFrame};
