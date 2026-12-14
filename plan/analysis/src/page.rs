//! Page fields shared with native host sampling.
pub use exact_plan::page::*;

#[cfg(test)]
mod tests {
    use super::Page;

    #[test]
    fn bits_round_trip_and_zero_is_the_default() {
        assert_eq!(Page::from_bits(0), Page::default());
        for bits in (0..2048).chain([1 << 16, 3 << 16 | 1024, 1 << 13, !0xC000, !0x8000, !0]) {
            assert_eq!(Page::from_bits(bits).bits(), bits);
        }
        // LLP 1133.025 D11 item 7: background follows hidden unless told.
        assert!(Page::from_bits(1).in_background());
        assert!(!Page::from_bits(1 | 1 << 14).in_background());
        assert!(Page::from_bits(1 << 14 | 1 << 15).in_background());
        assert!(!Page::from_bits(1 << 14 | 1 << 15).hidden);
        // Put away, then back once: bit 10 and the count above bit 16.
        assert_eq!(
            Page::default().field("frozen"),
            Some(exact_plan::Value::Bool(false))
        );
        assert_eq!(
            Page::from_bits(128).field("frozen"),
            Some(exact_plan::Value::Bool(true))
        );
        let away = Page::from_bits(1024);
        assert!(away.persisted && away.restores == 0);
        assert_eq!(
            Page::from_bits(2 << 16).field("restores"),
            Some(exact_plan::Value::Number(2.0))
        );
        assert_eq!(away.field("persisted"), Some(exact_plan::Value::Bool(true)));
        assert_eq!(
            Page::default().field("restores"),
            Some(exact_plan::Value::Number(0.0))
        );
        // Bits 11–12, zero `high`, beside `persisted` (bit 10).
        assert_eq!(Page::default().gpu_tier(), "high");
        assert_eq!(Page::from_bits(1 << 11).gpu_tier(), "mid");
        assert_eq!(Page::from_bits(2 << 11 | 1024).gpu_tier(), "low");
        assert!(Page::from_bits(2 << 11 | 1024).persisted);
        for bits in [1 << 11, 2 << 11 | 1024 | 5 << 16] {
            assert_eq!(Page::from_bits(bits).bits(), bits);
        }
        let page = Page::from_bits(0b1111);
        assert!(page.hidden && !page.on_line && page.can_share && page.can_open_files);
        assert!(!Page::from_bits(0b111).can_open_files);
        let files = Page::from_bits(256);
        assert!(files.can_share_files && !files.can_share_pictures && !files.can_share);
        assert!(Page::from_bits(512).can_share_pictures);
        // LLP 1020.002 D1: bit 13, the web's zero `false`.
        assert!(Page::from_bits(1 << 13).iframe_partition && !Page::default().iframe_partition);
        assert_eq!(
            Page::from_bits(1 << 13).field("iframePartition"),
            Some(exact_plan::Value::Bool(true))
        );
        assert_eq!(
            Page::from_bits(2 << 5).field("navigationType"),
            Some(exact_plan::Value::str("reload"))
        );
        assert_eq!(
            Page::default().field("navigationType"),
            Some(exact_plan::Value::str(""))
        );
        assert_eq!(page.visibility_state(), "hidden");
        // Bit 4 says the page has no focus, so zero (the bake's) has it.
        assert!(page.has_focus && Page::default().has_focus);
        assert!(!Page::from_bits(16).has_focus);
        assert_eq!(
            Page::from_bits(16).field("hasFocus"),
            Some(exact_plan::Value::Bool(false))
        );
    }
}
