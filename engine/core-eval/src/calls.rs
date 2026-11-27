//! The compiler chooses the function when it lowers Call. The linked step
//! contains that function pointer and its declared arity.
use super::{bounds, lists, strings, Frame, Handler, Step, Trap};
use exact_plan::{strings::MAX_STRING, Opcode, Stdlib, Value};

struct Args<'a> {
    values: &'a [Value],
    scope: &'a mut dyn super::Scope,
    pc: usize,
    steps: &'a mut usize,
}
impl Args<'_> {
    fn mismatch(&self) -> Trap {
        Trap::TypeMismatch {
            pc: self.pc,
            op: Opcode::Call,
        }
    }
    fn text(&self, i: usize) -> Result<&str, Trap> {
        self.values[i].as_str().ok_or_else(|| self.mismatch())
    }
    fn number(&self, i: usize) -> Result<f64, Trap> {
        self.values[i].as_number().ok_or_else(|| self.mismatch())
    }
    fn items(&self, i: usize) -> Result<&[Value], Trap> {
        if let Value::List(items) = &self.values[i] {
            Ok(items)
        } else {
            Err(self.mismatch())
        }
    }
    fn step(&mut self, n: usize) -> Result<(), Trap> {
        *self.steps = self.steps.saturating_add(n);
        if *self.steps > 65536 {
            Err(Trap::IterationLimit { pc: self.pc })
        } else {
            Ok(())
        }
    }
    fn bounded(&self, s: String) -> Result<Value, Trap> {
        if s.len() > MAX_STRING {
            Err(Trap::StringTooLong { pc: self.pc })
        } else {
            Ok(Value::str(&s))
        }
    }
}
macro_rules! roster {
    ($($id:ident => $name:ident),+ $(,)?) => {
        pub(crate) fn resolve_call(f: Stdlib) -> Option<(Handler, &'static str)> {
            match f {
                $(Stdlib::$id => Some(($name, concat!("calls::", stringify!($name)))),)+
                _ => None,
            }
        }
        pub fn supports(f:Stdlib)->bool {matches!(f,$(Stdlib::$id)|+)}
        pub fn handler(f: Stdlib) -> Option<Handler> {
            resolve_call(f).map(|(handler, _)| handler)
        }
        $(pub fn $name(f: &mut Frame<'_>, step: &Step) -> Result<(), Trap> {
            let n = Stdlib::$id.arity();
            let at = f.stack.len().checked_sub(n).ok_or(Trap::Arity { pc: step.pc, expected: n })?;
            let value = Args { scope: f.scope, values: &f.stack[at..], pc: step.pc, steps: &mut f.fuel.lists }.$name()?;
            f.stack.truncate(at);
            f.stack.push(value);
            Ok(())
        })+
    };
}
fn text_of(v: &Value) -> Option<Value> {
    Some(match v {
        Value::Number(n) => Value::str(&exact_num::js(*n)),
        Value::Bool(b) => Value::str(if *b { "true" } else { "false" }),
        v if v.is_str() => v.clone(),
        _ => return None,
    })
}
fn keep_list(items: Vec<Value>, pc: usize) -> Result<Value, Trap> {
    let v = Value::list(items);
    bounds::check(&v, pc)?;
    Ok(v)
}
pub(crate) fn js_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}
roster! {
    Top => top, Push => push, Go => go, Select => select, Stack => stack, Open => open,
    Back => back, SearchParam => search_param, Replace => replace,
    ToFixed => to_fixed, FormatTime => format_time, PerformanceNow => performance_now,
    ToString => to_string,
    Length => length,
    Range => range,
    EncodeRouteSegment => encode_route_segment,
    Join => join,
    Slice => slice,
    Includes => includes,
    ParseNumber => parse_number,
    Concat => concat,
    At => at,
    First => first,
    Max => max,
    Trim => trim,
    Min => min,
    Floor => floor,
    IsEmpty => is_empty,
    IndexOf => index_of,
    Round => round,
    Ceil => ceil,
    StartsWith => starts_with,
    ReplaceAll => replace_all,
    SortBy => sort_by,
    Split => split,
    EncodeURIComponent => encode_uri_component,
    EndsWith => ends_with,
    Flat => flat,
    Sum => sum,
}

