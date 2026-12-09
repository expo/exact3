//! Build-time `.postcard` packer and `app.json` `locales` pruner for
//! `exact-js-intl-catalogue` (`icu.postcard`) and `exact-js-intl-collator`
//! (`icu-collator.postcard`; LLP 1198 D4).
//!
//! Never linked into app binaries: serializes `icu4x` 2.4 CLDR markers into
//! deterministic, payload-deduplicated `.postcard` assets. Passing `locales: None`
//! produces the default all-locales asset (all world locales + all CLDR calendars
//! reachable via `-u-ca-` + IANA time zones); passing `locales: Some(&["en-US"])`
//! prunes to the declared locales and their CLDR fallback parents.

extern crate alloc;

use exact_js_intl_catalogue::BlobBuilder;
use icu_locale_core::Locale;
use icu_locale_fallback::LocaleFallbacker;
use icu_provider::prelude::*;
use serde::Serialize;
use std::collections::BTreeSet;

/// Synthetic `icu` module namespace expected by `icu_*_data` baked macros.
mod icu {
    pub use icu_calendar as calendar;
    pub use icu_casemap as casemap;
    pub use icu_collator as collator;
    pub use icu_collections as collections;
    pub use icu_datetime as datetime;
    pub use icu_decimal as decimal;
    pub use icu_experimental as experimental;
    pub use icu_list as list;
    pub mod locale {
        pub use icu_locale_fallback as fallback;
    }
    pub use icu_normalizer as normalizer;
    pub use icu_plurals as plurals;
    pub use icu_time as time;
}

macro_rules! baked_provider {
    (
        $mod_name:ident,
        $data_crate:ident,
        $ty:ident,
        singletons: [ $($s:ident),* $(,)? ],
        iterable: [ $($m:ident),* $(,)? ]
    ) => {
        mod $mod_name {
            #[allow(unused_imports)]
            use super::{alloc, icu};
            #[allow(unused_imports)]
            use $data_crate::*;
            pub struct $ty;
            make_provider!($ty);
            $( $s!($ty); )*
            $( $m!($ty, ITER); )*
        }
    };
}

baked_provider!(
    baked_fallback,
    icu_locale_fallback_data,
    FallbackBaked,
    singletons: [
        impl_locale_likely_subtags_language_v1,
        impl_locale_parents_v1,
    ],
    iterable: []
);

baked_provider!(
    baked_decimal,
    icu_decimal_data,
    DecimalBaked,
    singletons: [],
    iterable: [
        impl_decimal_symbols_v1,
        impl_decimal_digits_v1,
        impl_decimal_compact_short_v1,
        impl_decimal_compact_long_v1,
    ]
);

baked_provider!(
    baked_experimental,
    icu_experimental_data,
    ExperimentalBaked,
    singletons: [impl_currency_fractions_v1],
    iterable: [
        impl_decimal_percent_v1,
        impl_currency_essentials_v1,
        impl_currency_symbols_v1,
        impl_currency_decimal_symbols_v1,
        impl_currency_patterns_data_v1,
        impl_datetime_relative_second_long_v1,
        impl_datetime_relative_second_short_v1,
        impl_datetime_relative_second_narrow_v1,
        impl_datetime_relative_minute_long_v1,
        impl_datetime_relative_minute_short_v1,
        impl_datetime_relative_minute_narrow_v1,
        impl_datetime_relative_hour_long_v1,
        impl_datetime_relative_hour_short_v1,
        impl_datetime_relative_hour_narrow_v1,
        impl_datetime_relative_day_long_v1,
        impl_datetime_relative_day_short_v1,
        impl_datetime_relative_day_narrow_v1,
        impl_datetime_relative_week_long_v1,
        impl_datetime_relative_week_short_v1,
        impl_datetime_relative_week_narrow_v1,
        impl_datetime_relative_month_long_v1,
        impl_datetime_relative_month_short_v1,
        impl_datetime_relative_month_narrow_v1,
        impl_datetime_relative_quarter_long_v1,
        impl_datetime_relative_quarter_short_v1,
        impl_datetime_relative_quarter_narrow_v1,
        impl_datetime_relative_year_long_v1,
        impl_datetime_relative_year_short_v1,
        impl_datetime_relative_year_narrow_v1,
    ]
);

