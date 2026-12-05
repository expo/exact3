#![forbid(unsafe_code)]
//! Pure URL canonicalization, typed location values, static redirects, and cold projection.
//! No navigation history or mutable singleton is part of this crate (LLP 1177.006, LLP 1209 D1).
#![cfg_attr(not(feature = "std"), no_std)]
extern crate alloc;
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
mod codec;
mod declared;
mod model;
mod projection;
mod redirect;
mod restore;
pub mod url;

pub use codec::{web_entry_query, Query, Spelling, Wire};
pub use declared::{canonical, match_route_names, undeclared, Declared};
pub use model::*;
pub use projection::*;
pub use redirect::{Redirect, RedirectTable, ResolvedRedirect};
pub use url::{
    decode_url, encode_fragment, encode_route_segment, encode_uri_component, fragment_id,
    fragment_of, location_of, protocol_location_of, search_param_url,
};

#[cfg(test)]
mod trial;

#[cfg(test)]
mod root_tests;

#[cfg(test)]
mod s1_tests;
