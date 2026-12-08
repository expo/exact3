// Pure table emitters for `exact-schema`: capabilities, keyword bitsets,
// color roles, text styles, lengths, length ramps, metrics, and controls.

fn emit_style_capabilities(w: &mut String, schema: &Schema) {
    w.push_str("    /// The parser family a bound row links, if any (LLP 1047 D2).\n");
    w.push_str("    pub fn capability(self) -> Option<&'static str> {\n        match self {\n");
    for row in &schema.styles {
        if let Some(name) = &row.capability {
            writeln!(
                w,
                "            StyleId::{} => Some({name:?}),",
                pascal(&row.field)
            )
            .unwrap();
        }
    }
    w.push_str("            _ => None,\n        }\n    }\n");
}

/// A keyword row's vocabulary as bits (`schema.json` `keywords`), emitted into
/// its enum's `impl`.
const KEYWORD_BITS: &str = r#"    /// This value's bits: 0 for the first, every `no-` value's for `none`
    /// (every value's where none is a `no-` one), else its own bit. Bits are numbered in vocabulary order, skipping the
    /// first value and `none`.
    pub fn keyword_bits(self) -> u8 {
        if self as u8 == 0 { return 0; }
        let (mut bit, mut no, mut all) = (0u32, 0u8, 0u8);
        for v in &Self::ALL[1..] {
            if v.name() == "none" { continue; }
            let own = 1u8 << bit;
            bit += 1;
            if *v == self { return own; }
            if v.name().starts_with("no-") { no |= own; }
            all |= own;
        }
        if no == 0 { all } else { no }
    }
    /// A space-separated keyword list as a row's bits: the first value and
    /// `none` stand alone; a repeat, a value with its `no-` form and an
    /// unknown word are `None`.
    pub fn bits(text: &str) -> Option<u8> {
        let words = text.split_ascii_whitespace().count();
        let mut bits = 0u8;
        for word in text.split_ascii_whitespace() {
            let v = Self::from_name(word)?;
            if (v as u8 == 0 || word == "none") && words > 1 { return None; }
            let b = v.keyword_bits();
            if bits & b != 0 { return None; }
            bits |= b;
        }
        let paired = |v: &Self| v.name().strip_prefix("no-").and_then(Self::from_name).is_some_and(|on| bits & on.keyword_bits() != 0 && bits & v.keyword_bits() != 0);
        if words > 1 && Self::ALL.iter().any(paired) { return None; }
        (words > 0).then_some(bits)
    }
    /// A row's bits as CSS: `none` when they are its bits, else the set
    /// values in vocabulary order, or the first.
    pub fn css(bits: u8) -> ::alloc::string::String {
        use ::alloc::string::ToString as _;
        if bits != 0 && Self::from_name("none").is_some_and(|none| none.keyword_bits() == bits) { return "none".to_string(); }
        let words: ::alloc::vec::Vec<&str> = Self::ALL[1..].iter().filter(|v| v.name() != "none" && bits & v.keyword_bits() != 0).map(|v| v.name()).collect();
        if words.is_empty() { Self::ALL[0].name().to_string() } else { words.join(" ") }
    }
"#;

