//! Session-owned layout interfaces (LLP 1186).
#![forbid(unsafe_code)]
#![cfg_attr(not(feature = "std"), no_std)]
extern crate alloc;
#[allow(unused_imports)]
mod prelude {
    pub(crate) use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
mod calculation;
mod canonical;
mod canonical_bytes;
pub mod child_list;
pub mod fragment;
mod host;
pub use host::{HostAxis, HostBlock};
pub mod incremental;
pub mod interim;
pub mod job;
mod job_tree;
pub use job_tree::TreeMutations;
pub mod leaf;
mod lines;
mod pages;
pub use pages::{NodeMarks, PageKey, Pages};
mod retirement;
pub use lines::*;
pub use retirement::{LayoutReleases, LayoutSession, LiveJob};
mod paint;
pub use paint::{PaintFragment, PaintStyle};
mod percentage;
mod positioned;
mod ratio;
pub mod receipt;
mod scroll;
pub mod shaper;
pub mod space;
mod sticky;
mod style_forms;
pub use style_forms::*;
pub mod style;
pub mod types;
pub use calculation::{CalcComparison, CalcFunction, CalcOperator, CalcValue};
pub use canonical::*;
pub use child_list::*;
pub use exact_layout_unit::*;
pub use fragment::*;
pub use incremental::*;
pub use interim::*;
pub use job::*;
pub use leaf::*;
pub use percentage::*;
pub use positioned::*;
pub use ratio::*;
pub use receipt::*;
pub use scroll::*;
pub use shaper::*;
pub use space::*;
pub use sticky::*;
pub use style::*;
pub use types::*;
