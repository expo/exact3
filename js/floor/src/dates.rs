//! Dates: a record under the realm's Date prototype holding its time
//! value; composing, decomposing, parsing and formatting are the core
//! built-ins crate's, the same functions `js/vm` calls. Local time is UTC,
//! as the default session's zone is, and the clock reads zero.
use crate::heap::*;
use crate::value::*;
use exact_js_builtins_core::{
    clip_date, compose_date, date_parts, format_date, full_year, parse_date, DateFormat,
};

type Run<T> = Result<T, V>;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}

impl Vm {
    unsafe fn time_slot(&mut self, d: V) -> Option<*mut V> {
        if !is_kind(d, K_OBJ) {
            return None;
        }
        let atom = self.atom(b"\0dateTime");
        self.own(d, atom).map(|(s, _, _)| s)
    }
    pub unsafe fn is_date(&mut self, d: V) -> bool {
        self.time_slot(d).is_some()
    }
    unsafe fn new_date(&mut self, time: f64) -> Run<V> {
        self.make_room(32)?;
        let proto = self.collection_proto(b"Date");
        let shape = self.root_shape(proto, K_OBJ, 4);
        let o = self.new_object(shape);
        let atom = self.atom(b"\0dateTime");
        self.add(o, atom, A_HIDDEN, dbl(clip_date(time)));
        Ok(o)
    }
    unsafe fn time_of(&mut self, this: V) -> Run<f64> {
        match self.time_slot(this) {
            Some(s) => Ok(to_f64(*s)),
            None => Err(self.type_error("a Date method on a value that is not a date")),
        }
    }
}

/// A time from components: year, month, then day to milliseconds.
unsafe fn components(vm: &mut Vm, args: *mut V, argc: usize) -> Run<f64> {
    let mut f = [f64::NAN, 0., 1., 0., 0., 0., 0.];
    for (i, slot) in f.iter_mut().enumerate().take(argc.min(7)) {
        *slot = vm.to_number(*args.add(i))?;
    }
    f[0] = full_year(f[0]);
    Ok(compose_date(f))
}
unsafe fn parse(vm: &mut Vm, v: V) -> Run<f64> {
    let text = vm.to_text(v)?;
    Ok(parse_date(&text).map_or(f64::NAN, |p| p.millis))
}
/// `new Date(...)`.
pub unsafe fn construct_date(vm: &mut Vm, args: *mut V, argc: usize) -> Run<V> {
    let time = match argc {
        0 => 0.0,
        1 => {
            let v = *args;
            if vm.is_date(v) {
                vm.time_of(v)?
            } else {
                let p = vm.primitive(v, false)?;
                if is_str(p) && kind_of(ptr(p)) == K_STR {
                    parse(vm, p)?
                } else {
                    vm.to_number(p)?
                }
            }
        }
        _ => components(vm, args, argc)?,
    };
    vm.new_date(time)
}
unsafe fn text(vm: &mut Vm, time: f64, format: DateFormat) -> Run<V> {
    match format_date(time, format) {
        Some(s) => {
            vm.make_room(4 + s.len() / 8)?;
            Ok(vm.new_string(s.as_bytes()))
        }
        None => Ok(vm.intern(b"Invalid Date")),
    }
}
/// `Date()` called: the clock's time as text.
pub unsafe fn date_call(vm: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    text(vm, 0.0, DateFormat::Local)
}
pub unsafe fn utc(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(dbl(clip_date(components(vm, args, argc)?)))
}
pub unsafe fn date_parse(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(dbl(parse(vm, arg(args, argc, 0))?))
}
pub unsafe fn get_time(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    Ok(num(vm.time_of(this)?))
}
unsafe fn part(vm: &mut Vm, this: V, k: usize) -> Run<V> {
    let t = vm.time_of(this)?;
    Ok(match date_parts(t) {
        None => dbl(f64::NAN),
        Some(p) if k == 7 => int(p.weekday as i32),
        Some(p) => num(p.fields[k] as f64),
    })
}
macro_rules! parts {
    ($($name:ident = $k:expr),*) => {
        $(pub unsafe fn $name(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
            part(vm, this, $k)
        })*
    };
}
parts!(
    full_year_of = 0,
    month = 1,
    day_of_month = 2,
    hours = 3,
    minutes = 4,
    seconds = 5,
    millis = 6,
    weekday = 7
);
pub unsafe fn timezone_offset(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let t = vm.time_of(this)?;
    Ok(if t.is_nan() { dbl(f64::NAN) } else { int(0) })
}
pub unsafe fn to_iso(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let t = vm.time_of(this)?;
    if t.is_nan() {
        return Err(vm.type_error("RangeError: an invalid date"));
    }
    text(vm, t, DateFormat::Iso)
}
pub unsafe fn to_json(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let t = vm.time_of(this)?;
    if !t.is_finite() {
        return Ok(NULL);
    }
    to_iso(vm, this, args, argc)
}
macro_rules! formats {
    ($($name:ident = $f:expr),*) => {
        $(pub unsafe fn $name(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
            let t = vm.time_of(this)?;
            text(vm, t, $f)
        })*
    };
}
formats!(
    to_string = DateFormat::Local,
    to_utc = DateFormat::Utc,
    to_date = DateFormat::Date,
    to_time = DateFormat::Time
);
pub unsafe fn set_time(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    vm.time_of(this)?;
    let t = clip_date(vm.to_number(arg(args, argc, 0))?);
    *vm.time_slot(this).unwrap() = dbl(t);
    Ok(num(t))
}

/// A setter of fields from `first` on, as many as it takes and is given.
unsafe fn set_fields(
    vm: &mut Vm,
    this: V,
    args: *mut V,
    argc: usize,
    first: usize,
    most: usize,
) -> Run<V> {
    let t = vm.time_of(this)?;
    let mut values = vec![];
    for i in 0..argc.min(most).max(1) {
        values.push(vm.to_number(arg(args, argc, i))?);
    }
    let base = if t.is_nan() {
        if first != 0 {
            return Ok(dbl(f64::NAN));
        }
        0.0
    } else {
        t
    };
    let Some(parts) = date_parts(base) else {
        return Ok(dbl(f64::NAN));
    };
    let mut fields = parts.fields.map(|f| f as f64);
    for (i, v) in values.into_iter().enumerate() {
        fields[first + i] = v;
    }
    let time = clip_date(compose_date(fields));
    *vm.time_slot(this).unwrap() = dbl(time);
    Ok(num(time))
}
macro_rules! setters {
    ($($name:ident = $first:expr, $most:expr),*) => {
        $(pub unsafe fn $name(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
            set_fields(vm, this, args, argc, $first, $most)
        })*
    };
}
setters!(
    set_full_year = 0,
    3,
    set_month = 1,
    2,
    set_date = 2,
    1,
    set_hours = 3,
    4,
    set_minutes = 4,
    3,
    set_seconds = 5,
    2,
    set_millis = 6,
    1
);
