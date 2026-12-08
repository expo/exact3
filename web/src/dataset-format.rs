use exact_plan::Value;

pub(super) fn text(value: &Value) -> Option<Option<String>> {
    let value = match value {
        Value::Option(None) => return Some(None),
        Value::Option(Some(value)) => value,
        value => value,
    };
    let text = match value {
        exact_plan::str_value!() if !value.text().contains('\0') => value.text().to_owned(),
        Value::Number(n) => exact_runner::stdlib::format_number(*n),
        Value::Int(i) => i.to_string(),
        Value::Float(n) => exact_runner::stdlib::format_number(if *n == 0.0 { 0.0 } else { *n }),
        Value::Bool(b) => b.to_string(),
        exact_plan::str_value!()
        | Value::Unit
        | Value::List(_)
        | Value::Record(_)
        | Value::Option(_) => {
            return None;
        }
    };
    Some(Some(text))
}