baked_provider!(
    baked_plurals,
    icu_plurals_data,
    PluralsBaked,
    singletons: [],
    iterable: [impl_plurals_cardinal_v1, impl_plurals_ordinal_v1]
);

baked_provider!(
    baked_list,
    icu_list_data,
    ListBaked,
    singletons: [],
    iterable: [impl_list_and_v1, impl_list_or_v1, impl_list_unit_v1]
);

baked_provider!(
    baked_casemap,
    icu_casemap_data,
    CasemapBaked,
    singletons: [impl_case_map_v1, impl_case_map_unfold_v1],
    iterable: []
);

baked_provider!(
    baked_calendar,
    icu_calendar_data,
    CalendarBaked,
    singletons: [impl_calendar_japanese_modern_v1],
    iterable: [impl_calendar_preferred_v1, impl_calendar_week_v1]
);

baked_provider!(
    baked_time,
    icu_time_data,
    TimeBaked,
    singletons: [
        impl_timezone_identifiers_iana_core_v1,
        impl_timezone_identifiers_iana_extended_v1,
        impl_timezone_periods_v1,
    ],
    iterable: []
);

baked_provider!(
    baked_datetime,
    icu_datetime_data,
    DateTimeBaked,
    singletons: [],
    iterable: [
        impl_timezone_names_essentials_v1,
        impl_timezone_names_specific_short_v1,
        impl_datetime_patterns_glue_v1,
        impl_datetime_patterns_time_v1,
        impl_datetime_names_weekday_v1,
        impl_datetime_names_dayperiod_v1,
        impl_datetime_names_year_buddhist_v1,
        impl_datetime_names_year_chinese_v1,
        impl_datetime_names_year_coptic_v1,
        impl_datetime_names_year_dangi_v1,
        impl_datetime_names_year_ethiopian_v1,
        impl_datetime_names_year_gregorian_v1,
        impl_datetime_names_year_hebrew_v1,
        impl_datetime_names_year_indian_v1,
        impl_datetime_names_year_hijri_v1,
        impl_datetime_names_year_japanese_v1,
        impl_datetime_names_year_persian_v1,
        impl_datetime_names_year_roc_v1,
        impl_datetime_names_month_buddhist_v1,
        impl_datetime_names_month_chinese_v1,
        impl_datetime_names_month_coptic_v1,
        impl_datetime_names_month_dangi_v1,
        impl_datetime_names_month_ethiopian_v1,
        impl_datetime_names_month_gregorian_v1,
        impl_datetime_names_month_hebrew_v1,
        impl_datetime_names_month_indian_v1,
        impl_datetime_names_month_hijri_v1,
        impl_datetime_names_month_japanese_v1,
        impl_datetime_names_month_persian_v1,
        impl_datetime_names_month_roc_v1,
        impl_datetime_patterns_date_buddhist_v1,
        impl_datetime_patterns_date_chinese_v1,
        impl_datetime_patterns_date_coptic_v1,
        impl_datetime_patterns_date_dangi_v1,
        impl_datetime_patterns_date_ethiopian_v1,
        impl_datetime_patterns_date_gregorian_v1,
        impl_datetime_patterns_date_hebrew_v1,
        impl_datetime_patterns_date_indian_v1,
        impl_datetime_patterns_date_hijri_v1,
        impl_datetime_patterns_date_japanese_v1,
        impl_datetime_patterns_date_persian_v1,
        impl_datetime_patterns_date_roc_v1,
    ]
);

baked_provider!(
    baked_normalizer,
    icu_normalizer_data,
    NormalizerBaked,
    singletons: [
        impl_normalizer_nfd_data_v1,
        impl_normalizer_nfd_supplement_v1,
        impl_normalizer_nfd_tables_v1,
    ],
    iterable: []
);

baked_provider!(
    baked_collator,
    icu_collator_data,
    CollatorBaked,
    singletons: [
        impl_collation_root_v1,
        impl_collation_jamo_v1,
        impl_collation_special_primaries_v1,
    ],
    iterable: [
        impl_collation_tailoring_v1,
        impl_collation_diacritics_v1,
        impl_collation_metadata_v1,
        impl_collation_reordering_v1,
    ]
);

