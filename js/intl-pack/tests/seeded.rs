//! Seeded W1 cross-platform parity, `-u-ca-` calendar, IANA time-zone, pruning,
//! and W10 formatter-cache cost-law tests for `exact-js-intl-catalogue` + `exact-js-intl-collator`
//! (LLP 1198 D4, Step 3b).

use exact_js_intl_catalogue::{
    CurrencyDisplay, DateTimeOptions, IntlCatalogue, ListKind, ListWidth, NumberNotation,
    NumberOptions, NumberStyle, PluralKind, RelativeNumeric, RelativeUnit, RelativeWidth,
    StyleLength,
};
use exact_js_intl_collator::{CollatorCatalogue, CollatorOptions, CollatorSensitivity};
use exact_js_intl_pack::{pack_base, pack_collator, PackFilter};
use std::cmp::Ordering;

#[test]
fn seeded_all_locales_and_pruned_assets_drive_one_unchanged_catalogue() {
    let all_blob = pack_base(&PackFilter::default()).expect("pack all-locales icu.postcard");
    let pruned_blob = pack_base(&PackFilter {
        locales: Some(&["en-US"]),
        calendars: Some(&["gregory"]),
    })
    .expect("pack en-US pruned icu.postcard");
    let collator_all = pack_collator(None).expect("pack all-locales icu-collator.postcard");
    let collator_en = pack_collator(Some(&["en-US"])).expect("pack en-US icu-collator.postcard");

    // Pruned en-US assets must be dramatically smaller than all-locales assets.
    assert!(
        pruned_blob.len() * 4 < all_blob.len(),
        "expected en-US pruned ({}) to be <25% of all-locales ({})",
        pruned_blob.len(),
        all_blob.len()
    );
    assert!(
        collator_en.len() * 4 < collator_all.len(),
        "expected en-US collator ({}) to be <25% of all-locales ({})",
        collator_en.len(),
        collator_all.len()
    );

    let mut all_cat = IntlCatalogue::from_postcard(&all_blob).unwrap();
    let mut pruned_cat = IntlCatalogue::from_postcard(&pruned_blob).unwrap();

    // 1. Decimal, compact, currency, percent across locales
    let dec_opts = NumberOptions {
        style: NumberStyle::Decimal,
        notation: NumberNotation::Standard,
        use_grouping: true,
        min_fraction_digits: Some(2),
        max_fraction_digits: Some(2),
    };
    let en_dec = all_cat.format_number("en-US", &dec_opts, 1234.5).unwrap();
    let de_dec = all_cat.format_number("de-DE", &dec_opts, 1234.5).unwrap();
    assert_eq!(en_dec, "1,234.50");
    assert_eq!(de_dec, "1.234,50");
    assert_eq!(
        pruned_cat
            .format_number("en-US", &dec_opts, 1234.5)
            .unwrap(),
        en_dec
    );

    let compact = NumberOptions {
        notation: NumberNotation::CompactShort,
        ..Default::default()
    };
    assert_eq!(
        all_cat.format_number("en-US", &compact, 12_300.0).unwrap(),
        "12K"
    );
    // ECMA-402 compact parity (Apple Foundation Hermes erroneously produced "9,274,743").
    assert_eq!(
        all_cat
            .format_number("en-US", &compact, 9_274_743.0)
            .unwrap(),
        "9.3M"
    );
    assert!(all_cat
        .format_number("de-DE", &compact, 12_300.0)
        .unwrap()
        .contains("12"));

    let usd = NumberOptions {
        style: NumberStyle::Currency {
            code: "USD".into(),
            display: CurrencyDisplay::Symbol,
        },
        notation: NumberNotation::Standard,
        min_fraction_digits: Some(2),
        max_fraction_digits: Some(2),
        use_grouping: true,
    };
    let en_usd = all_cat.format_number("en-US", &usd, 1234.56).unwrap();
    assert!(
        en_usd.contains("$") && en_usd.contains("1,234.56"),
        "got {en_usd}"
    );
    assert_eq!(
        pruned_cat.format_number("en-US", &usd, 1234.56).unwrap(),
        en_usd
    );
    // ECMA-402 halfExpand parity (Apple Foundation Hermes erroneously produced "$0.82").
    assert_eq!(
        all_cat.format_number("en-US", &usd, 0.825).unwrap(),
        "$0.83"
    );

    let eur = NumberOptions {
        style: NumberStyle::Currency {
            code: "EUR".into(),
            display: CurrencyDisplay::Symbol,
        },
        notation: NumberNotation::Standard,
        min_fraction_digits: Some(2),
        max_fraction_digits: Some(2),
        use_grouping: true,
    };
    let de_eur = all_cat.format_number("de-DE", &eur, 1234.56).unwrap();
    assert!(
        de_eur.contains("€") && de_eur.contains("1.234,56"),
        "got {de_eur}"
    );

    // Percent scaling (×100 before rounding) and independent compact + currency/percent notation
    let pct_default = NumberOptions {
        style: NumberStyle::Percent,
        ..Default::default()
    };
    assert_eq!(
        all_cat.format_number("en-US", &pct_default, 0.5).unwrap(),
        "50%"
    );
    assert_eq!(
        all_cat
            .format_number("en-US", &pct_default, -0.1234)
            .unwrap(),
        "-12%"
    );
    assert_eq!(
        all_cat.format_number("en-US", &pct_default, 0.14).unwrap(),
        "14%"
    );
    assert_eq!(
        all_cat.format_number("en-US", &pct_default, 0.005).unwrap(),
        "1%"
    );
    let pct_frac = NumberOptions {
        style: NumberStyle::Percent,
        min_fraction_digits: Some(1),
        max_fraction_digits: Some(2),
        ..Default::default()
    };
    assert_eq!(
        all_cat.format_number("en-US", &pct_frac, 0.5).unwrap(),
        "50.0%"
    );
    assert_eq!(
        all_cat.format_number("en-US", &pct_frac, -0.1234).unwrap(),
        "-12.34%"
    );
    assert_eq!(
        all_cat.format_number("en-US", &pct_frac, 0.005).unwrap(),
        "0.5%"
    );
    let compact_usd = NumberOptions {
        style: NumberStyle::Currency {
            code: "USD".into(),
            display: CurrencyDisplay::Symbol,
        },
        notation: NumberNotation::CompactShort,
        ..Default::default()
    };
    assert_eq!(
        all_cat
            .format_number("en-US", &compact_usd, 1200.0)
            .unwrap(),
        "$1.2K"
    );
    assert_eq!(
        all_cat
            .format_number("en-US", &compact_usd, -1200.0)
            .unwrap(),
        "-$1.2K"
    );
    let compact_usd_code = NumberOptions {
        style: NumberStyle::Currency {
            code: "USD".into(),
            display: CurrencyDisplay::Code,
        },
        notation: NumberNotation::CompactShort,
        ..Default::default()
    };
    assert_eq!(
        all_cat
            .format_number("en-US", &compact_usd_code, 1200.0)
            .unwrap(),
        "USD\u{a0}1.2K"
    );
    let compact_pct = NumberOptions {
        style: NumberStyle::Percent,
        notation: NumberNotation::CompactShort,
        ..Default::default()
    };
    assert_eq!(
        all_cat.format_number("en-US", &compact_pct, 12.0).unwrap(),
        "1.2K%"
    );
    assert_eq!(
        all_cat.format_number("en-US", &compact_pct, -12.0).unwrap(),
        "-1.2K%"
    );
    assert_eq!(
        all_cat.format_number("en-US", &compact_pct, 0.5).unwrap(),
        "50%"
    );
    let compact_pct_long = NumberOptions {
        style: NumberStyle::Percent,
        notation: NumberNotation::CompactLong,
        ..Default::default()
    };
    assert_eq!(
        all_cat
            .format_number("en-US", &compact_pct_long, 12.0)
            .unwrap(),
        "1.2 thousand%"
    );
    assert_eq!(
        pruned_cat
            .format_number("en-US", &compact_usd, 1200.0)
            .unwrap(),
        "$1.2K"
    );
    assert_eq!(
        pruned_cat
            .format_number("en-US", &compact_pct, 12.0)
            .unwrap(),
        "1.2K%"
    );

    // 2. DateTimeFormat: IANA time zones (EST vs EDT DST transition) + -u-ca- calendars
    // 2025-01-15T17:30:00Z -> 12:30 PM EST in America/New_York
    let winter_ms = 1_736_962_200_000i64;
    // 2025-07-15T17:30:00Z -> 1:30 PM EDT in America/New_York
    let summer_ms = 1_752_600_600_000i64;
    let ny_opts = DateTimeOptions {
        date_style: Some(StyleLength::Medium),
        time_style: Some(StyleLength::Short),
        time_zone: Some("America/New_York".into()),
    };
    let ny_winter = all_cat
        .format_datetime("en-US", &ny_opts, winter_ms)
        .unwrap();
    let ny_summer = all_cat
        .format_datetime("en-US", &ny_opts, summer_ms)
        .unwrap();
    assert!(
        ny_winter.contains("12:30") && ny_winter.contains("EST"),
        "winter: {ny_winter}"
    );
    assert!(
        ny_summer.contains("1:30") && ny_summer.contains("EDT"),
        "summer: {ny_summer}"
    );
    assert_eq!(
        pruned_cat
            .format_datetime("en-US", &ny_opts, winter_ms)
            .unwrap(),
        ny_winter
    );
    let tokyo_opts = DateTimeOptions {
        date_style: Some(StyleLength::Medium),
        time_style: Some(StyleLength::Short),
        time_zone: Some("Asia/Tokyo".into()),
    };
    let jp_tokyo = all_cat
        .format_datetime("ja-JP", &tokyo_opts, winter_ms)
        .unwrap();
    assert!(
        jp_tokyo.contains("2:30") && jp_tokyo.contains("JST"),
        "tokyo: {jp_tokyo}"
    );
    let en_tokyo = all_cat
        .format_datetime("en-US", &tokyo_opts, winter_ms)
        .unwrap();
    assert!(
        en_tokyo.contains("2:30") && (en_tokyo.contains("GMT+9") || en_tokyo.contains("JST")),
        "en tokyo: {en_tokyo}"
    );

    // Non-Gregorian calendars reachable via CLDR default (`th` -> Buddhist) and `-u-ca-` extension
    let date_only = DateTimeOptions {
        date_style: Some(StyleLength::Medium),
        time_style: None,
        time_zone: Some("UTC".into()),
    };
    let th_buddhist = all_cat
        .format_datetime("th", &date_only, winter_ms)
        .unwrap();
    assert!(
        th_buddhist.contains("2568"),
        "th Buddhist year expected 2568, got {th_buddhist}"
    );
    let jp_era = all_cat
        .format_datetime("en-US-u-ca-japanese", &date_only, winter_ms)
        .unwrap();
    assert!(
        jp_era.contains("Reiwa") || jp_era.contains("7"),
        "Japanese era: {jp_era}"
    );
    let fa_persian = all_cat
        .format_datetime("fa", &date_only, winter_ms)
        .unwrap();
    assert!(
        !fa_persian.is_empty(),
        "Persian calendar formatted: {fa_persian}"
    );

    // 3. PluralRules, ListFormat, RelativeTimeFormat, CaseMapper
    assert_eq!(
        all_cat
            .select_plural("en-US", PluralKind::Cardinal, 1.0)
            .unwrap(),
        "one"
    );
    assert_eq!(
        all_cat
            .select_plural("en-US", PluralKind::Cardinal, 2.0)
            .unwrap(),
        "other"
    );
    assert_eq!(
        all_cat
            .select_plural("pl", PluralKind::Cardinal, 3.0)
            .unwrap(),
        "few"
    );

    let en_list = all_cat
        .format_list(
            "en-US",
            ListKind::Conjunction,
            ListWidth::Long,
            &["a", "b", "c"],
        )
        .unwrap();
    assert_eq!(en_list, "a, b, and c");
    let de_list = all_cat
        .format_list(
            "de-DE",
            ListKind::Conjunction,
            ListWidth::Long,
            &["a", "b", "c"],
        )
        .unwrap();
    assert_eq!(de_list, "a, b und c");

    let rel = all_cat
        .format_relative_time(
            "en-US",
            RelativeUnit::Day,
            RelativeWidth::Long,
            RelativeNumeric::Always,
            2.0,
        )
        .unwrap();
    assert_eq!(rel, "in 2 days");

    // Turkish locale case mapping differs from English (`i` -> `İ`)
    assert_eq!(all_cat.to_locale_upper_case("tr", "i").unwrap(), "İ");
    assert_eq!(all_cat.to_locale_upper_case("en-US", "i").unwrap(), "I");

    // 4. Separate opt-in Collator crate reading icu-collator.postcard
    let mut coll = CollatorCatalogue::from_postcard(&collator_all).unwrap();
    let num_opts = CollatorOptions {
        sensitivity: CollatorSensitivity::Variant,
        numeric: true,
    };
    assert_eq!(
        coll.compare("en-US", &num_opts, "item2", "item10").unwrap(),
        Ordering::Less
    );
    // Swedish sorts 'ö' AFTER 'z', whereas English sorts 'ö' with 'o' (before 'z')!
    let base_opts = CollatorOptions::default();
    assert_eq!(
        coll.compare("sv", &base_opts, "ö", "z").unwrap(),
        Ordering::Greater
    );
    assert_eq!(
        coll.compare("en-US", &base_opts, "ö", "z").unwrap(),
        Ordering::Less
    );
}

