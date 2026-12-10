//! Opt-in `icu4x` `BufferProvider` `Intl` carrier bridge (`--features intl`, LLP 1208 D5 Bar 3).
//!
//! Never links `compiled_data` or `icu_*_data`; reads an immutable `.postcard` blob via
//! [`exact_js_intl_catalogue::IntlCatalogue`]. Zero bytes are linked unless the `intl` feature
//! is explicitly opted into (P9).

use exact_js_api::RuntimeFault;
use exact_js_intl_catalogue::{
    CurrencyDisplay, DateTimeOptions, IntlCatalogue, ListKind, ListWidth, NumberNotation,
    NumberOptions, NumberStyle, PluralKind, RelativeNumeric, RelativeUnit, RelativeWidth,
    StyleLength,
};
use ibex_value::Value as JsValue;
use ibex_vm::array::{array_get, array_len};
use ibex_vm::cap_table::{CapCallback, CapSlot};
use ibex_vm::object::{alloc_object_with_proto, get_prop_result, put_own_prop_unchecked};
use ibex_vm::string::heap_string_to_rust;
use ibex_vm::{Vm, VmError};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

/// Five static prelude `HostCap` slots reserved for `globalThis.Intl` when an [`IntlProvider`]
/// is attached: `[NumberFormat, DateTimeFormat, PluralRules, ListFormat, RelativeTimeFormat]`.
pub(crate) const INTL_CAP_COUNT: usize = 5;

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

    pub fn validate_number_options(
        &self,
        locale: &str,
        options: &NumberOptions,
    ) -> Result<(), String> {
        self.catalogue
            .borrow_mut()
            .validate_number_options(locale, options)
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

fn read_str(vm: &Vm, val: JsValue) -> Option<String> {
    if val.is_string() {
        return val
            .as_ptr()
            .map(|p| unsafe { heap_string_to_rust(&vm.heap, p) });
    }
    None
}

fn read_locale_arg(vm: &Vm, args: &[JsValue]) -> String {
    match args.first().copied() {
        Some(v) if v.is_string() => read_str(vm, v).unwrap_or_else(|| "en-US".into()),
        Some(v) if v.is_object() => {
            if let Some(p) = v.as_ptr() {
                if array_len(vm, p) > 0 {
                    if let Some(s) = read_str(vm, array_get(vm, p, 0)) {
                        return s;
                    }
                }
            }
            "en-US".into()
        }
        _ => "en-US".into(),
    }
}

fn read_opt_str(vm: &mut Vm, opts: JsValue, key: &str) -> Result<Option<String>, JsValue> {
    if !opts.is_object() {
        return Ok(None);
    }
    let atom = vm.roots.atoms.intern(key);
    let val = get_prop_result(vm, opts, atom, None)?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    Ok(Some(
        read_str(vm, val).unwrap_or_else(|| vm.format_value(val)),
    ))
}

fn read_opt_bool(vm: &mut Vm, opts: JsValue, key: &str) -> Result<Option<bool>, JsValue> {
    if !opts.is_object() {
        return Ok(None);
    }
    let atom = vm.roots.atoms.intern(key);
    let val = get_prop_result(vm, opts, atom, None)?;
    if val.is_undefined() {
        return Ok(None);
    }
    let truthy = if let Some(b) = val.as_bool() {
        b
    } else if val.is_null() {
        false
    } else if let Some(n) = val.as_f64() {
        n != 0.0 && !n.is_nan()
    } else if let Some(s) = read_str(vm, val) {
        !s.is_empty()
    } else {
        true
    };
    Ok(Some(truthy))
}

fn read_opt_u8(vm: &mut Vm, opts: JsValue, key: &str) -> Result<Option<u8>, JsValue> {
    if !opts.is_object() {
        return Ok(None);
    }
    let atom = vm.roots.atoms.intern(key);
    let val = get_prop_result(vm, opts, atom, None)?;
    if val.is_undefined() {
        return Ok(None);
    }
    let n = val
        .as_f64()
        .ok_or_else(|| vm.make_range_error(&format!("invalid numeric option {key}")))?;
    if !n.is_finite() || !(0.0..=21.0).contains(&n) {
        return Err(vm.make_range_error(&format!("out-of-range option {key}")));
    }
    Ok(Some(n as u8))
}

fn parse_style_length(vm: &mut Vm, s: &str) -> Result<StyleLength, JsValue> {
    match s {
        "full" => Ok(StyleLength::Full),
        "long" => Ok(StyleLength::Long),
        "medium" => Ok(StyleLength::Medium),
        "short" => Ok(StyleLength::Short),
        other => Err(vm.make_range_error(&format!("unsupported Intl style: {other}"))),
    }
}

fn make_formatter_obj(vm: &mut Vm, method_name: &str, cb: CapCallback) -> Result<JsValue, JsValue> {
    let op = vm.roots.intrinsics.object_proto;
    let obj_ptr =
        alloc_object_with_proto(vm, op, 2).map_err(|_| vm.make_range_error("out of memory"))?;
    let r_obj = vm.push_root(JsValue::from_object(obj_ptr));
    let (fn_val, _) = vm
        .mint_host_cap(method_name, cb)
        .map_err(|_| vm.make_range_error("out of memory"))?;
    let atom = vm.roots.atoms.intern(method_name);
    let obj_live = vm.root_at(r_obj).as_ptr().unwrap();
    put_own_prop_unchecked(vm, obj_live, atom, fn_val)
        .map_err(|_| vm.make_range_error("out of memory"))?;
    let out = vm.root_at(r_obj);
    vm.pop_roots(r_obj);
    Ok(out)
}

fn parse_number_options(vm: &mut Vm, r_opts: usize) -> Result<NumberOptions, JsValue> {
    let notation = match read_opt_str(vm, vm.root_at(r_opts), "notation")?.as_deref() {
        None | Some("standard") => NumberNotation::Standard,
        Some("compact") => {
            match read_opt_str(vm, vm.root_at(r_opts), "compactDisplay")?.as_deref() {
                None | Some("short") => NumberNotation::CompactShort,
                Some("long") => NumberNotation::CompactLong,
                Some(other) => {
                    return Err(vm.make_range_error(&format!(
                        "unsupported NumberFormat compactDisplay: {other}"
                    )));
                }
            }
        }
        Some(other) => {
            return Err(vm.make_range_error(&format!("unsupported NumberFormat notation: {other}")));
        }
    };
    let style_str = read_opt_str(vm, vm.root_at(r_opts), "style")?;
    let style = match style_str.as_deref() {
        None | Some("decimal") => NumberStyle::Decimal,
        Some("percent") => NumberStyle::Percent,
        Some("currency") => {
            let code = read_opt_str(vm, vm.root_at(r_opts), "currency")?
                .ok_or_else(|| vm.make_type_error("currency code is required"))?;
            if !(code.len() == 3 && code.bytes().all(|b| b.is_ascii_alphabetic())) {
                return Err(vm.make_range_error(&format!("invalid ISO currency code: {code}")));
            }
            let display = match read_opt_str(vm, vm.root_at(r_opts), "currencyDisplay")?.as_deref()
            {
                None | Some("symbol") => CurrencyDisplay::Symbol,
                Some("narrowSymbol") => CurrencyDisplay::NarrowSymbol,
                Some("code") => CurrencyDisplay::Code,
                Some(other) => {
                    return Err(vm.make_range_error(&format!(
                        "unsupported NumberFormat currencyDisplay: {other}"
                    )));
                }
            };
            NumberStyle::Currency { code, display }
        }
        Some(other) => {
            return Err(vm.make_range_error(&format!("unsupported NumberFormat style: {other}")));
        }
    };
    let min_fraction_digits = read_opt_u8(vm, vm.root_at(r_opts), "minimumFractionDigits")?;
    let max_fraction_digits = read_opt_u8(vm, vm.root_at(r_opts), "maximumFractionDigits")?;
    if let (Some(min), Some(max)) = (min_fraction_digits, max_fraction_digits) {
        if min > max {
            return Err(
                vm.make_range_error("minimumFractionDigits cannot exceed maximumFractionDigits")
            );
        }
    }
    Ok(NumberOptions {
        style,
        notation,
        use_grouping: read_opt_bool(vm, vm.root_at(r_opts), "useGrouping")?.unwrap_or(true),
        min_fraction_digits,
        max_fraction_digits,
    })
}

fn make_number_format_ctor(provider: IntlProvider) -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
        let locale = read_locale_arg(vm, args);
        let opts_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
        let r_opts = vm.push_root(opts_val);
        let parsed = parse_number_options(vm, r_opts);
        vm.pop_roots(r_opts);
        let opts = parsed?;
        provider
            .validate_number_options(&locale, &opts)
            .map_err(|e| vm.make_range_error(&e))?;
        let prov = provider.clone();
        make_formatter_obj(
            vm,
            "format",
            Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                let raw = args.first().copied().unwrap_or(JsValue::NAN);
                let num = raw.as_f64().unwrap_or(f64::NAN);
                let formatted = prov
                    .format_number(&locale, &opts, num)
                    .map_err(|e| vm.make_range_error(&e))?;
                ibex_seam::intern_host_string(vm, &formatted)
                    .map_err(|_| vm.make_range_error("out of memory"))
            }),
        )
    })
}