/// Pruning specification mirroring `app.json`'s optional `locales` / `calendars` fields.
#[derive(Clone, Debug, Default)]
pub struct PackFilter<'a> {
    /// `None` => default all world locales; `Some(&["en-US", ...])` => prune to closure.
    pub locales: Option<&'a [&'a str]>,
    /// `None` => all CLDR calendars reachable via `-u-ca-`; `Some(&["gregory"])` => prune calendars.
    pub calendars: Option<&'a [&'a str]>,
}

fn expand_locale_closure(locales: &[&str]) -> Result<BTreeSet<String>, String> {
    let fb = LocaleFallbacker::new();
    let cfg_lang = fb.for_config(icu_provider::fallback::LocaleFallbackConfig::default());
    let mut keep = BTreeSet::new();
    keep.insert("und".to_string());
    for raw in locales {
        let loc: Locale = raw
            .parse()
            .map_err(|e| format!("invalid app.json locale `{raw}`: {e}"))?;
        let dl = DataLocale::from(&loc);
        let mut iter = cfg_lang.fallback_for(dl);
        loop {
            let s = iter.get().to_string();
            keep.insert(s);
            if iter.get().is_unknown() {
                break;
            }
            iter.step();
        }
    }
    Ok(keep)
}

fn pack_singleton<M, P>(builder: &mut BlobBuilder, provider: &P) -> Result<(), String>
where
    M: DataMarker,
    for<'a> <M::DataStruct as yoke::Yokeable<'a>>::Output: Serialize,
    P: DataProvider<M>,
{
    let resp = provider
        .load(DataRequest::default())
        .map_err(|e| format!("load singleton {}: {e}", M::INFO.id.name()))?;
    let bytes = postcard::to_allocvec(resp.payload.get())
        .map_err(|e| format!("serialize {}: {e}", M::INFO.id.name()))?;
    builder.insert_entry(M::INFO, resp.metadata.checksum, "", "", bytes);
    Ok(())
}

fn pack_marker<M, P>(
    builder: &mut BlobBuilder,
    provider: &P,
    allowed_locales: Option<&BTreeSet<String>>,
) -> Result<(), String>
where
    M: DataMarker,
    for<'a> <M::DataStruct as yoke::Yokeable<'a>>::Output: Serialize,
    P: DataProvider<M> + IterableDataProvider<M>,
{
    builder.register_marker(M::INFO);
    let ids = provider
        .iter_ids()
        .map_err(|e| format!("iter {}: {e}", M::INFO.id.name()))?;
    for id in ids {
        let loc_str = id.locale.to_string();
        if let Some(keep) = allowed_locales {
            if !keep.contains(&loc_str) {
                continue;
            }
        }
        let resp = provider
            .load(DataRequest {
                id: id.as_borrowed(),
                ..Default::default()
            })
            .map_err(|e| format!("load {} ({loc_str}): {e}", M::INFO.id.name()))?;
        let bytes = postcard::to_allocvec(resp.payload.get())
            .map_err(|e| format!("serialize {} ({loc_str}): {e}", M::INFO.id.name()))?;
        builder.insert_entry(
            M::INFO,
            resp.metadata.checksum,
            &loc_str,
            id.marker_attributes.as_str(),
            bytes,
        );
    }
    Ok(())
}

