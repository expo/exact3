//! A location value and the executable trial of LLP 1172.007 step 14.
//! No navigation history or mutable singleton is part of this crate.
#![cfg_attr(exact_core_no_std, no_std)]
extern crate alloc;
mod codec;
mod declared;
mod model;
mod projection;
mod restore;

pub use codec::{web_entry_query, Query, Spelling, Wire};
pub use declared::{canonical, undeclared, Declared};
pub use model::*;
pub use projection::*;

#[cfg(test)]
mod trial;

#[cfg(test)]
mod root_tests;