fn make_datetime_format_ctor(provider: IntlProvider) -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
        let locale = read_locale_arg(vm, args);
        let opts_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
        let r_opts = vm.push_root(opts_val);
        let date_style = match read_opt_str(vm, vm.root_at(r_opts), "dateStyle")? {
            Some(s) => Some(parse_style_length(vm, &s)?),
            None => None,
        };
        let time_style = match read_opt_str(vm, vm.root_at(r_opts), "timeStyle")? {
            Some(s) => Some(parse_style_length(vm, &s)?),
            None => None,
        };
        let time_zone = read_opt_str(vm, vm.root_at(r_opts), "timeZone")?;
        vm.pop_roots(r_opts);
        let opts = DateTimeOptions {
            date_style: if date_style.is_none() && time_style.is_none() {
                Some(StyleLength::Medium)
            } else {
                date_style
            },
            time_style,
            time_zone,
        };
        let prov = provider.clone();
        make_formatter_obj(
            vm,
            "format",
            Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                let val = args.first().copied().unwrap_or(JsValue::UNDEFINED);
                let epoch_ms = if val.is_undefined() {
                    vm.host_env.now_epoch_ms()
                } else if let Some(n) = val.as_f64() {
                    if !n.is_finite() {
                        return Err(vm.make_range_error("Invalid time value"));
                    }
                    n.trunc() as i64
                } else if val.is_object() {
                    let atom = vm.roots.atoms.intern("getTime");
                    let get_time = get_prop_result(vm, val, atom, None)?;
                    let ms = vm.call_value(get_time, val, &[])?;
                    let n = ms.as_f64().unwrap_or(f64::NAN);
                    if !n.is_finite() {
                        return Err(vm.make_range_error("Invalid time value"));
                    }
                    n.trunc() as i64
                } else {
                    return Err(vm.make_range_error("Invalid time value"));
                };
                let formatted = prov
                    .format_datetime(&locale, &opts, epoch_ms)
                    .map_err(|e| vm.make_range_error(&e))?;
                ibex_seam::intern_host_string(vm, &formatted)
                    .map_err(|_| vm.make_range_error("out of memory"))
            }),
        )
    })
}

