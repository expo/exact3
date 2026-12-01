use exact_layout::{CalcExpression, CalcFunction, CalcValue};

const LIMIT: usize = 64;

pub(super) fn calculation(value: &str, zoom: f32) -> Result<CalcValue, &'static str> {
    parse(value.trim(), 0, f64::from(zoom))
}

fn parse(value: &str, depth: usize, zoom: f64) -> Result<CalcValue, &'static str> {
    if depth >= LIMIT {
        return Err("calc");
    }
    if let Some((name, body)) = value.split_once('(') {
        let body = body.strip_suffix(')').ok_or("calc")?;
        match name {
            "calc" => {
                if body.contains('(') {
                    return parse(body.trim(), depth + 1, zoom);
                }
                return Ok(linear(body, zoom)?.into());
            }
            "min" | "max" | "clamp" => {
                let fun = match name {
                    "min" => CalcFunction::Min,
                    "max" => CalcFunction::Max,
                    _ => CalcFunction::Clamp,
                };
                let arguments = arguments(body)?;
                let arguments = arguments
                    .into_iter()
                    .map(|arg| parse(arg.trim(), depth + 1, zoom))
                    .collect::<Result<_, _>>()?;
                return CalcValue::compare(fun, arguments);
            }
            _ => return Err("calc"),
        }
    }
    Ok(linear(value, zoom)?.into())
}

fn arguments(body: &str) -> Result<Vec<&str>, &'static str> {
    let mut args = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    for (i, ch) in body.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1).ok_or("calc")?,
            ',' if depth == 0 => {
                if args.len() >= LIMIT - 1 {
                    return Err("calc");
                }
                args.push(&body[start..i]);
                start = i + 1;
            }
            _ => (),
        }
    }
    if depth != 0 {
        return Err("calc");
    }
    args.push(&body[start..]);
    Ok(args)
}

fn linear(input: &str, zoom: f64) -> Result<CalcExpression, &'static str> {
    let mut result = CalcExpression::default();
    let mut words = input.split_ascii_whitespace();
    let mut sign = 1.;
    loop {
        let term = words.next().ok_or("calc")?;
        if let Some(percent) = term.strip_suffix('%') {
            let percent: exact_layout::AuthoredPercentage = percent.parse().map_err(|_| "calc")?;
            let percent = if sign < 0. {
                percent.negated()
            } else {
                percent
            };
            result.percent = result.percent.checked_add(percent).ok_or("calc")?;
        } else {
            let px: f64 = term.trim_end_matches("px").parse().map_err(|_| "calc")?;
            if !px.is_finite() || !term.ends_with("px") && px != 0. {
                return Err("calc");
            }
            result.px += sign * px * zoom;
        }
        sign = match words.next() {
            Some("+") => 1.,
            Some("-") => -1.,
            None if result.px.is_finite() => return Ok(result),
            _ => return Err("calc"),
        };
    }
}

#[test]
fn nested_math_and_invalid_shapes_use_the_same_admission() {
    use exact_layout::{resolve_length, CalcTable, LayoutUnit, LengthValue};
    let calculation = |v: &str| calculation(v, 1.);
    let expression = calculation("clamp(20px, max(10%, calc(15% + 1px)), 100px)").unwrap();
    let mut table = CalcTable::default();
    let length = LengthValue::Calc(table.insert_value(expression));
    let basis = Some(LayoutUnit::from_raw(64 * 300));
    assert_eq!(
        resolve_length(length, basis, &table),
        Ok(Some(LayoutUnit::from_raw(46 * 64)))
    );
    for malformed in [
        "min(3px, )",
        "max(4px 10%)",
        "clamp(10%, 2px)",
        "calc(10% + )",
        "calc(1px * 3)",
    ] {
        assert_eq!(calculation(malformed), Err("calc"));
    }
}