/// W10 counted cost law: 50 and 500 repeated calls with identical `(locale, options)`
/// trigger 0 formatter rebuilds across both `IntlCatalogue` and `CollatorCatalogue`.
#[test]
fn w10_formatter_cache_zero_rebuilds_at_50_and_500_calls() {
    let blob = pack_base(&PackFilter {
        locales: Some(&["en-US"]),
        calendars: Some(&["gregory"]),
    })
    .unwrap();
    let coll_blob = pack_collator(Some(&["en-US"])).unwrap();

    let mut cat = IntlCatalogue::from_postcard(&blob).unwrap();
    let mut coll = CollatorCatalogue::from_postcard(&coll_blob).unwrap();

    let num_opts = NumberOptions {
        style: NumberStyle::Currency {
            code: "USD".into(),
            display: CurrencyDisplay::Symbol,
        },
        notation: NumberNotation::Standard,
        min_fraction_digits: Some(2),
        max_fraction_digits: Some(2),
        use_grouping: true,
    };
    let dt_opts = DateTimeOptions {
        date_style: Some(StyleLength::Medium),
        time_style: Some(StyleLength::Short),
        time_zone: Some("America/Los_Angeles".into()),
    };
    let coll_opts = CollatorOptions {
        sensitivity: CollatorSensitivity::Base,
        numeric: true,
    };

    for n in [50usize, 500usize] {
        for i in 0..n {
            let _ = cat
                .format_number("en-US", &num_opts, 100.0 + i as f64)
                .unwrap();
            let _ = cat
                .format_datetime("en-US", &dt_opts, 1_736_962_200_000 + (i as i64) * 60_000)
                .unwrap();
            let _ = coll.compare("en-US", &coll_opts, "a2", "a10").unwrap();
        }
        assert_eq!(
            cat.formatter_builds(),
            2,
            "W10: expected exactly 2 cached formatter builds after {n} calls (0 rebuilds)"
        );
        assert_eq!(
            coll.formatter_builds(),
            1,
            "W10: expected exactly 1 cached collator build after {n} calls (0 rebuilds)"
        );
    }
}