/// @ref LLP 1095 D2 — the colour roles' type and table, from the schema's
/// `colors`: CSS's system colours, then Exact's.
fn write_color_roles(w: &mut String, colors: &[[String; 8]], rgba: impl Fn(&str) -> u32) {
    w.push_str(concat!(
        "/// One colour role (LLP 1095 D2): each Apple platform's class colour\n",
        "/// property (`@tint` for the view's inherited tint, `/a` for an alpha),\n",
        "/// and the two pairs a host without the platform's colour may show:\n",
        "/// Apple's, and the neutral one (LLP 1115.000 D3.2; `roles::Column`).\n",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub struct ColorRole {\n",
        "    /// The role's name: CSS's spelling for a system colour, which is how\n    /// it is written; else Exact's role, written `-exact-<name>` (LLP 1081\n    /// D2) and carried as `var(--exact-<name>, …)` on the web.\n    pub name: &'static str,\n",
        "    /// WebKit's `-apple-system-*` name this role answers to, or empty.\n    pub alias: &'static str,\n",
        "    /// `UIColor`'s class property.\n    pub ios: &'static str,\n",
        "    /// `NSColor`'s class property.\n    pub macos: &'static str,\n",
        "    /// Apple's, under a light scheme, RGBA.\n    pub light: u32,\n",
        "    /// Apple's, under a dark scheme, RGBA.\n    pub dark: u32,\n",
        "    /// The neutral column's, under a light scheme, RGBA.\n    pub neutral_light: u32,\n",
        "    /// The neutral column's, under a dark scheme, RGBA.\n    pub neutral_dark: u32,\n",
        "}\n",
        "/// Every role, by id (`ColorValue::Role`).\n",
        "pub const COLOR_ROLES: &[ColorRole] = &[\n",
    ));
    for [name, alias, ios, macos, light, dark, neutral_light, neutral_dark] in colors {
        w.push_str(&format!(
            "ColorRole {{ name: {name:?}, alias: {alias:?}, ios: {ios:?}, macos: {macos:?}, light: {:#010x}, dark: {:#010x}, neutral_light: {:#010x}, neutral_dark: {:#010x} }},\n",
            rgba(light),
            rgba(dark),
            rgba(neutral_light),
            rgba(neutral_dark)
        ));
    }
    w.push_str("];\n");
}

/// `textStyles` (LLP 1115 D3): the platform's type ramp.
fn write_text_styles(w: &mut String, bodies: &[f32], styles: &[TextStyleRow]) {
    assert!(
        !bodies.is_empty() && bodies.windows(2).all(|p| p[0] < p[1]),
        "schema: textStyleBodies ascend"
    );
    assert!(styles.len() <= 64, "schema: at most 64 text styles");
    w.push_str(concat!(
        "/// One platform text style (LLP 1115 D3): written `-exact-<name>` (or\n",
        "/// its WebKit alias) as a `font-size`, and what a heading's level lowers to.\n",
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub struct TextStyle {\n",
        "    /// The style's name, without `-exact-`.\n    pub name: &'static str,\n",
        "    /// WebKit's `-apple-system-*` name for it, or empty.\n    pub alias: &'static str,\n",
        "    /// `UIFont.TextStyle`'s.\n    pub ios: &'static str,\n",
        "    /// `NSFont.TextStyle`'s.\n    pub macos: &'static str,\n",
        "    /// Its weight, CSS's number, in each column of the metric table: the\n",
        "    /// web, iOS, the Mac, neutral (LLP 1115.000 D12.2).\n    pub weights: [u16; 4],\n",
        "    /// Its size at each of [`TEXT_STYLE_BODIES`].\n    pub sizes: &'static [f32],\n",
        "    /// Its leading in each column, a line height over its size; `None` is\n",
        "    /// `normal`, the face's own (LLP 1115.000 D12.2).\n    pub leadings: [Option<f32>; 4],\n",
        "}\n",
    ));
    w.push_str(&format!(
        "/// The body sizes (root font sizes) the ramp is given at.\npub const TEXT_STYLE_BODIES: &[f32] = &{bodies:?};\n"
    ));
    w.push_str("/// Every text style, by id.\npub const TEXT_STYLES: &[TextStyle] = &[\n");
    for (name, alias, ios, macos, weights, sizes, leadings) in styles {
        assert_eq!(
            sizes.len(),
            bodies.len(),
            "schema: text style {name} has a size per body"
        );
        w.push_str(&format!(
            "TextStyle {{ name: {name:?}, alias: {alias:?}, ios: {ios:?}, macos: {macos:?}, weights: {weights:?}, sizes: &{sizes:?}, leadings: {leadings:?} }},\n"
        ));
    }
    w.push_str("];\n");
}

/// `lengths` (LLP 1115.000 D10.3): the named lengths, each written `-exact-<name>`.
fn write_lengths(w: &mut String, lengths: &[String]) {
    assert!(
        lengths
            .iter()
            .all(|name| !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')),
        "schema: a named length is kebab-case"
    );
    w.push_str(&format!(
        "/// Every named length, without `-exact-` (LLP 1115.000 D10.3).\npub const NAMED_LENGTHS: &[&str] = &{lengths:?};\n"
    ));
}

/// `lengthRamps` (LLP 1137): each a length at every body size of `textStyleBodies`.
fn write_length_ramps(
    w: &mut String,
    bodies: &[f32],
    ramps: &[(String, Vec<f32>)],
    lengths: &[String],
) {
    for (name, sizes) in ramps {
        assert!(
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
            "schema: a length ramp is kebab-case"
        );
        assert!(
            !lengths.contains(name),
            "schema: {name} is a named length and a ramp"
        );
        assert_eq!(
            sizes.len(),
            bodies.len(),
            "schema: length ramp {name} has a length per body"
        );
    }
    w.push_str("/// Every length ramp, without `-exact-`, and its length at each\n/// [`TEXT_STYLE_BODIES`] body size (LLP 1137).\npub const LENGTH_RAMPS: &[(&str, &[f32])] = &[\n");
    for (name, sizes) in ramps {
        w.push_str(&format!("({name:?}, &{sizes:?}),\n"));
    }
    w.push_str("];\n");
}

fn metric_cell(name: &str, kind: &str, cell: &MetricCell) -> String {
    match (kind, cell) {
        (_, MetricCell::Number(n)) => {
            assert!(n.is_finite(), "schema: metric {name} is a finite number");
            format!("MetricValue::Number({n:?})")
        }
        (_, MetricCell::Text(text)) if text == "unset" => "MetricValue::Text(\"unset\")".into(),
        ("style" | "style length", MetricCell::Text(text)) => {
            assert!(
                !text.is_empty() && text.trim() == text && text.parse::<f64>().is_err(),
                "schema: metric {name}: a number is written as one; text is CSS, `unset` for no row"
            );
            format!("MetricValue::Text({text:?})")
        }
        ("length", MetricCell::Text(text)) => {
            let (unit, variant) = if text.ends_with("rem") {
                ("rem", "Rem")
            } else {
                ("em", "Em")
            };
            let n: f64 = text
                .strip_suffix(unit)
                .and_then(|n| n.parse().ok())
                .filter(|n: &f64| n.is_finite())
                .unwrap_or_else(|| {
                    panic!(
                        "schema: metric {name}: a length is px as a number, or `<n>em` or `<n>rem`: {text}"
                    )
                });
            format!("MetricValue::{variant}({n:?})")
        }
        _ => panic!("schema: metric {name}: a {kind} is a number"),
    }
}

fn write_metrics(w: &mut String, metrics: &[MetricRow], taken: &[&str]) {
    w.push_str(concat!(
        "/// What a metric is in one column (LLP 1115.002 D6; LLP 1115.000 D17).\n",
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub enum MetricValue {\n",
        "    /// Pixels, or a row's bare number.\n    Number(f64),\n",
        "    /// A `style` row's CSS text; `unset` in any kind: no value in this column.\n    Text(&'static str),\n",
        "    /// A length in `em`: this many of the control's font size.\n    Em(f64),\n",
        "    /// A length in `rem`: this many of the root font size.\n    Rem(f64),\n",
        "}\n",
        "/// What a metric's values are, which says what reads it.\n",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub enum MetricKind {\n",
        "    /// The CSS value of the style row it is written on: a compiler's sheet names it `-exact-<name>`.\n    Style,\n",
        "    /// A length code reads (`metrics::length_in`).\n    Length,\n",
        "    /// A ratio, a weight or an opacity code reads (`metrics::number_in`).\n    Number,\n",
        "}\n",
        "/// One metric of a look Exact draws itself: its value in each column.\n",
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub struct Metric {\n",
        "    /// The metric's name, without `-exact-`.\n    pub name: &'static str,\n",
        "    /// What its values are.\n    pub kind: MetricKind,\n",
        "    /// Its values are lengths: a `length` row, or a `style` row written on a length property, whose number is px.\n    pub length: bool,\n",
        "    /// On iOS.\n    pub ios: MetricValue,\n",
        "    /// On the Mac.\n    pub macos: MetricValue,\n",
        "    /// In the web's first look, which a process reads until its host says otherwise.\n    pub web: MetricValue,\n",
        "    /// In the neutral look: the web's, and a host's that paints its own controls.\n    pub neutral: MetricValue,\n",
        "    /// In Android's Material look: the web's first look unless the row says otherwise.\n    pub material: MetricValue,\n",
        "    /// In the terminal (LLP 1121 stage 11 B): the web's first look, which it read before it had a column.\n    pub terminal: MetricValue,\n",
        "}\n",
    ));
    let mut names = BTreeSet::new();
    let mut rows = String::new();
    let mut ids = String::new();
    for (index, row) in metrics.iter().enumerate() {
        let (MetricCell::Text(name), MetricCell::Text(kind)) = (&row[0], &row[1]) else {
            panic!("schema: a metric row opens with its name and its kind");
        };
        assert!(
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
            "schema: a metric's name is kebab-case: {name}"
        );
        assert!(
            names.insert(name.as_str()) && !taken.contains(&name.as_str()),
            "schema: metric {name} is already an `-exact-` name"
        );
        let variant = match kind.as_str() {
            "style" | "style length" => "Style",
            "length" => "Length",
            "number" => "Number",
            _ => panic!("schema: metric {name}: a kind is style, style length, length or number"),
        };
        style_length_marker(name, kind, &row[2..]);
        let length = kind == "length" || kind == "style length";
        let unset = MetricCell::Text("unset".into());
        let [ios, macos, web, neutral, material] = match &row[2..] {
            [neutral] => [&unset, &unset, &unset, neutral, &unset],
            [ios, macos, web, neutral] => [ios, macos, web, neutral, web],
            [ios, macos, web, neutral, material] => [ios, macos, web, neutral, material],
            _ => panic!("schema: metric {name}: a row is its name, its kind and a value for iOS, the Mac, the web and the neutral look (and Android's Material look where it is not the web's), or for the neutral look alone"),
        }
        .map(|cell| metric_cell(name, kind, cell));
        rows.push_str(&format!(
            "Metric {{ name: {name:?}, kind: MetricKind::{variant}, length: {length}, ios: {ios}, macos: {macos}, web: {web}, neutral: {neutral}, material: {material}, terminal: {web} }},\n"
        ));
        if variant != "Style" {
            ids.push_str(&format!(
                "    /// `{name}`.\n    pub const {}: usize = {index};\n",
                name.replace('-', "_").to_ascii_uppercase()
            ));
        }
    }
    w.push_str("/// Every metric, in the schema's order.\npub const METRICS: &[Metric] = &[\n");
    w.push_str(&rows);
    w.push_str("];\n");
    w.push_str(
        "/// Where each metric that code reads is in [`METRICS`], by its name.\npub mod metric {\n",
    );
    w.push_str(&ids);
    w.push_str("}\n");
}

fn names_no_length(name: &str) -> bool {
    name.ends_with("-fill")
        || name.contains("-ground")
        || name == "grouped-separator"
        || [
            "-style",
            "-color",
            "-position",
            "-tint",
            "-font",
            "-weight",
            "-align",
            "-appearance",
            "-box-sizing",
            "-grow",
            "-wrap",
            "-shape",
        ]
        .iter()
        .any(|e| name.ends_with(e))
        || name.ends_with("-size") && name.contains("switch")
}

fn style_length_marker(name: &str, kind: &str, cells: &[MetricCell]) {
    match kind {
        "style" => assert!(
            names_no_length(name),
            "schema: metric {name}: a style row written on a length property says so: its kind is `style length`"
        ),
        "style length" => {
            assert!(
                !names_no_length(name),
                "schema: metric {name}: `style length` on a row whose property takes no length"
            );
            for cell in cells {
                let MetricCell::Text(text) = cell else {
                    continue;
                };
                let unit = ["%", "rem", "em", "px", "vw", "vh"]
                    .iter()
                    .find_map(|u| text.strip_suffix(u));
                assert!(
                    text == "unset"
                        || text == "auto"
                        || text.starts_with("-exact-")
                        || calc_length(text)
                        || unit.is_some_and(|n| n.parse::<f64>().is_ok_and(f64::is_finite)),
                    "schema: metric {name}: `style length` holds no length in a cell: {text}"
                );
            }
        }
        _ => {}
    }
}

fn calc_length(text: &str) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum T {
        Number,
        Length,
    }
    struct P<'a> {
        s: &'a [u8],
        i: usize,
    }
    impl P<'_> {
        fn space(&mut self) -> bool {
            let start = self.i;
            while self.s.get(self.i) == Some(&b' ') {
                self.i += 1;
            }
            self.i > start
        }
        fn sum(&mut self) -> Option<T> {
            let t = self.product()?;
            loop {
                let at = self.i;
                let spaced = self.space();
                match self.s.get(self.i) {
                    Some(b'+' | b'-') if spaced => {
                        self.i += 1;
                        if !self.space() {
                            return None;
                        }
                        (self.product()? == t).then_some(())?;
                    }
                    _ => {
                        self.i = at;
                        return Some(t);
                    }
                }
            }
        }
        fn product(&mut self) -> Option<T> {
            let mut t = self.value()?;
            loop {
                let at = self.i;
                self.space();
                match self.s.get(self.i) {
                    Some(&op @ (b'*' | b'/')) => {
                        self.i += 1;
                        self.space();
                        let r = self.value()?;
                        t = match (op, t, r) {
                            (b'*', T::Number, r) => r,
                            (b'*', l, T::Number) => l,
                            (b'/', l, T::Number) => l,
                            _ => return None,
                        };
                    }
                    _ => {
                        self.i = at;
                        return Some(t);
                    }
                }
            }
        }
        fn value(&mut self) -> Option<T> {
            if self.s.get(self.i) == Some(&b'(') {
                self.i += 1;
                self.space();
                let t = self.sum()?;
                self.space();
                (self.s.get(self.i) == Some(&b')')).then_some(())?;
                self.i += 1;
                return Some(t);
            }
            let start = self.i;
            if matches!(self.s.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            while self
                .s
                .get(self.i)
                .is_some_and(|c| c.is_ascii_digit() || *c == b'.')
            {
                self.i += 1;
            }
            let number = std::str::from_utf8(&self.s[start..self.i]).ok()?;
            number.parse::<f64>().ok().filter(|n| n.is_finite())?;
            let unit_start = self.i;
            while self
                .s
                .get(self.i)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'%')
            {
                self.i += 1;
            }
            match &self.s[unit_start..self.i] {
                b"" => Some(T::Number),
                b"px" | b"em" | b"rem" | b"vw" | b"vh" | b"%" => Some(T::Length),
                _ => None,
            }
        }
    }
    let Some(inner) = text.strip_prefix("calc(").and_then(|t| t.strip_suffix(')')) else {
        return false;
    };
    let mut p = P {
        s: inner.as_bytes(),
        i: 0,
    };
    p.space();
    let t = p.sum();
    p.space();
    t == Some(T::Length) && p.i == p.s.len()
}

fn exact_names(schema: &Schema) -> Vec<&str> {
    let lengths = schema.lengths.iter().map(String::as_str);
    let styles = schema.text_styles.iter().map(|s| s.0.as_str());
    let roles = schema.colors.iter().map(|c| c[0].as_str());
    lengths.chain(styles).chain(roles).collect()
}

fn hex_rgba(hex: &str) -> [u8; 4] {
    let h = hex
        .strip_prefix('#')
        .expect("schema: a tint is #rrggbb[aa]");
    assert!(matches!(h.len(), 6 | 8), "schema: a tint is #rrggbb[aa]");
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).expect("schema: a tint is hex");
    [
        byte(0),
        byte(2),
        byte(4),
        if h.len() == 8 { byte(6) } else { 255 },
    ]
}

fn write_controls(w: &mut String, rows: &[[String; 9]]) {
    w.push_str(concat!(
        "/// How a host honours a control's parameter (LLP 1121 D9).\n",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub enum Fidelity {\n",
        "    /// As written.\n    Exact,\n",
        "    /// Honoured, but the platform alters it.\n    BestEffort,\n",
        "    /// Not honoured: the platform's own stands.\n    None,\n",
        "}\n",
        "/// The hosts a control row has a column for, in its order.\n",
        "pub const CONTROL_HOSTS: [&str; 7] = [\"ios\", \"macos\", \"web\", \"linux\", \"windows\", \"terminal\", \"android\"];\n",
        "/// A control's parameter and each host's fidelity for it, with why.\n",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub struct ControlRow {\n",
        "    /// The control (`switch`, `field`, …).\n    pub control: &'static str,\n",
        "    /// A state part's state where the row is that state's (`disabled`).\n    pub state: Option<&'static str>,\n",
        "    /// `accent-color`, or the colour role it reads.\n    pub parameter: &'static str,\n",
        "    /// Per host, in `CONTROL_HOSTS`' order.\n    pub hosts: [(Fidelity, &'static str); 7],\n",
        "}\n",
    ));
    w.push_str(
        "/// The control-role table (LLP 1121 D9).\npub const CONTROLS: &[ControlRow] = &[\n",
    );
    for [control, parameter, hosts @ ..] in rows {
        let (name, state) = control
            .split_once(':')
            .map_or((control.as_str(), None), |(n, s)| (n, Some(s)));
        let cells: Vec<String> = hosts
            .iter()
            .map(|cell| {
                let (f, why) = cell.split_once(": ").unwrap_or((cell.as_str(), ""));
                let f = match f {
                    "exact" => "Exact",
                    "best-effort" => "BestEffort",
                    _ => "None",
                };
                format!("(Fidelity::{f}, {why:?})")
            })
            .collect();
        let _ = writeln!(
            w,
            "    ControlRow {{ control: {name:?}, state: {state:?}, parameter: {parameter:?}, hosts: [{}] }},",
            cells.join(", ")
        );
    }
    w.push_str("];\n");
}
