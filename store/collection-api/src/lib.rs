//! Descriptor, ordered keys and binary records for LLP 1172.026.005.
#![forbid(unsafe_code)]

#[macro_use]
mod wire;
mod apart;
mod descriptor;
mod digest;
mod evolution;
#[doc(hidden)]
pub mod ordered;
pub mod origin;
mod records;
mod schema;
pub mod source;
mod validate;

pub use apart::{
    field_key, Access, Apart, Layout, Puts, Stored, Summary, Values, APART, DELETE_RECORD_BYTES,
    LOG_RECORD_HEADER, MAX_APART,
};
pub use descriptor::*;
pub use digest::digest_id;
pub use evolution::*;
pub use records::*;
pub use schema::DescriptorError;
pub use wire::{decode, decode_structure, encode, Record, Wire};

/// Wire failures distinguish malformed framing from unknown schema and invalid projections.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    Version,
    Length,
    Tag,
    Trailing,
    Number,
    Text,
    Source,
    Collection,
    Shape,
    Projection,
    Span,
    Page,
}

fn require(condition: bool, error: Invalid) -> Result<(), Invalid> {
    condition.then_some(()).ok_or(error)
}
