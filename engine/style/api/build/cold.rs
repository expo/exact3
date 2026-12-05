// Effect rows marked cold in schema.json share their initial values.
// A style allocates them only when written; clones remain independent on writes.

/// `ColdRows`, its initial values, and the pointer ordinary rows hold.
fn emit_cold(w: &mut String, schema: &Schema) {
    let cold: Vec<&StyleRow> = schema.styles.iter().filter(|r| r.cold).collect();
    for row in &cold {
        assert!(
            !row.inherited && !row.rare,
            "schema.json: cold row {} overlaps inherited or rare storage",
            row.field
        );
    }
    writeln!(w, "/// The rows few nodes set ([`OrdinaryRows::cold`]).").unwrap();
    writeln!(w, "#[derive(Debug, Clone, PartialEq)]").unwrap();
    writeln!(w, "pub struct ColdRows {{").unwrap();
    for row in &cold {
        writeln!(
            w,
            "    pub {}: {},",
            row.field,
            parse_codec(&row.codec).rust_type()
        )
        .unwrap();
    }
    writeln!(w, "}}").unwrap();
    writeln!(w, "impl Default for ColdRows {{").unwrap();
    writeln!(w, "    fn default() -> Self {{").unwrap();
    writeln!(w, "        ColdRows {{").unwrap();
    for row in &cold {
        let codec = parse_codec(&row.codec);
        let default = default_of(&codec, &row.default, &row.field, &schema.colors);
        writeln!(w, "            {}: {},", row.field, default).unwrap();
    }
    writeln!(w, "        }}\n    }}\n}}").unwrap();
    let mut mask = String::new();
    for row in &cold {
        write!(mask, "m.set(StyleId::{}); ", pascal(&row.field)).unwrap();
    }
    w.push_str(concat!(
        "static INITIAL_COLD: std::sync::LazyLock<ColdRows> = std::sync::LazyLock::new(ColdRows::default);\n",
        "/// The cold rows of a style: shared, and absent while every one holds its\n",
        "/// initial value. Reads see the initial values then; a write makes them\n",
        "/// the style's own.\n",
        "#[derive(Debug, Clone, Default)]\n",
        "pub struct Cold(Option<std::sync::Arc<ColdRows>>);\n",
        "impl Cold {\n",
        "    /// Whether no cold row was ever written here.\n",
        "    pub fn is_initial(&self) -> bool { self.0.is_none() }\n",
        "    /// The rows, when any was written.\n",
        "    pub fn rows(&self) -> Option<&std::sync::Arc<ColdRows>> { self.0.as_ref() }\n",
        "    /// Rows another style holds, shared ([`crate::css::style_props`]).\n",
        "    pub fn share(rows: std::sync::Arc<ColdRows>) -> Cold { Cold(Some(rows)) }\n",
        "}\n",
        "impl std::ops::Deref for Cold {\n",
        "    type Target = ColdRows;\n",
        "    fn deref(&self) -> &ColdRows { self.0.as_deref().unwrap_or_else(|| &INITIAL_COLD) }\n",
        "}\n",
        "impl std::ops::DerefMut for Cold {\n",
        "    fn deref_mut(&mut self) -> &mut ColdRows {\n",
        "        std::sync::Arc::make_mut(self.0.get_or_insert_with(|| std::sync::Arc::new(ColdRows::default())))\n",
        "    }\n",
        "}\n",
        "impl PartialEq for Cold {\n",
        "    fn eq(&self, other: &Cold) -> bool {\n",
        "        match (&self.0, &other.0) {\n",
        "            (Some(a), Some(b)) if std::sync::Arc::ptr_eq(a, b) => true,\n",
        "            (None, None) => true,\n",
        "            _ => **self == **other,\n",
        "        }\n",
        "    }\n",
        "}\n",
    ));
    w.push_str(concat!(
        "impl std::ops::Deref for OrdinaryRows { type Target = ColdRows; fn deref(&self) -> &ColdRows { &self.cold } }\n",
        "impl std::ops::DerefMut for OrdinaryRows { fn deref_mut(&mut self) -> &mut ColdRows { &mut self.cold } }\n",
    ));
    let _ = mask;
    emit_inherited_colors(w, schema);
}

/// The colours an `InheritedStyle` holds, for the wide table's sweep (LLP
/// 1121 stage 4). Here, not in build.rs, which the schema digest hashes: it
/// changes no wire byte.
fn emit_inherited_colors(w: &mut String, schema: &Schema) {
    writeln!(w, "impl crate::css::wide::Colors for InheritedStyle {{").unwrap();
    writeln!(
        w,
        "    fn colors(&self, m: &mut crate::css::wide::WideMark) {{"
    )
    .unwrap();
    for row in schema.styles.iter().filter(|r| r.inherited) {
        let coloured = match parse_codec(&row.codec) {
            Codec::ColorValue | Codec::KeywordColor(_) => true,
            Codec::CssValue { path, .. } => matches!(
                path,
                "crate::css::svg::Paint"
                    | "crate::css::svg::filter::FilterList"
                    | "crate::css::gradient::BackgroundImage"
                    | "crate::css::BoxShadows"
                    | "crate::css::TextShadow"
                    | "crate::css::symbols::SymbolPalette"
            ),
            _ => false,
        };
        if coloured {
            writeln!(
                w,
                "        crate::css::wide::Colors::colors(&self.{}, m);",
                row.field
            )
            .unwrap();
        }
    }
    writeln!(w, "    }}").unwrap();
    writeln!(w, "}}").unwrap();
}