fn make_plural_rules_ctor(provider: IntlProvider) -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
        let locale = read_locale_arg(vm, args);
        let opts_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
        let r_opts = vm.push_root(opts_val);
        let kind = match read_opt_str(vm, vm.root_at(r_opts), "type")?.as_deref() {
            Some("ordinal") => PluralKind::Ordinal,
            None | Some("cardinal") => PluralKind::Cardinal,
            Some(other) => {
                vm.pop_roots(r_opts);
                return Err(vm.make_range_error(&format!("unsupported PluralRules type: {other}")));
            }
        };
        vm.pop_roots(r_opts);
        let prov = provider.clone();
        make_formatter_obj(
            vm,
            "select",
            Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                let num = args.first().and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
                let cat = prov
                    .select_plural(&locale, kind, num)
                    .map_err(|e| vm.make_range_error(&e))?;
                ibex_seam::intern_host_string(vm, cat)
                    .map_err(|_| vm.make_range_error("out of memory"))
            }),
        )
    })
}

fn make_list_format_ctor(provider: IntlProvider) -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
        let locale = read_locale_arg(vm, args);
        let opts_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
        let r_opts = vm.push_root(opts_val);
        let kind = match read_opt_str(vm, vm.root_at(r_opts), "type")?.as_deref() {
            None | Some("conjunction") => ListKind::Conjunction,
            Some("disjunction") => ListKind::Disjunction,
            Some("unit") => ListKind::Unit,
            Some(other) => {
                vm.pop_roots(r_opts);
                return Err(vm.make_range_error(&format!("unsupported ListFormat type: {other}")));
            }
        };
        let width = match read_opt_str(vm, vm.root_at(r_opts), "style")?.as_deref() {
            None | Some("long") => ListWidth::Long,
            Some("short") => ListWidth::Short,
            Some("narrow") => ListWidth::Narrow,
            Some(other) => {
                vm.pop_roots(r_opts);
                return Err(vm.make_range_error(&format!("unsupported ListFormat style: {other}")));
            }
        };
        vm.pop_roots(r_opts);
        let prov = provider.clone();
        make_formatter_obj(
            vm,
            "format",
            Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                let list_val = args.first().copied().unwrap_or(JsValue::UNDEFINED);
                let Some(ptr) = list_val.as_ptr().filter(|_| list_val.is_object()) else {
                    return Err(
                        vm.make_type_error("ListFormat.format requires an array of strings")
                    );
                };
                let len = array_len(vm, ptr);
                let mut owned = Vec::with_capacity(len);
                for i in 0..len {
                    let item = array_get(vm, ptr, i);
                    owned.push(read_str(vm, item).unwrap_or_else(|| vm.format_value(item)));
                }
                let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                let formatted = prov
                    .format_list(&locale, kind, width, &refs)
                    .map_err(|e| vm.make_range_error(&e))?;
                ibex_seam::intern_host_string(vm, &formatted)
                    .map_err(|_| vm.make_range_error("out of memory"))
            }),
        )
    })
}

