use super::*;
use conversions::Hint;
use core_builtin::{arg, range};
use exact_js_builtins_core::{
    clip_date, compose_date, date_parts, format_date, full_year, parse_date, DateFormat,
    Operation as Op,
};
use heap::type_error;
use seam::Key;

impl Realm {
    fn date_now(&self) -> Run<f64> {
        self.allow_session_access()?;
        Ok(self.state.inputs.clock_ms as f64)
    }

    fn date_utc_zone(&self) -> Run<()> {
        self.allow_session_access()?;
        if matches!(self.state.inputs.time_zone.as_str(), "UTC" | "Etc/UTC") {
            Ok(())
        } else {
            Err(Refusal::new("DateTimeZone", "supply UTC for local Date operations").into())
        }
    }

    fn date_value(&self, object: V) -> Run<f64> {
        self.word(object, K::Date, 0)?
            .as_number()
            .ok_or_else(type_error)
    }

    fn date_parse_input(&mut self, value: V) -> Run<f64> {
        let len = self.state.heap.bytes(value)?.len();
        self.spend(len as u64)?;
        let Some(parsed) = parse_date(self.state.heap.bytes(value)?) else {
            return Ok(f64::NAN);
        };
        if parsed.local_time {
            self.date_utc_zone()?;
        }
        Ok(parsed.millis)
    }

    fn date_components(&mut self, args: &[V], host: &mut dyn Host) -> Run<f64> {
        let mut fields = [f64::NAN, 0., 1., 0., 0., 0., 0.];
        for (field, &value) in fields.iter_mut().zip(args) {
            self.spend(1)?;
            *field = self.to_number(value, host)?;
        }
        fields[0] = full_year(fields[0]);
        Ok(compose_date(fields))
    }

    pub(super) fn date_constructor(
        &mut self,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        if !construct {
            self.date_utc_zone()?;
            let now = self.date_now()?;
            return self.date_text(now, DateFormat::Local);
        }
        let time = match args {
            [] => self.date_now()?,
            &[value] if value.handle_id(K::Date).is_some() => self.date_value(value)?,
            &[value] => {
                let value = self.to_primitive(value, Hint::Default, host)?;
                if value.handle_id(K::String).is_some() {
                    self.date_parse_input(value)?
                } else {
                    self.to_number(value, host)?
                }
            }
            _ => {
                let time = self.date_components(args, host)?;
                self.date_utc_zone()?;
                time
            }
        };
        self.record(K::Date, &[V::number(clip_date(time))], None)
    }

    pub(super) fn date_static(&mut self, method: Op, args: &[V], host: &mut dyn Host) -> Run<V> {
        match method {
            Op::DateNow => self.date_now().map(V::number),
            Op::DateUTC => self
                .date_components(args, host)
                .map(|time| V::number(clip_date(time))),
            Op::Parse => {
                let text = self.to_string(arg(args, 0), host)?;
                self.date_parse_input(text).map(V::number)
            }
            _ => Err(type_error()),
        }
    }

    fn date_text(&mut self, time: f64, format: DateFormat) -> Run<V> {
        match format_date(time, format) {
            Some(text) => self.text(text.as_bytes()),
            None if matches!(format, DateFormat::Iso) => Err(range()),
            None => self.text(b"Invalid Date"),
        }
    }

    fn date_to_primitive(&mut self, receiver: V, hint: V, host: &mut dyn Host) -> Run<V> {
        if !receiver.is_object() || hint.handle_id(K::String).is_none() {
            return Err(type_error());
        }
        let hint = match self.state.heap.bytes(hint)? {
            b"default" | b"string" => Hint::String,
            b"number" => Hint::Number,
            _ => return Err(type_error()),
        };
        self.ordinary_to_primitive(receiver, hint, host)
    }

    fn date_to_json(&mut self, receiver: V, host: &mut dyn Host) -> Run<V> {
        let receiver = self.to_object(receiver)?;
        self.root(receiver)?;
        let primitive = self.to_primitive(receiver, Hint::Number, host)?;
        if primitive.as_number().is_some_and(|n| !n.is_finite()) {
            return Ok(V::NULL);
        }
        let method = self.get_value(receiver, Key::Name(b"toISOString"), host)?;
        self.callback(method, receiver, &[], host)
    }