/// Pack `icu.postcard` for `exact-js-intl-catalogue`.
pub fn pack_base(filter: &PackFilter<'_>) -> Result<Vec<u8>, String> {
    let allowed = match filter.locales {
        Some(list) => Some(expand_locale_closure(list)?),
        None => None,
    };
    let allow_cal = |name: &str| -> bool {
        match filter.calendars {
            None => true,
            Some(cals) => cals.iter().any(|c| c.eq_ignore_ascii_case(name)),
        }
    };

    let mut b = BlobBuilder::new();
    let keep = allowed.as_ref();

    // Locale fallback tables (singletons)
    let pf = &baked_fallback::FallbackBaked;
    pack_singleton::<icu_locale_fallback::provider::LocaleLikelySubtagsLanguageV1, _>(&mut b, pf)?;
    pack_singleton::<icu_locale_fallback::provider::LocaleParentsV1, _>(&mut b, pf)?;

    // Numbers: decimal, digits (attribute-keyed by numbering system -> keep all), compact
    let pd = &baked_decimal::DecimalBaked;
    pack_marker::<icu_decimal::provider::DecimalSymbolsV1, _>(&mut b, pd, keep)?;
    pack_marker::<icu_decimal::provider::DecimalDigitsV1, _>(&mut b, pd, None)?;
    pack_marker::<icu_decimal::provider::DecimalCompactShortV1, _>(&mut b, pd, keep)?;
    pack_marker::<icu_decimal::provider::DecimalCompactLongV1, _>(&mut b, pd, keep)?;

    // Percent, currency (symbol/narrow/code), and relative time
    let pe = &baked_experimental::ExperimentalBaked;
    pack_marker::<icu_experimental::dimension::provider::percent::DecimalPercentV1, _>(
        &mut b, pe, keep,
    )?;
    pack_marker::<
        icu_experimental::dimension::provider::currency::essentials::CurrencyEssentialsV1,
        _,
    >(&mut b, pe, keep)?;
    pack_marker::<icu_experimental::dimension::provider::currency::symbols::CurrencySymbolsV1, _>(
        &mut b, pe, keep,
    )?;
    pack_marker::<
        icu_experimental::dimension::provider::currency::symbols::CurrencyDecimalSymbolsV1,
        _,
    >(&mut b, pe, keep)?;
    pack_marker::<
        icu_experimental::dimension::provider::currency::patterns::CurrencyPatternsDataV1,
        _,
    >(&mut b, pe, keep)?;
    pack_singleton::<
        icu_experimental::dimension::provider::currency::fractions::CurrencyFractionsV1,
        _,
    >(&mut b, pe)?;

    {
        use icu_experimental::relativetime::provider::*;
        pack_marker::<DatetimeRelativeSecondLongV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeSecondShortV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeSecondNarrowV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeMinuteLongV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeMinuteShortV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeMinuteNarrowV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeHourLongV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeHourShortV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeHourNarrowV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeDayLongV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeDayShortV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeDayNarrowV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeWeekLongV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeWeekShortV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeWeekNarrowV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeMonthLongV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeMonthShortV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeMonthNarrowV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeQuarterLongV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeQuarterShortV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeQuarterNarrowV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeYearLongV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeYearShortV1, _>(&mut b, pe, keep)?;
        pack_marker::<DatetimeRelativeYearNarrowV1, _>(&mut b, pe, keep)?;
    }

    // Plurals, List, CaseMap
    let pp = &baked_plurals::PluralsBaked;
    pack_marker::<icu_plurals::provider::PluralsCardinalV1, _>(&mut b, pp, keep)?;
    pack_marker::<icu_plurals::provider::PluralsOrdinalV1, _>(&mut b, pp, keep)?;
    let pl = &baked_list::ListBaked;
    pack_marker::<icu_list::provider::ListAndV1, _>(&mut b, pl, keep)?;
    pack_marker::<icu_list::provider::ListOrV1, _>(&mut b, pl, keep)?;
    pack_marker::<icu_list::provider::ListUnitV1, _>(&mut b, pl, keep)?;
    let pcm = &baked_casemap::CasemapBaked;
    pack_singleton::<icu_casemap::provider::CaseMapV1, _>(&mut b, pcm)?;
    pack_singleton::<icu_casemap::provider::CaseMapUnfoldV1, _>(&mut b, pcm)?;

    // Calendar & TimeZone data
    let pc = &baked_calendar::CalendarBaked;
    pack_singleton::<icu_calendar::provider::CalendarJapaneseModernV1, _>(&mut b, pc)?;
    pack_marker::<icu_calendar::provider::CalendarPreferredV1, _>(&mut b, pc, None)?;
    pack_marker::<icu_calendar::provider::CalendarWeekV1, _>(&mut b, pc, keep)?;
    let pt = &baked_time::TimeBaked;
    pack_singleton::<icu_time::provider::iana::TimezoneIdentifiersIanaCoreV1, _>(&mut b, pt)?;
    pack_singleton::<icu_time::provider::iana::TimezoneIdentifiersIanaExtendedV1, _>(&mut b, pt)?;
    pack_singleton::<icu_time::provider::TimezonePeriodsV1, _>(&mut b, pt)?;

    {
        use icu_datetime::provider::names::*;
        use icu_datetime::provider::semantic_skeletons::*;
        use icu_datetime::provider::time_zones::*;
        let pdt = &baked_datetime::DateTimeBaked;
        pack_marker::<TimezoneNamesEssentialsV1, _>(&mut b, pdt, keep)?;
        pack_marker::<TimezoneNamesSpecificShortV1, _>(&mut b, pdt, keep)?;

        pack_marker::<DatetimePatternsGlueV1, _>(&mut b, pdt, keep)?;
        pack_marker::<DatetimePatternsTimeV1, _>(&mut b, pdt, keep)?;
        pack_marker::<DatetimeNamesWeekdayV1, _>(&mut b, pdt, keep)?;
        pack_marker::<DatetimeNamesDayperiodV1, _>(&mut b, pdt, keep)?;

        if allow_cal("gregory") {
            pack_marker::<DatetimeNamesYearGregorianV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthGregorianV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateGregorianV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("buddhist") {
            pack_marker::<DatetimeNamesYearBuddhistV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthBuddhistV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateBuddhistV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("chinese") {
            pack_marker::<DatetimeNamesYearChineseV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthChineseV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateChineseV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("coptic") {
            pack_marker::<DatetimeNamesYearCopticV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthCopticV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateCopticV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("dangi") {
            pack_marker::<DatetimeNamesYearDangiV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthDangiV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateDangiV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("ethiopian") {
            pack_marker::<DatetimeNamesYearEthiopianV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthEthiopianV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateEthiopianV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("hebrew") {
            pack_marker::<DatetimeNamesYearHebrewV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthHebrewV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateHebrewV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("indian") {
            pack_marker::<DatetimeNamesYearIndianV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthIndianV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateIndianV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("islamic") || allow_cal("hijri") {
            pack_marker::<DatetimeNamesYearHijriV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthHijriV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateHijriV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("japanese") {
            pack_marker::<DatetimeNamesYearJapaneseV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthJapaneseV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateJapaneseV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("persian") {
            pack_marker::<DatetimeNamesYearPersianV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthPersianV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDatePersianV1, _>(&mut b, pdt, keep)?;
        }
        if allow_cal("roc") {
            pack_marker::<DatetimeNamesYearRocV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimeNamesMonthRocV1, _>(&mut b, pdt, keep)?;
            pack_marker::<DatetimePatternsDateRocV1, _>(&mut b, pdt, keep)?;
        }
    }

    b.finish()
}

/// Pack opt-in `icu-collator.postcard` for `exact-js-intl-collator`.
pub fn pack_collator(locales: Option<&[&str]>) -> Result<Vec<u8>, String> {
    let allowed = match locales {
        Some(list) => Some(expand_locale_closure(list)?),
        None => None,
    };
    let mut b = BlobBuilder::new();
    let keep = allowed.as_ref();

    let pf = &baked_fallback::FallbackBaked;
    pack_singleton::<icu_locale_fallback::provider::LocaleLikelySubtagsLanguageV1, _>(&mut b, pf)?;
    pack_singleton::<icu_locale_fallback::provider::LocaleParentsV1, _>(&mut b, pf)?;
    let pn = &baked_normalizer::NormalizerBaked;
    pack_singleton::<icu_normalizer::provider::NormalizerNfdDataV1, _>(&mut b, pn)?;
    pack_singleton::<icu_normalizer::provider::NormalizerNfdSupplementV1, _>(&mut b, pn)?;
    pack_singleton::<icu_normalizer::provider::NormalizerNfdTablesV1, _>(&mut b, pn)?;
    let pc = &baked_collator::CollatorBaked;
    pack_singleton::<icu_collator::provider::CollationRootV1, _>(&mut b, pc)?;
    pack_marker::<icu_collator::provider::CollationTailoringV1, _>(&mut b, pc, keep)?;
    pack_marker::<icu_collator::provider::CollationDiacriticsV1, _>(&mut b, pc, keep)?;
    pack_singleton::<icu_collator::provider::CollationJamoV1, _>(&mut b, pc)?;
    pack_marker::<icu_collator::provider::CollationMetadataV1, _>(&mut b, pc, keep)?;
    pack_marker::<icu_collator::provider::CollationReorderingV1, _>(&mut b, pc, keep)?;
    pack_singleton::<icu_collator::provider::CollationSpecialPrimariesV1, _>(&mut b, pc)?;

    b.finish()
}
