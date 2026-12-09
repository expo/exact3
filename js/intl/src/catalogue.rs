//! Cross-platform ECMA-402 `Intl` catalogue over ONE `icu4x` `BufferProvider`
//! (`icu.postcard`; LLP 1198 D4).
//!
//! Caches resolved formatters by `(locale, options)` so repeated calls with
//! identical keys trigger 0 rebuilds (W10 counted cost law).

use crate::blob::PostcardBlobProvider;
use chrono::{Datelike, Offset, TimeZone as ChronoTzTrait, Timelike};
use chrono_tz::Tz;
use fixed_decimal::{Decimal, FloatPrecision, SignedRoundingMode, UnsignedRoundingMode};
use icu_calendar::Date;
use icu_casemap::CaseMapper;
use icu_datetime::fieldsets::enums::CompositeFieldSet;
use icu_datetime::fieldsets::{self, YMD};
use icu_datetime::input::{DateTime, Time, ZonedDateTime};
use icu_datetime::DateTimeFormatter;
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_decimal::{CompactDecimalFormatter, DecimalFormatter};
use icu_experimental::dimension::currency::formatter::CurrencyFormatter;
use icu_experimental::dimension::currency::options::CurrencyFormatterOptions;
use icu_experimental::dimension::currency::CurrencyType;
use icu_experimental::dimension::percent::formatter::PercentFormatter;
use icu_experimental::relativetime::options::Numeric as RtNumeric;
use icu_experimental::relativetime::{RelativeTimeFormatter, RelativeTimeFormatterOptions};
use icu_list::options::{ListFormatterOptions, ListLength};
use icu_list::ListFormatter;
use icu_locale_core::Locale;
use icu_plurals::{PluralCategory, PluralRules};
use icu_time::zone::{IanaParser, UtcOffset};
use std::collections::HashMap;
use writeable::Writeable;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NumberStyle {
    Decimal,
    Percent,
    Currency {
        code: String,
        display: CurrencyDisplay,
    },
    CompactShort,
    CompactLong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CurrencyDisplay {
    Symbol,
    NarrowSymbol,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NumberOptions {
    pub style: NumberStyle,
    pub use_grouping: bool,
    pub min_fraction_digits: Option<u8>,
    pub max_fraction_digits: Option<u8>,
}

impl Default for NumberOptions {
    fn default() -> Self {
        Self {
            style: NumberStyle::Decimal,
            use_grouping: true,
            min_fraction_digits: None,
            max_fraction_digits: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleLength {
    Full,
    Long,
    Medium,
    Short,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DateTimeOptions {
    pub date_style: Option<StyleLength>,
    pub time_style: Option<StyleLength>,
    pub time_zone: Option<String>,
}

impl Default for DateTimeOptions {
    fn default() -> Self {
        Self {
            date_style: Some(StyleLength::Medium),
            time_style: None,
            time_zone: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluralKind {
    Cardinal,
    Ordinal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListKind {
    Conjunction,
    Disjunction,
    Unit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListWidth {
    Long,
    Short,
    Narrow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelativeUnit {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelativeWidth {
    Long,
    Short,
    Narrow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RelativeNumeric {
    Always,
    Auto,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DateKey {
    locale: String,
    date_style: Option<StyleLength>,
    time_style: Option<StyleLength>,
    has_tz: bool,
}

enum CachedNumberFmt {
    Decimal(DecimalFormatter),
    Compact(CompactDecimalFormatter),
    Percent(PercentFormatter<DecimalFormatter>),
    Currency(CurrencyFormatter<DecimalFormatter>),
}

/// One unchanged cross-platform ECMA-402 catalogue reading a `.postcard` blob.
pub struct IntlCatalogue {
    provider: PostcardBlobProvider,
    iana: IanaParser,
    casemap: CaseMapper,
    numbers: HashMap<(String, NumberOptions), CachedNumberFmt>,
    datetimes: HashMap<DateKey, DateTimeFormatter<CompositeFieldSet>>,
    plurals: HashMap<(String, PluralKind), PluralRules>,
    lists: HashMap<(String, ListKind, ListWidth), ListFormatter>,
    relatives:
        HashMap<(String, RelativeUnit, RelativeWidth, RelativeNumeric), RelativeTimeFormatter>,
    formatter_builds: u64,
}

impl IntlCatalogue {
    /// Initialize from an immutable `icu.postcard` asset (all-locales or `app.json`-pruned).
    pub fn from_postcard(bytes: &[u8]) -> Result<Self, String> {
        let provider = PostcardBlobProvider::from_bytes(bytes)?;
        let iana = IanaParser::try_new_with_buffer_provider(&provider)
            .map_err(|e| format!("load IanaParser from icu.postcard: {e}"))?;
        let casemap = CaseMapper::try_new_with_buffer_provider(&provider)
            .map_err(|e| format!("load CaseMapper from icu.postcard: {e}"))?;
        Ok(Self {
            provider,
            iana,
            casemap,
            numbers: HashMap::new(),
            datetimes: HashMap::new(),
            plurals: HashMap::new(),
            lists: HashMap::new(),
            relatives: HashMap::new(),
            formatter_builds: 0,
        })
    }

    /// Counted W10 metric: total formatter constructions performed on cache misses.
    pub fn formatter_builds(&self) -> u64 {
        self.formatter_builds
    }

    /// Underlying `BufferProvider` for inspection or companion crates.
    pub fn provider(&self) -> &PostcardBlobProvider {
        &self.provider
    }

    pub fn format_number(
        &mut self,
        locale_tag: &str,
        options: &NumberOptions,
        value: f64,
    ) -> Result<String, String> {
        if !value.is_finite() {
            return Ok(if value.is_nan() {
                "NaN".into()
            } else if value.is_sign_negative() {
                "-∞".into()
            } else {
                "∞".into()
            });
        }
        let key = (locale_tag.to_string(), options.clone());
        if !self.numbers.contains_key(&key) {
            let locale = parse_locale(locale_tag)?;
            let built = self.build_number_formatter(&locale, options)?;
            self.numbers.insert(key.clone(), built);
            self.formatter_builds += 1;
        }
        let dec = f64_to_decimal(
            value,
            options.min_fraction_digits,
            options.max_fraction_digits,
        )?;
        let fmt = self.numbers.get(&key).expect("just inserted");
        Ok(match fmt {
            CachedNumberFmt::Decimal(f) => f.format_to_string(&dec),
            CachedNumberFmt::Compact(f) => f.format_to_string(&dec),
            CachedNumberFmt::Percent(f) => f.format(&dec).write_to_string().into_owned(),
            CachedNumberFmt::Currency(f) => {
                f.format_fixed_decimal(&dec).write_to_string().into_owned()
            }
        })
    }

    fn build_number_formatter(
        &self,
        locale: &Locale,
        options: &NumberOptions,
    ) -> Result<CachedNumberFmt, String> {
        let mut dec_opts = DecimalFormatterOptions::default();
        dec_opts.grouping_strategy = Some(if options.use_grouping {
            GroupingStrategy::Auto
        } else {
            GroupingStrategy::Never
        });
        match &options.style {
            NumberStyle::Decimal => {
                let f = DecimalFormatter::try_new_with_buffer_provider(
                    &self.provider,
                    locale.into(),
                    dec_opts,
                )
                .map_err(|e| format!("DecimalFormatter({locale}): {e}"))?;
                Ok(CachedNumberFmt::Decimal(f))
            }
            NumberStyle::CompactShort => {
                let f = CompactDecimalFormatter::try_new_short_with_buffer_provider(
                    &self.provider,
                    locale.into(),
                    Default::default(),
                )
                .map_err(|e| format!("CompactDecimalFormatter short({locale}): {e}"))?;
                Ok(CachedNumberFmt::Compact(f))
            }
            NumberStyle::CompactLong => {
                let f = CompactDecimalFormatter::try_new_long_with_buffer_provider(
                    &self.provider,
                    locale.into(),
                    Default::default(),
                )
                .map_err(|e| format!("CompactDecimalFormatter long({locale}): {e}"))?;
                Ok(CachedNumberFmt::Compact(f))
            }
            NumberStyle::Percent => {
                let f = PercentFormatter::try_new_with_buffer_provider(
                    &self.provider,
                    locale.into(),
                    Default::default(),
                )
                .map_err(|e| format!("PercentFormatter({locale}): {e}"))?;
                Ok(CachedNumberFmt::Percent(f))
            }
            NumberStyle::Currency { code, display } => {
                let ctype = CurrencyType::try_from_str(code)
                    .map_err(|e| format!("invalid ISO currency code `{code}`: {e}"))?;
                let opts = CurrencyFormatterOptions::default();
                let fmt = match display {
                    CurrencyDisplay::Symbol => {
                        CurrencyFormatter::try_new_symbol_with_buffer_provider(
                            &self.provider,
                            locale.into(),
                            ctype,
                            opts,
                        )
                    }
                    CurrencyDisplay::NarrowSymbol => {
                        CurrencyFormatter::try_new_symbol_narrow_with_buffer_provider(
                            &self.provider,
                            locale.into(),
                            ctype,
                            opts,
                        )
                    }
                    CurrencyDisplay::Code => CurrencyFormatter::try_new_code_with_buffer_provider(
                        &self.provider,
                        locale.into(),
                        ctype,
                        opts,
                    ),
                }
                .map_err(|e| format!("CurrencyFormatter({locale}, {code}): {e}"))?;
                Ok(CachedNumberFmt::Currency(fmt))
            }
        }
    }

    pub fn format_datetime(
        &mut self,
        locale_tag: &str,
        options: &DateTimeOptions,
        epoch_ms: i64,
    ) -> Result<String, String> {
        let tz_name = options.time_zone.as_deref().unwrap_or("UTC");
        let tz: Tz = tz_name
            .parse()
            .map_err(|_| format!("unknown IANA timeZone `{tz_name}`"))?;
        let secs = epoch_ms.div_euclid(1000);
        let nanos = (epoch_ms.rem_euclid(1000) as u32) * 1_000_000;
        let utc_dt = chrono::DateTime::from_timestamp(secs, nanos)
            .ok_or_else(|| format!("timestamp out of range: {epoch_ms}"))?;
        let local = tz.from_utc_datetime(&utc_dt.naive_utc());
        let offset_secs = local.offset().fix().local_minus_utc();

        let iso_date = Date::try_new_iso(local.year(), local.month() as u8, local.day() as u8)
            .map_err(|e| format!("invalid calendar date: {e}"))?;
        let icu_time = Time::try_new(
            local.hour() as u8,
            local.minute() as u8,
            local.second() as u8,
            0,
        )
        .map_err(|e| format!("invalid time: {e}"))?;

        let has_tz = options.time_zone.is_some() && options.time_style.is_some();
        let key = DateKey {
            locale: locale_tag.to_string(),
            date_style: options.date_style,
            time_style: options.time_style,
            has_tz,
        };
        if !self.datetimes.contains_key(&key) {
            let locale = parse_locale(locale_tag)?;
            let fset = build_fieldset(options.date_style, options.time_style, has_tz);
            let dtf = DateTimeFormatter::try_new_with_buffer_provider(
                &self.provider,
                locale.into(),
                fset,
            )
            .map_err(|e| format!("DateTimeFormatter({locale_tag}): {e}"))?;
            self.datetimes.insert(key.clone(), dtf);
            self.formatter_builds += 1;
        }
        let dtf = self.datetimes.get(&key).expect("just inserted");
        let bcp47_tz = self.iana.as_borrowed().parse(tz_name);
        let utc_off = UtcOffset::try_from_seconds(offset_secs)
            .map_err(|e| format!("invalid UTC offset {offset_secs}: {e}"))?;
        let zone_info = bcp47_tz.with_offset(Some(utc_off)).at_date_time(DateTime {
            date: iso_date,
            time: icu_time,
        });
        let zdt = ZonedDateTime {
            date: iso_date.to_any(),
            time: icu_time,
            zone: zone_info,
        };
        Ok(dtf.format(&zdt).write_to_string().into_owned())
    }

    pub fn select_plural(
        &mut self,
        locale_tag: &str,
        kind: PluralKind,
        value: f64,
    ) -> Result<&'static str, String> {
        let key = (locale_tag.to_string(), kind);
        if !self.plurals.contains_key(&key) {
            let locale = parse_locale(locale_tag)?;
            let rules = match kind {
                PluralKind::Cardinal => PluralRules::try_new_cardinal_with_buffer_provider(
                    &self.provider,
                    locale.into(),
                ),
                PluralKind::Ordinal => {
                    PluralRules::try_new_ordinal_with_buffer_provider(&self.provider, locale.into())
                }
            }
            .map_err(|e| format!("PluralRules({locale_tag}): {e}"))?;
            self.plurals.insert(key.clone(), rules);
            self.formatter_builds += 1;
        }
        let rules = self.plurals.get(&key).expect("just inserted");
        let dec = f64_to_decimal(value, None, None)?;
        let cat = rules.category_for(&dec);
        Ok(match cat {
            PluralCategory::Zero => "zero",
            PluralCategory::One => "one",
            PluralCategory::Two => "two",
            PluralCategory::Few => "few",
            PluralCategory::Many => "many",
            PluralCategory::Other => "other",
        })
    }

    pub fn format_list(
        &mut self,
        locale_tag: &str,
        kind: ListKind,
        width: ListWidth,
        items: &[&str],
    ) -> Result<String, String> {
        let key = (locale_tag.to_string(), kind, width);
        if !self.lists.contains_key(&key) {
            let locale = parse_locale(locale_tag)?;
            let opts = ListFormatterOptions::default().with_length(match width {
                ListWidth::Long => ListLength::Wide,
                ListWidth::Short => ListLength::Short,
                ListWidth::Narrow => ListLength::Narrow,
            });
            let lf = match kind {
                ListKind::Conjunction => ListFormatter::try_new_and_with_buffer_provider(
                    &self.provider,
                    locale.into(),
                    opts,
                ),
                ListKind::Disjunction => ListFormatter::try_new_or_with_buffer_provider(
                    &self.provider,
                    locale.into(),
                    opts,
                ),
                ListKind::Unit => ListFormatter::try_new_unit_with_buffer_provider(
                    &self.provider,
                    locale.into(),
                    opts,
                ),
            }
            .map_err(|e| format!("ListFormatter({locale_tag}): {e}"))?;
            self.lists.insert(key.clone(), lf);
            self.formatter_builds += 1;
        }
        let lf = self.lists.get(&key).expect("just inserted");
        Ok(lf
            .format(items.iter().copied())
            .write_to_string()
            .into_owned())
    }

    pub fn format_relative_time(
        &mut self,
        locale_tag: &str,
        unit: RelativeUnit,
        width: RelativeWidth,
        numeric: RelativeNumeric,
        value: f64,
    ) -> Result<String, String> {
        let key = (locale_tag.to_string(), unit, width, numeric);
        if !self.relatives.contains_key(&key) {
            let locale = parse_locale(locale_tag)?;
            let mut opts = RelativeTimeFormatterOptions::default();
            opts.numeric = match numeric {
                RelativeNumeric::Always => Some(RtNumeric::Always),
                RelativeNumeric::Auto => Some(RtNumeric::Auto),
            };
            let rtf = build_relative_formatter(&self.provider, &locale, unit, width, opts)?;
            self.relatives.insert(key.clone(), rtf);
            self.formatter_builds += 1;
        }
        let rtf = self.relatives.get(&key).expect("just inserted");
        let dec = f64_to_decimal(value, None, None)?;
        Ok(rtf.format(dec).write_to_string().into_owned())
    }

    pub fn to_locale_upper_case(&self, locale_tag: &str, text: &str) -> Result<String, String> {
        let locale = parse_locale(locale_tag)?;
        Ok(self
            .casemap
            .as_borrowed()
            .uppercase_to_string(text, &locale.id)
            .into_owned())
    }

    pub fn to_locale_lower_case(&self, locale_tag: &str, text: &str) -> Result<String, String> {
        let locale = parse_locale(locale_tag)?;
        Ok(self
            .casemap
            .as_borrowed()
            .lowercase_to_string(text, &locale.id)
            .into_owned())
    }
}

fn parse_locale(tag: &str) -> Result<Locale, String> {
    tag.parse::<Locale>()
        .map_err(|e| format!("invalid BCP 47 locale `{tag}`: {e}"))
}

fn f64_to_decimal(
    value: f64,
    min_frac: Option<u8>,
    max_frac: Option<u8>,
) -> Result<Decimal, String> {
    let mut dec = Decimal::try_from_f64(value, FloatPrecision::RoundTrip)
        .map_err(|e| format!("invalid decimal {value}: {e}"))?;
    if let Some(max) = max_frac {
        dec.round_with_mode(
            -(max as i16),
            SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand),
        );
    }
    if let Some(min) = min_frac {
        dec.pad_end(-(min as i16));
    }
    Ok(dec)
}

fn build_fieldset(
    date_style: Option<StyleLength>,
    time_style: Option<StyleLength>,
    with_tz: bool,
) -> CompositeFieldSet {
    use icu_datetime::fieldsets::enums::{
        DateAndTimeFieldSet, DateFieldSet, TimeFieldSet, ZoneFieldSet,
    };
    match (date_style, time_style, with_tz) {
        (Some(d), None, _) => {
            let ds = match d {
                StyleLength::Full => DateFieldSet::YMDE(fieldsets::YMDE::long()),
                StyleLength::Long => DateFieldSet::YMD(YMD::long()),
                StyleLength::Medium => DateFieldSet::YMD(YMD::medium()),
                StyleLength::Short => DateFieldSet::YMD(YMD::short()),
            };
            CompositeFieldSet::Date(ds)
        }
        (None, Some(t), false) => {
            let ts = match t {
                StyleLength::Full | StyleLength::Long | StyleLength::Medium => {
                    TimeFieldSet::T(fieldsets::T::medium())
                }
                StyleLength::Short => TimeFieldSet::T(fieldsets::T::short()),
            };
            CompositeFieldSet::Time(ts)
        }
        (None, Some(t), true) => {
            let ts = match t {
                StyleLength::Full | StyleLength::Long | StyleLength::Medium => {
                    fieldsets::T::medium().with_zone(fieldsets::zone::SpecificShort)
                }
                StyleLength::Short => {
                    fieldsets::T::short().with_zone(fieldsets::zone::SpecificShort)
                }
            };
            CompositeFieldSet::TimeZone(ts.into_enums())
        }
        (Some(d), Some(t), false) => {
            let ymd = match d {
                StyleLength::Full | StyleLength::Long => YMD::long(),
                StyleLength::Medium => YMD::medium(),
                StyleLength::Short => YMD::short(),
            };
            let dt = match t {
                StyleLength::Full | StyleLength::Long | StyleLength::Medium => {
                    DateAndTimeFieldSet::YMDT(ymd.with_time_hms())
                }
                StyleLength::Short => DateAndTimeFieldSet::YMDT(ymd.with_time_hm()),
            };
            CompositeFieldSet::DateTime(dt)
        }
        (Some(d), Some(t), true) => {
            let ymd = match d {
                StyleLength::Full | StyleLength::Long => YMD::long(),
                StyleLength::Medium => YMD::medium(),
                StyleLength::Short => YMD::short(),
            };
            let zdt = match t {
                StyleLength::Full | StyleLength::Long | StyleLength::Medium => ymd
                    .with_time_hms()
                    .with_zone(fieldsets::zone::SpecificShort),
                StyleLength::Short => ymd.with_time_hm().with_zone(fieldsets::zone::SpecificShort),
            };
            CompositeFieldSet::DateTimeZone(zdt.into_enums())
        }
        (None, None, true) => {
            CompositeFieldSet::Zone(ZoneFieldSet::SpecificShort(fieldsets::zone::SpecificShort))
        }
        (None, None, false) => CompositeFieldSet::Date(DateFieldSet::YMD(YMD::medium())),
    }
}

fn build_relative_formatter(
    provider: &PostcardBlobProvider,
    locale: &Locale,
    unit: RelativeUnit,
    width: RelativeWidth,
    opts: RelativeTimeFormatterOptions,
) -> Result<RelativeTimeFormatter, String> {
    let prefs = locale.into();
    let res = match (unit, width) {
        (RelativeUnit::Second, RelativeWidth::Long) => {
            RelativeTimeFormatter::try_new_long_second_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Second, RelativeWidth::Short) => {
            RelativeTimeFormatter::try_new_short_second_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Second, RelativeWidth::Narrow) => {
            RelativeTimeFormatter::try_new_narrow_second_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Minute, RelativeWidth::Long) => {
            RelativeTimeFormatter::try_new_long_minute_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Minute, RelativeWidth::Short) => {
            RelativeTimeFormatter::try_new_short_minute_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Minute, RelativeWidth::Narrow) => {
            RelativeTimeFormatter::try_new_narrow_minute_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Hour, RelativeWidth::Long) => {
            RelativeTimeFormatter::try_new_long_hour_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Hour, RelativeWidth::Short) => {
            RelativeTimeFormatter::try_new_short_hour_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Hour, RelativeWidth::Narrow) => {
            RelativeTimeFormatter::try_new_narrow_hour_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Day, RelativeWidth::Long) => {
            RelativeTimeFormatter::try_new_long_day_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Day, RelativeWidth::Short) => {
            RelativeTimeFormatter::try_new_short_day_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Day, RelativeWidth::Narrow) => {
            RelativeTimeFormatter::try_new_narrow_day_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Week, RelativeWidth::Long) => {
            RelativeTimeFormatter::try_new_long_week_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Week, RelativeWidth::Short) => {
            RelativeTimeFormatter::try_new_short_week_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Week, RelativeWidth::Narrow) => {
            RelativeTimeFormatter::try_new_narrow_week_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Month, RelativeWidth::Long) => {
            RelativeTimeFormatter::try_new_long_month_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Month, RelativeWidth::Short) => {
            RelativeTimeFormatter::try_new_short_month_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Month, RelativeWidth::Narrow) => {
            RelativeTimeFormatter::try_new_narrow_month_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Quarter, RelativeWidth::Long) => {
            RelativeTimeFormatter::try_new_long_quarter_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Quarter, RelativeWidth::Short) => {
            RelativeTimeFormatter::try_new_short_quarter_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Quarter, RelativeWidth::Narrow) => {
            RelativeTimeFormatter::try_new_narrow_quarter_with_buffer_provider(
                provider, prefs, opts,
            )
        }
        (RelativeUnit::Year, RelativeWidth::Long) => {
            RelativeTimeFormatter::try_new_long_year_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Year, RelativeWidth::Short) => {
            RelativeTimeFormatter::try_new_short_year_with_buffer_provider(provider, prefs, opts)
        }
        (RelativeUnit::Year, RelativeWidth::Narrow) => {
            RelativeTimeFormatter::try_new_narrow_year_with_buffer_provider(provider, prefs, opts)
        }
    };
    res.map_err(|e| format!("RelativeTimeFormatter({locale}): {e}"))
}