/// `copy_rows`' cold rows: nothing to do, and no allocation, when neither
/// style holds any (both read the initial values).
fn emit_cold_copy(w: &mut String, schema: &Schema) {
    writeln!(
        w,
        "        if mask.intersects(StyleMask::cold()) && !(self.cold.is_initial() && from.cold.is_initial()) {{"
    )
    .unwrap();
    writeln!(
        w,
        "            let (to, from) = (&mut *self.cold, &*from.cold);"
    )
    .unwrap();
    for row in schema.styles.iter().filter(|r| r.cold) {
        let clone = if parse_codec(&row.codec).is_copy() {
            ""
        } else {
            ".clone()"
        };
        writeln!(
            w,
            "            if mask.has(StyleId::{id}) {{ to.{f} = from.{f}{clone}; }}",
            id = pascal(&row.field),
            f = row.field
        )
        .unwrap();
    }
    writeln!(w, "        }}").unwrap();
}

/// The ordinary row block and the small per-node declaration around it.
fn emit_style_storage(w: &mut String, schema: &Schema) {
    writeln!(
        w,
        "/// Style values shared independently of animation declarations."
    )
    .unwrap();
    writeln!(w, "#[derive(Debug, Clone, PartialEq)]").unwrap();
    writeln!(w, "pub struct OrdinaryRows {{").unwrap();
    for row in schema
        .styles
        .iter()
        .filter(|r| !r.rare && !r.cold && !r.separate)
    {
        writeln!(
            w,
            "    pub {}: {},",
            row.field,
            parse_codec(&row.codec).rust_type()
        )
        .unwrap();
    }
    writeln!(
        w,
        "    /// The rows few nodes set ([`RareRows`]).\n    pub rare: Rare,"
    )
    .unwrap();
    writeln!(
        w,
        "    /// Effect rows, shared until written.\n    pub cold: Cold,"
    )
    .unwrap();
    writeln!(w, "}}").unwrap();
    emit_rare(w, schema);
    emit_cold(w, schema);
    emit_separate(w, schema);
    writeln!(w, "impl Default for OrdinaryRows {{").unwrap();
    writeln!(w, "    fn default() -> Self {{").unwrap();
    writeln!(w, "        OrdinaryRows {{").unwrap();
    for row in schema
        .styles
        .iter()
        .filter(|r| !r.rare && !r.cold && !r.separate)
    {
        let codec = parse_codec(&row.codec);
        let default = default_of(&codec, &row.default, &row.field, &schema.colors);
        writeln!(w, "            {}: {},", row.field, default).unwrap();
    }
    writeln!(w, "            rare: Rare::default(),").unwrap();
    writeln!(w, "            cold: Cold::default(),").unwrap();
    writeln!(w, "        }}").unwrap();
    writeln!(w, "    }}").unwrap();
    writeln!(w, "}}").unwrap();
    writeln!(
        w,
        "/// Ordinary rows, shared independently of a node's animation declaration."
    )
    .unwrap();
    writeln!(w, "#[derive(Debug, Clone, Default)]").unwrap();
    writeln!(
        w,
        "pub struct Ordinary(Option<std::sync::Arc<OrdinaryRows>>);"
    )
    .unwrap();
    w.push_str(concat!(
        "static INITIAL_ORDINARY: std::sync::LazyLock<OrdinaryRows> = std::sync::LazyLock::new(OrdinaryRows::default);\n",
        "impl Ordinary {\n",
        "    pub fn rows(&self) -> Option<&std::sync::Arc<OrdinaryRows>> { self.0.as_ref() }\n",
        "    pub fn share(rows: std::sync::Arc<OrdinaryRows>) -> Self { Self(Some(rows)) }\n",
        "}\n",
        "impl std::ops::Deref for Ordinary {\n",
        "    type Target = OrdinaryRows;\n",
        "    fn deref(&self) -> &OrdinaryRows { self.0.as_deref().unwrap_or(&INITIAL_ORDINARY) }\n",
        "}\n",
        "impl std::ops::DerefMut for Ordinary {\n",
        "    fn deref_mut(&mut self) -> &mut OrdinaryRows { std::sync::Arc::make_mut(self.0.get_or_insert_with(|| std::sync::Arc::new(OrdinaryRows::default()))) }\n",
        "}\n",
        "impl PartialEq for Ordinary {\n",
        "    fn eq(&self, other: &Self) -> bool { match (&self.0, &other.0) {\n",
        "        (Some(a), Some(b)) if std::sync::Arc::ptr_eq(a, b) => true,\n",
        "        (None, None) => true,\n",
        "        _ => **self == **other,\n",
        "    } }\n",
        "}\n",
    ));
    writeln!(
        w,
        "/// Every style row and its provenance; also a masked patch."
    )
    .unwrap();
    writeln!(w, "#[derive(Debug, Clone, Default, PartialEq)]").unwrap();
    writeln!(w, "pub struct StyleProps {{").unwrap();
    writeln!(w, "    /// Rows explicitly set.").unwrap();
    writeln!(w, "    pub mask: StyleMask,").unwrap();
    w.push_str("    /// The declarations the author wrote on this node (@ref LLP 1115.000 D2): an attribute or a class's row,\n    /// never one the compiler implied or one only inherited. Bits outside `mask` request CSS unset.\n    pub written: StyleMask,\n");
    writeln!(
        w,
        "    /// The rows authored in `rem`/`em`, which the kernel keeps resolved (LLP 1069.000 D3)."
    )
    .unwrap();
    writeln!(w, "    pub relative: crate::css::relative::Relative,").unwrap();
    writeln!(
        w,
        "    /// Ordinary rows, copied only when written.\n    pub ordinary: Ordinary,"
    )
    .unwrap();
    for row in schema.styles.iter().filter(|r| r.separate) {
        assert!(
            !row.rare && !row.cold && !row.inherited,
            "separate row overlaps grouped storage"
        );
        writeln!(w, "    /// Declaration shared independently of ordinary rows.\n    pub {}: {}Declaration,", row.field, pascal(&row.field)).unwrap();
    }
    writeln!(w, "}}").unwrap();
    w.push_str(concat!(
        "impl std::ops::Deref for StyleProps { type Target = OrdinaryRows; fn deref(&self) -> &OrdinaryRows { &self.ordinary } }\n",
        "impl std::ops::DerefMut for StyleProps { fn deref_mut(&mut self) -> &mut OrdinaryRows { &mut self.ordinary } }\n",
        "impl StyleProps {\n",
        "    /// Change rows of an owned style, copying shared storage on write.\n",
        "    pub fn with_rows(mut self, write: impl FnOnce(&mut Self)) -> Self { write(&mut self); self }\n",
        "}\n",
    ));
}

