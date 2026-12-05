use exact_engine_api::host_seams::{DataError, DataSource, Value};

pub struct App;

impl DataSource for App {
    fn app_id(&self) -> &str {
        "org.exact.app-calls"
    }

    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        let [name] = args else {
            return Err(DataError::BadArguments(source.into()));
        };
        let name = name
            .as_str()
            .ok_or_else(|| DataError::BadArguments(source.into()))?;
        let title = match source {
            "greet" if name == "Terminate" => std::process::exit(3),
            "greet" if std::env::var_os("EXACT_TEST_GREET_COUNT").is_some() => {
                let count = std::env::var_os("EXACT_TEST_GREET_COUNT").unwrap();
                let previous = match std::fs::read_to_string(&count) {
                    Ok(value) => value.parse::<usize>().unwrap(),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
                    Err(error) => return Err(DataError::Unavailable(error.to_string())),
                };
                let next = previous + 1;
                std::fs::write(count, next.to_string())
                    .map_err(|error| DataError::Unavailable(error.to_string()))?;
                format!("Hello {name} {next}")
            }
            "greet" => {
                if let Some(delay) = std::env::var_os("EXACT_TEST_GREET_DELAY_MS") {
                    let ms = delay.to_str().unwrap().parse().unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
                format!("Hello {name}")
            }
            "nearest" => {
                if let Some(marker) = std::env::var_os("EXACT_TEST_HOLD_NEAREST") {
                    std::fs::write(marker, [])
                        .map_err(|e| DataError::Unavailable(e.to_string()))?;
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    return Ok(Value::record(vec![Value::from(
                        "Answer from the retired carrier",
                    )]));
                }
                format!("Station near {name}")
            }
            _ => return Err(DataError::UnknownSource(source.into())),
        };
        Ok(Value::record(vec![Value::from(title)]))
    }
}