impl Args<'_> {
    fn routing(&self) -> Result<&super::routes::Routes, Trap> {
        self.scope.routes().ok_or_else(|| self.mismatch())
    }
    fn router(&self) -> Result<exact_route::Router, Trap> {
        self.routing()?
            .router(&self.values[0])
            .ok_or_else(|| self.mismatch())
    }
    fn top(&self) -> Result<Value, Trap> {
        let r = self.router()?;
        Ok(self
            .routing()?
            .entry_value(exact_route::top(&r).ok_or_else(|| self.mismatch())?))
    }
    fn stack(&self) -> Result<Value, Trap> {
        let r = self.router()?;
        let routes = self.routing()?;
        keep_list(
            exact_route::stack(&r)
                .iter()
                .map(|e| routes.entry_value(e))
                .collect(),
            self.pc,
        )
    }
    fn search_param(&self) -> Result<Value, Trap> {
        let e = self
            .routing()?
            .entry(&self.values[0])
            .ok_or_else(|| self.mismatch())?;
        Ok(Value::str(&exact_route::search_param(&e, self.text(1)?)))
    }
    fn verb(
        &mut self,
        intent: &str,
        change: impl FnOnce(
            &exact_route::Table,
            exact_route::Router,
        ) -> (exact_route::Router, Option<exact_route::Refusal>),
    ) -> Result<Value, Trap> {
        let routes = self.routing()?;
        let (new, refusal) = change(&routes.table, self.router()?);
        if let Some(refusal) = refusal {
            self.scope.refuse(intent, &refusal.message);
            return Ok(self.values[0].clone());
        }
        let value = self.routing()?.value(&new);
        bounds::check(&value, self.pc)?;
        Ok(value)
    }
    fn back(&mut self) -> Result<Value, Trap> {
        self.verb("back", exact_route::back)
    }
    fn push(&mut self) -> Result<Value, Trap> {
        let arg = self.text(1)?.to_owned();
        self.verb("push", |table, router| {
            exact_route::push(table, router, &arg)
        })
    }
    fn go(&mut self) -> Result<Value, Trap> {
        let arg = self.text(1)?.to_owned();
        self.verb("go", |table, router| exact_route::go(table, router, &arg))
    }
    fn select(&mut self) -> Result<Value, Trap> {
        let arg = self.text(1)?.to_owned();
        self.verb("select", |table, router| {
            exact_route::select(table, router, &arg)
        })
    }
    fn open(&mut self) -> Result<Value, Trap> {
        let arg = self.text(1)?.to_owned();
        self.verb("open", |table, router| {
            exact_route::open(table, router, &arg)
        })
    }
    fn replace(&mut self) -> Result<Value, Trap> {
        let arg = self.text(1)?.to_owned();
        self.verb("replace", |table, router| {
            exact_route::replace(table, router, &arg)
        })
    }
    fn performance_now(&mut self) -> Result<Value, Trap> {
        self.scope
            .clock()
            .map(Value::Number)
            .ok_or_else(|| self.mismatch())
    }
    fn to_fixed(&self) -> Result<Value, Trap> {
        let n = self.number(0)?;
        let places = self.number(1)?;
        if places.fract() != 0. || !(0.0..=100.).contains(&places) {
            return Err(self.mismatch());
        }
        if !n.is_finite() {
            return Ok(Value::str(""));
        }
        if n.abs() >= 1e21 {
            return Ok(Value::str(&exact_num::js(n)));
        }
        let p = places as usize;
        let mut text = exact_num::Fixed(if n == 0. { 0. } else { n }, p).to_string();
        // The number printer rounds ties to even. For an exact half whose
        // lower digit is even, JavaScript chooses the next digit. At a tie
        // m * 5^p is congruent to m modulo four.
        let bits = n.to_bits();
        let exp = ((bits >> 52) & 2047) as i32;
        let mantissa = (bits & ((1 << 52) - 1)) | (u64::from(exp != 0) << 52);
        if mantissa != 0 {
            let zeros = mantissa.trailing_zeros();
            if exp.max(1) - 1075 + zeros as i32 + p as i32 == -1 && (mantissa >> zeros) % 4 == 1 {
                let digit = text.pop().unwrap() as u8;
                text.push(char::from(digit + 1));
            }
        }
        Ok(Value::str(&text))
    }
    fn format_time(&self) -> Result<Value, Trap> {
        let (instant, offset) = (self.number(0)?, self.number(1)?);
        let two = match (self.text(2)?, self.text(3)?) {
            ("2-digit", "") => true,
            ("short", "") => false,
            _ => return Err(self.mismatch()),
        };
        let wall = instant.trunc() + offset * 60_000.;
        if offset.abs() > 1080. || !(-62_135_596_800_000. ..=253_402_300_799_999.).contains(&wall) {
            return Ok(Value::str(""));
        }
        let minutes = (wall.rem_euclid(86_400_000.) / 60_000.).floor() as u32;
        let hour = minutes / 60;
        let display = (hour + 11) % 12 + 1;
        let width = if two { 2 } else { 1 };
        Ok(Value::str(&format!(
            "{display:0width$}:{:02} {}",
            minutes % 60,
            if hour < 12 { "AM" } else { "PM" }
        )))
    }
    fn to_string(&mut self) -> Result<Value, Trap> {
        text_of(&self.values[0]).ok_or_else(|| self.mismatch())
    }
    fn length(&mut self) -> Result<Value, Trap> {
        let n = match &self.values[0] {
            Value::List(xs) => xs.len(),
            _ => self.text(0)?.encode_utf16().count(),
        };
        Ok(Value::Number(n as f64))
    }
    fn range(&mut self) -> Result<Value, Trap> {
        let n = self.number(0)?;
        if !n.is_finite() || n < 0.0 || n.fract() != 0.0 {
            return Err(Trap::RangeCount {
                pc: self.pc,
                non_finite: !n.is_finite(),
            });
        }
        self.step(n as usize)?;
        Ok(Value::list(
            (0..n as usize).map(|i| Value::Number(i as f64)).collect(),
        ))
    }
    fn encode_route_segment(&mut self) -> Result<Value, Trap> {
        let out = exact_route::encode_route_segment(self.text(0)?)
            .map_err(|_| Trap::PathParameter { pc: self.pc })?;
        self.bounded(out)
    }
    fn join(&mut self) -> Result<Value, Trap> {
        self.step(self.items(0)?.len())?;
        let separator = self.text(1)?;
        let mut result = String::new();
        for (i, v) in self.items(0)?.iter().enumerate() {
            let text = text_of(v).ok_or_else(|| self.mismatch())?;
            let sep = if i == 0 { "" } else { separator };
            if result
                .len()
                .saturating_add(sep.len())
                .saturating_add(text.text_len())
                > MAX_STRING
            {
                return Err(Trap::StringTooLong { pc: self.pc });
            }
            result.push_str(sep);
            result.push_str(text.text());
        }
        Ok(Value::str(&result))
    }
    fn slice(&mut self) -> Result<Value, Trap> {
        let (start, end) = (self.number(1)?, self.number(2)?);
        if let Value::List(xs) = &self.values[0] {
            let kept = lists::slice(xs, start, end);
            self.step(kept.len())?;
            keep_list(kept.to_vec(), self.pc)
        } else {
            Ok(Value::str(&strings::slice(self.text(0)?, start, end)))
        }
    }
    fn includes(&mut self) -> Result<Value, Trap> {
        if let Value::List(xs) = &self.values[0] {
            let at = lists::position(xs, &self.values[1]);
            self.step(at.map_or(xs.len(), |i| i + 1))?;
            Ok(Value::Bool(at.is_some()))
        } else {
            Ok(Value::Bool(self.text(0)?.contains(self.text(1)?)))
        }
    }
    fn parse_number(&mut self) -> Result<Value, Trap> {
        let parsed =
            exact_core::vm::decimal::finite_decimal(self.text(0)?.trim_matches(js_space), |s| {
                exact_num::parse_f64(s).ok()
            });
        Ok(parsed.map_or(Value::NONE, |n| Value::some(Value::Number(n))))
    }
    fn concat(&mut self) -> Result<Value, Trap> {
        self.step(self.items(0)?.len() + self.items(1)?.len())?;
        keep_list(lists::concat(self.items(0)?, self.items(1)?), self.pc)
    }
    fn at(&mut self) -> Result<Value, Trap> {
        let xs = self.items(0)?;
        let n = self.number(1)?;
        let i = if n.is_nan() { 0.0 } else { n.trunc() };
        let i = if i < 0.0 { xs.len() as f64 + i } else { i };
        Ok(if (0.0..xs.len() as f64).contains(&i) {
            Value::some(xs[i as usize].clone())
        } else {
            Value::NONE
        })
    }
    fn first(&mut self) -> Result<Value, Trap> {
        Ok(self
            .items(0)?
            .first()
            .cloned()
            .map_or(Value::NONE, Value::some))
    }
    fn max(&mut self) -> Result<Value, Trap> {
        Ok(Value::Number(extreme(
            self.number(0)?,
            self.number(1)?,
            true,
        )))
    }
    fn trim(&mut self) -> Result<Value, Trap> {
        Ok(Value::str(self.text(0)?.trim_matches(js_space)))
    }
    fn min(&mut self) -> Result<Value, Trap> {
        Ok(Value::Number(extreme(
            self.number(0)?,
            self.number(1)?,
            false,
        )))
    }
    fn floor(&mut self) -> Result<Value, Trap> {
        Ok(Value::Number(self.number(0)?.floor()))
    }
    fn is_empty(&mut self) -> Result<Value, Trap> {
        Ok(Value::Bool(match &self.values[0] {
            Value::List(xs) => xs.is_empty(),
            _ => self.text(0)?.is_empty(),
        }))
    }
    fn index_of(&mut self) -> Result<Value, Trap> {
        let n = if let Value::List(xs) = &self.values[0] {
            let index = lists::index_of(xs, &self.values[1]);
            self.step(index.map_or(xs.len(), |i| i + 1))?;
            index.map_or(-1.0, |i| i as f64)
        } else {
            strings::index_of(self.text(0)?, self.text(1)?)
        };
        Ok(Value::Number(n))
    }
    fn round(&mut self) -> Result<Value, Trap> {
        let n = self.number(0)?;
        let floor = n.floor();
        let result = if n - floor >= 0.5 { floor + 1.0 } else { floor };
        Ok(Value::Number(if result == 0.0 {
            0.0f64.copysign(n)
        } else {
            result
        }))
    }
    fn ceil(&mut self) -> Result<Value, Trap> {
        Ok(Value::Number(self.number(0)?.ceil()))
    }
    fn starts_with(&mut self) -> Result<Value, Trap> {
        Ok(Value::Bool(self.text(0)?.starts_with(self.text(1)?)))
    }
    fn replace_all(&mut self) -> Result<Value, Trap> {
        let result = strings::replace_all(self.text(0)?, self.text(1)?, self.text(2)?, MAX_STRING)
            .map_err(|_| Trap::StringTooLong { pc: self.pc })?;
        Ok(Value::str(&result))
    }
    fn sort_by(&mut self) -> Result<Value, Trap> {
        let descending = self.values[2].as_bool().ok_or_else(|| self.mismatch())?;
        let xs = lists::sort_by(self.items(0)?, self.items(1)?, descending)
            .ok_or_else(|| self.mismatch())?;
        keep_list(xs, self.pc)
    }
    fn split(&mut self) -> Result<Value, Trap> {
        self.step(strings::pieces(self.text(0)?, self.text(1)?))?;
        keep_list(
            strings::split(self.text(0)?, self.text(1)?)
                .into_iter()
                .map(Value::from)
                .collect(),
            self.pc,
        )
    }
    fn encode_uri_component(&mut self) -> Result<Value, Trap> {
        self.bounded(exact_route::encode_uri_component(self.text(0)?))
    }
    fn ends_with(&mut self) -> Result<Value, Trap> {
        Ok(Value::Bool(self.text(0)?.ends_with(self.text(1)?)))
    }
    fn flat(&mut self) -> Result<Value, Trap> {
        let xs = self.items(0)?;
        let n = lists::flat_len(xs).ok_or_else(|| self.mismatch())?;
        self.step(xs.len().saturating_add(n))?;
        keep_list(lists::flat(self.items(0)?), self.pc)
    }
    fn sum(&mut self) -> Result<Value, Trap> {
        self.step(self.items(0)?.len())?;
        Ok(Value::Number(
            lists::sum(self.items(0)?).ok_or_else(|| self.mismatch())?,
        ))
    }
}

fn extreme(a: f64, b: f64, max: bool) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a.total_cmp(&b).is_gt() == max {
        a
    } else {
        b
    }
}
