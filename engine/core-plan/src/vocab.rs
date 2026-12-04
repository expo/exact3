//! Kernel vocabulary and alloc prelude for `no_std` core builds.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}

#[cfg(exact_core_no_std)]
#[allow(dead_code)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/kernel_vocab.rs"));
}

#[cfg(not(exact_core_no_std))]
pub use exact_kernel::{
    style::metrics::Column, style::relative::column_index, NodeType, Overflow, PropId, StyleId,
    WhiteSpace,
};

#[cfg(exact_core_no_std)]
pub use generated::{
    column_index, list_row_inset, Column, NodeType, Overflow, PropId, StyleId, WhiteSpace,
};

#[cfg(not(exact_core_no_std))]
pub fn list_row_inset(column: Column) -> Option<f32> {
    exact_kernel::style::metrics::length_in(exact_kernel::metric::LIST_ROW_INSET, column, 0., 0.)
}

#[inline]
pub(crate) fn f64_fract_is_zero(n: f64) -> bool {
    #[cfg(not(exact_core_no_std))]
    {
        n.fract() == 0.0
    }
    #[cfg(exact_core_no_std)]
    {
        n.is_finite() && libm::trunc(n) == n
    }
}

#[inline]
pub(crate) fn f64_round(n: f64) -> f64 {
    #[cfg(not(exact_core_no_std))]
    {
        n.round()
    }
    #[cfg(exact_core_no_std)]
    {
        libm::round(n)
    }
}

#[inline]
pub(crate) fn f64_ceil(n: f64) -> f64 {
    #[cfg(not(exact_core_no_std))]
    {
        n.ceil()
    }
    #[cfg(exact_core_no_std)]
    {
        libm::ceil(n)
    }
}
