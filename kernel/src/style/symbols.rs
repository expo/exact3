pub use exact_style_api::css::symbols::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_palette_takes_one_to_three_colours_and_system_colours_are_pairs() {
        let p = SymbolPalette::parse("#ff0000 light-dark(#000, #fff)").unwrap();
        assert_eq!(p.0.len(), 2);
        assert_eq!(SymbolPalette::parse(&p.css()).unwrap(), p);
        assert_eq!(SymbolPalette::parse("none").unwrap().0, vec![]);
        assert!(SymbolPalette::parse("#000 #111 #222 #333").is_none());
        assert!(SymbolPalette::parse("bogus").is_none());
        // WebKit's names are roles now (LLP 1095 D2), not copied pairs.
        let label = ColorValue::parse_light_dark("-apple-system-label").unwrap();
        assert_eq!(label, ColorValue::parse_light_dark("-exact-label").unwrap());
        assert_eq!(label.resolve(true), Color(0xffff_ffff));
    }
}
