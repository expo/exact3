//! Hello's data source: it answers nothing (LLP 1047.001 D8).

#![deny(missing_docs)]

use exact_engine_api::host_seams::{DataError, DataSource};
use exact_plan::Value;

/// The app's data source.
#[derive(Default, Clone, Copy)]
pub struct Hello;

impl DataSource for Hello {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
}
