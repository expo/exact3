use exact_engine_api::host_seams::{DataError, DataSource, Value};

pub struct Data;

impl DataSource for Data {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        match (source, args) {
            ("load", []) => Ok(Value::record(vec![Value::from("Loaded")])),
            ("load", [name]) if name.as_str().is_some() => Ok(Value::record(vec![name.clone()])),
            ("load", _) => Err(DataError::BadArguments(source.into())),
            _ => Err(DataError::UnknownSource(source.into())),
        }
    }
}
