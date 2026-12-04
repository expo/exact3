//! Opt-in `icu4x` `BufferProvider` `Intl` carrier bridge (`--features intl`, LLP 1208 D5 Bar 3).
//!
//! Never links `compiled_data` or `icu_*_data`; reads an immutable `.postcard` blob via
//! [`exact_js_intl_catalogue::IntlCatalogue`]. Zero bytes are linked unless the `intl` feature
//! is explicitly opted into (P9).

use exact_js_api::RuntimeFault;
use exact_js_intl_catalogue::{
    DateTimeOptions, IntlCatalogue, ListKind, ListWidth, NumberOptions, PluralKind,
    RelativeNumeric, RelativeUnit, RelativeWidth,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Immutable `.postcard`-backed `icu4x` `BufferProvider` handle attachable to an [`crate::IbexEngine`].
#[derive(Clone)]
pub struct IntlProvider {
    catalogue: Rc<RefCell<IntlCatalogue>>,
}

impl IntlProvider {
    /// Decode and verify an immutable `icu.postcard` blob (`BufferProvider`, zero compiled data).
    pub fn from_postcard(bytes: &[u8]) -> Result<Self, RuntimeFault> {
        let catalogue =
            IntlCatalogue::from_postcard(bytes).map_err(|detail| RuntimeFault::RuntimeError {
                detail: format!("invalid icu.postcard blob: {detail}"),
            })?;
        Ok(Self {
            catalogue: Rc::new(RefCell::new(catalogue)),
        })
    }

    pub fn format_number(
        &self,
        locale: &str,
        options: &NumberOptions,
        value: f64,
    ) -> Result<String, String> {
        self.catalogue
            .borrow_mut()
            .format_number(locale, options, value)
    }

    pub fn format_datetime(
        &self,
        locale: &str,
        options: &DateTimeOptions,
        epoch_ms: i64,
    ) -> Result<String, String> {
        self.catalogue
            .borrow_mut()
            .format_datetime(locale, options, epoch_ms)
    }

    pub fn select_plural(
        &self,
        locale: &str,
        kind: PluralKind,
        value: f64,
    ) -> Result<&'static str, String> {
        self.catalogue
            .borrow_mut()
            .select_plural(locale, kind, value)
    }

    pub fn format_list(
        &self,
        locale: &str,
        kind: ListKind,
        width: ListWidth,
        items: &[&str],
    ) -> Result<String, String> {
        self.catalogue
            .borrow_mut()
            .format_list(locale, kind, width, items)
    }

    pub fn format_relative_time(
        &self,
        locale: &str,
        unit: RelativeUnit,
        width: RelativeWidth,
        numeric: RelativeNumeric,
        value: f64,
    ) -> Result<String, String> {
        self.catalogue
            .borrow_mut()
            .format_relative_time(locale, unit, width, numeric, value)
    }

    pub fn marker_count(&self) -> usize {
        self.catalogue.borrow().provider().marker_count()
    }
}