fn make_relative_time_format_ctor(provider: IntlProvider) -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
        let locale = read_locale_arg(vm, args);
        let opts_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
        let r_opts = vm.push_root(opts_val);
        let width = match read_opt_str(vm, vm.root_at(r_opts), "style")?.as_deref() {
            None | Some("long") => RelativeWidth::Long,
            Some("short") => RelativeWidth::Short,
            Some("narrow") => RelativeWidth::Narrow,
            Some(other) => {
                vm.pop_roots(r_opts);
                return Err(
                    vm.make_range_error(&format!("unsupported RelativeTimeFormat style: {other}"))
                );
            }
        };
        let numeric = match read_opt_str(vm, vm.root_at(r_opts), "numeric")?.as_deref() {
            None | Some("always") => RelativeNumeric::Always,
            Some("auto") => RelativeNumeric::Auto,
            Some(other) => {
                vm.pop_roots(r_opts);
                return Err(vm.make_range_error(&format!(
                    "unsupported RelativeTimeFormat numeric: {other}"
                )));
            }
        };
        vm.pop_roots(r_opts);
        let prov = provider.clone();
        make_formatter_obj(
            vm,
            "format",
            Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
                let value = args.first().and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
                let unit_str = args
                    .get(1)
                    .and_then(|&v| read_str(vm, v))
                    .unwrap_or_default();
                let unit = match unit_str.as_str() {
                    "second" | "seconds" => RelativeUnit::Second,
                    "minute" | "minutes" => RelativeUnit::Minute,
                    "hour" | "hours" => RelativeUnit::Hour,
                    "day" | "days" => RelativeUnit::Day,
                    "week" | "weeks" => RelativeUnit::Week,
                    "month" | "months" => RelativeUnit::Month,
                    "quarter" | "quarters" => RelativeUnit::Quarter,
                    "year" | "years" => RelativeUnit::Year,
                    other => {
                        return Err(vm.make_range_error(&format!(
                            "unsupported RelativeTimeFormat unit: {other}"
                        )));
                    }
                };
                let formatted = prov
                    .format_relative_time(&locale, unit, width, numeric, value)
                    .map_err(|e| vm.make_range_error(&e))?;
                ibex_seam::intern_host_string(vm, &formatted)
                    .map_err(|_| vm.make_range_error("out of memory"))
            }),
        )
    })
}