/// Each separate row has its own copy-on-write allocation and initial value.
fn emit_separate(w: &mut String, schema: &Schema) {
    for row in schema.styles.iter().filter(|r| r.separate) {
        let name = format!("{}Declaration", pascal(&row.field));
        let ty = parse_codec(&row.codec).rust_type();
        let initial = default_of(
            &parse_codec(&row.codec),
            &row.default,
            &row.field,
            &schema.colors,
        );
        writeln!(
            w,
            "/// A declaration shared independently of the other style rows."
        )
        .unwrap();
        writeln!(w, "#[derive(Debug, Clone, Default)]\npub struct {name} {{ rows: Option<std::sync::Arc<{ty}>> }}").unwrap();
        writeln!(w, "impl {name} {{").unwrap();
        writeln!(
            w,
            "    pub fn rows(&self) -> Option<&std::sync::Arc<{ty}>> {{ self.rows.as_ref() }}"
        )
        .unwrap();
        writeln!(w, "    pub fn share(rows: std::sync::Arc<{ty}>) -> Self {{ Self {{ rows: Some(rows) }} }}").unwrap();
        writeln!(w, "}}").unwrap();
        writeln!(w, "impl From<{ty}> for {name} {{ fn from(rows: {ty}) -> Self {{ Self::share(std::sync::Arc::new(rows)) }} }}").unwrap();
        writeln!(w, "impl std::ops::Deref for {name} {{").unwrap();
        writeln!(w, "    type Target = {ty};").unwrap();
        writeln!(w, "    fn deref(&self) -> &{ty} {{").unwrap();
        writeln!(w, "        static INITIAL: std::sync::LazyLock<{ty}> = std::sync::LazyLock::new(|| {initial});").unwrap();
        writeln!(
            w,
            "        self.rows.as_deref().unwrap_or(&INITIAL)\n    }}\n}}"
        )
        .unwrap();
        writeln!(w, "impl std::ops::DerefMut for {name} {{").unwrap();
        writeln!(w, "    fn deref_mut(&mut self) -> &mut {ty} {{ std::sync::Arc::make_mut(self.rows.get_or_insert_with(|| std::sync::Arc::new({initial}))) }}\n}}").unwrap();
        writeln!(w, "impl PartialEq for {name} {{").unwrap();
        writeln!(
            w,
            "    fn eq(&self, other: &Self) -> bool {{ match (&self.rows, &other.rows) {{"
        )
        .unwrap();
        writeln!(w, "        (Some(a), Some(b)) if std::sync::Arc::ptr_eq(a, b) => true,\n        (None, None) => true,\n        _ => **self == **other,\n    }} }}\n}}").unwrap();
    }
}