    pub(super) fn date_method(
        &mut self,
        method: Op,
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        use Op::*;
        match method {
            DateToPrimitive => return self.date_to_primitive(recv, arg(args, 0), host),
            ToJSON => return self.date_to_json(recv, host),
            _ => {}
        }
        let time = self.date_value(recv)?;
        let format = match method {
            ToISOString => Option::Some(DateFormat::Iso),
            ToUTCString => Option::Some(DateFormat::Utc),
            ToDateString | ToLocaleDateString => Option::Some(DateFormat::Date),
            ToTimeString | ToLocaleTimeString => Option::Some(DateFormat::Time),
            ToString | ToLocaleString => Option::Some(DateFormat::Local),
            _ => None,
        };
        if let Option::Some(format) = format {
            if !matches!(format, DateFormat::Iso | DateFormat::Utc) {
                self.date_utc_zone()?;
            }
            return self.date_text(time, format);
        }
        let (field, local) = match method {
            ValueOf | GetTime => return Ok(V::number(time)),
            GetFullYear | GetYear => (0, true),
            GetUTCFullYear => (0, false),
            GetMonth => (1, true),
            GetUTCMonth => (1, false),
            GetDate => (2, true),
            GetUTCDate => (2, false),
            GetHours => (3, true),
            GetUTCHours => (3, false),
            GetMinutes => (4, true),
            GetUTCMinutes => (4, false),
            GetSeconds => (5, true),
            GetUTCSeconds => (5, false),
            GetMilliseconds => (6, true),
            GetUTCMilliseconds => (6, false),
            GetDay => (7, true),
            GetUTCDay => (7, false),
            GetTimezoneOffset => (0, true),
            _ => return self.date_set(method, recv, time, args, host),
        };
        // A local-time operation refuses outside UTC on every path, an
        // invalid date's included.
        if local {
            self.date_utc_zone()?;
        }
        let Option::Some(parts) = date_parts(time) else {
            return Ok(V::number(f64::NAN));
        };
        let number = match method {
            GetTimezoneOffset => 0,
            GetYear => parts.fields[0] - 1900,
            _ if field == 7 => parts.weekday as i64,
            _ => parts.fields[field],
        };
        Ok(V::number(number as f64))
    }

    fn date_set(
        &mut self,
        method: Op,
        recv: V,
        time: f64,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        use Op::*;
        let (first, end, local) = match method {
            SetTime => {
                let time = self.to_number(arg(args, 0), host)?;
                return self.put_date(recv, time);
            }
            SetFullYear => (0, 3, true),
            SetYear => (0, 1, true),
            SetUTCFullYear => (0, 3, false),
            SetMonth => (1, 3, true),
            SetUTCMonth => (1, 3, false),
            SetDate => (2, 3, true),
            SetUTCDate => (2, 3, false),
            SetHours => (3, 7, true),
            SetUTCHours => (3, 7, false),
            SetMinutes => (4, 7, true),
            SetUTCMinutes => (4, 7, false),
            SetSeconds => (5, 7, true),
            SetUTCSeconds => (5, 7, false),
            SetMilliseconds => (6, 7, true),
            SetUTCMilliseconds => (6, 7, false),
            _ => return Err(type_error()),
        };
        let mut fields = date_parts(time)
            .map(|parts| parts.fields.map(|n| n as f64))
            .unwrap_or([1970., 0., 1., 0., 0., 0., 0.]);
        let count = args.len().max(1).min(end - first);
        for (index, field) in fields[first..first + count].iter_mut().enumerate() {
            self.spend(1)?;
            *field = self.to_number(arg(args, index), host)?;
        }
        if local {
            self.date_utc_zone()?;
        }
        if time.is_nan() && first != 0 {
            return Ok(V::number(f64::NAN));
        }
        if method == SetYear {
            fields[0] = full_year(fields[0]);
        }
        self.put_date(recv, compose_date(fields))
    }

    fn put_date(&mut self, recv: V, time: f64) -> Run<V> {
        let value = V::number(clip_date(time));
        self.state.heap.set_word(recv, 0, value)?;
        Ok(value)
    }
}

#[cfg(test)]
#[path = "date_tests.rs"]
mod tests;