/// Build the 5 per-turn `(CapSlot, CapCallback)` pairs backing `globalThis.Intl`.
pub(crate) fn build_intl_callbacks(
    provider: &IntlProvider,
    slots: &[CapSlot],
) -> Vec<(CapSlot, CapCallback)> {
    debug_assert_eq!(slots.len(), INTL_CAP_COUNT);
    vec![
        (slots[0], make_number_format_ctor(provider.clone())),
        (slots[1], make_datetime_format_ctor(provider.clone())),
        (slots[2], make_plural_rules_ctor(provider.clone())),
        (slots[3], make_list_format_ctor(provider.clone())),
        (slots[4], make_relative_time_format_ctor(provider.clone())),
    ]
}

/// How [`install_intl_globals`] backs its five `HostCap` slots.
pub(crate) enum IntlMode<'a> {
    /// Placeholders for `RealmTemplate` init probing, counted like the prelude's.
    Probe(Arc<AtomicU64>),
    /// Live `IntlProvider` callbacks for fresh `.ibc` evaluation.
    Live(&'a IntlProvider),
}

/// Install `globalThis.Intl` backed by the slots `mode` names.
pub(crate) fn install_intl_globals(
    vm: &mut Vm,
    mode: IntlMode<'_>,
) -> Result<Vec<CapSlot>, VmError> {
    let names = [
        "NumberFormat",
        "DateTimeFormat",
        "PluralRules",
        "ListFormat",
        "RelativeTimeFormat",
    ];
    let saved = vm.roots.handles.len();
    let mut slots = Vec::with_capacity(INTL_CAP_COUNT);
    let cbs: [CapCallback; INTL_CAP_COUNT] = match mode {
        IntlMode::Live(p) => [
            make_number_format_ctor(p.clone()),
            make_datetime_format_ctor(p.clone()),
            make_plural_rules_ctor(p.clone()),
            make_list_format_ctor(p.clone()),
            make_relative_time_format_ctor(p.clone()),
        ],
        IntlMode::Probe(calls) => std::array::from_fn(|_| crate::host::probe_cap(calls.clone())),
    };
    for (name, cb) in names.iter().zip(cbs) {
        let (val, slot) = vm.mint_host_cap(name, cb)?;
        vm.push_root(val);
        slots.push(slot);
    }
    let op = vm.roots.intrinsics.object_proto;
    let intl_ptr = alloc_object_with_proto(vm, op, 6).map_err(|_| VmError::OutOfMemory)?;
    let r_intl = vm.push_root(JsValue::from_object(intl_ptr));
    for (idx, name) in names.iter().enumerate() {
        let atom = vm.roots.atoms.intern(name);
        let i_ptr = vm.root_at(r_intl).as_ptr().unwrap();
        let fn_val = vm.root_at(saved + idx);
        put_own_prop_unchecked(vm, i_ptr, atom, fn_val).map_err(|_| VmError::OutOfMemory)?;
    }
    let intl_val = vm.root_at(r_intl);
    vm.set_global("Intl", intl_val)?;
    vm.pop_roots(saved);
    Ok(slots)
}
