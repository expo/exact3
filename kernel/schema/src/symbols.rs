use alloc::format;
use alloc::string::String;

/// The Apple image key a `symbol:` role draws: an `sf/<name>`'s own
/// name, a token's SF Symbol or baked template key (LLP 1121 D10), or a portable role's
/// Apple name; "" for a role with none, which draws no glyph. A role is read
/// by any of its spellings, as the compiler reads a literal source: a
/// computed `symbol:house` or `symbol:gear` draws what the literal would.
pub fn apple_symbol_name(role: &str) -> &str {
    if let Some(icon) = Icon::parse(role) {
        return icon.apple_template().unwrap_or(icon.sf);
    }
    role.strip_prefix("sf/")
        .or_else(|| crate::symbol(portable_role(role)).map(|s| s.0))
        .unwrap_or("")
}

/// The portable role `name` spells (itself, Apple's name for it or a table
/// alias), or `name` as given when it spells none.
fn portable_role(name: &str) -> &str {
    crate::symbol_role(name).unwrap_or(name)
}

/// An icon token's source form, as the build writes it after `symbol:`
/// (LLP 1121 D10): `icon|<sf>|<view_box>|<path>|<svg>`, each empty for none.
///
/// The `<path>` of an icon whose SVG fills even-odd starts `evenodd:` (stage
/// 14 C2): `evenodd:M…;M…`, every `;` path by that one rule; a nonzero
/// icon's is its `d`s alone. This type is the ONE reader of either:
/// [`Icon::parse`] for a source, [`Icon::of_row`] for a row's fields; nothing
/// else slices them (a guard test scans the hosts and tools for it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icon<'a> {
    /// The SF Symbol Apple draws.
    pub sf: &'a str,
    /// The SVG's viewBox, `min-x min-y width height`.
    pub view_box: &'a str,
    /// Its paths' `d`, drawn as a template (filled), its rule's marker
    /// stripped; empty for an SVG drawn from a file or an Apple raster asset.
    pub path: &'a str,
    /// The SVG's path under `assets/`.
    pub svg: &'a str,
    /// Its paths are filled even-odd (the `evenodd:` marker), else nonzero.
    pub even_odd: bool,
}

impl<'a> Icon<'a> {
    /// The marker an even-odd icon's path starts with (stage 14 C2).
    pub const EVEN_ODD: &'static str = "evenodd:";

    /// The icon a name after `symbol:` is, when it is one.
    pub fn parse(name: &'a str) -> Option<Icon<'a>> {
        let mut parts = name.strip_prefix("icon|")?.splitn(4, '|');
        let (sf, view_box, path, svg) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        Icon::of_row(sf, view_box, path, svg)
    }

    /// The icon a plan `icons` row is, from its fields as stored (its path
    /// with its rule's marker, as in the source form): what every reader of
    /// the table builds. `None` for a rule it doesn't know, a marker with no
    /// path (or only whitespace), or a second `:` after the marker.
    pub fn of_row(sf: &'a str, view_box: &'a str, path: &'a str, svg: &'a str) -> Option<Icon<'a>> {
        let (path, even_odd) = match path.split_once(':') {
            None => (path, false),
            Some(("evenodd", d)) if !d.trim().is_empty() && !d.contains(':') => (d, true),
            Some(_) => return None,
        };
        Some(Icon {
            sf,
            view_box,
            path,
            svg,
            even_odd,
        })
    }

    /// A monochrome template without an SF Symbol is keyed by its asset name.
    /// The host looks up that key in the baked catalogue, never on disk.
    pub fn apple_template(&self) -> Option<&'a str> {
        (self.sf.is_empty() && !self.path.is_empty() && !self.svg.is_empty()).then_some(self.svg)
    }

    /// The file the Apple build rasterizes, when neither an SF Symbol nor
    /// a template path supplies the icon.
    pub fn apple_asset(&self) -> Option<&'a str> {
        (self.sf.is_empty() && self.path.is_empty() && !self.svg.is_empty()).then_some(self.svg)
    }

    /// The source form a host reads, after `symbol:` (as the build writes a
    /// literal, and the runner a computed source from a row).
    pub fn form(&self) -> String {
        let rule = if self.even_odd { Self::EVEN_ODD } else { "" };
        format!(
            "icon|{}|{}|{rule}{}|{}",
            self.sf, self.view_box, self.path, self.svg
        )
    }
}

/// A symbol's path for a host that draws paths (LLP 1035.004 D1, LLP 1121
/// D10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolPath<'a> {
    /// Its paths' `d`, joined by `;` (an icon's SVG may hold several, each
    /// filled on its own).
    pub d: &'a str,
    /// Filled, else stroked (a role's outline).
    pub filled: bool,
    /// Filled even-odd (a `-fill` role's silhouette, or an icon whose SVG
    /// says so, stage 14 C2), else nonzero.
    pub even_odd: bool,
    /// Its viewBox, `min-x min-y width height`: a role's is `0 0 24 24`.
    pub view_box: &'a str,
}

/// Whose shapes a host that draws paths gives the roles (LLP 1115.001 D14):
/// the schema's `symbolGlyphs`, where a platform's own symbols draw a role
/// differently from the table's path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SymbolSet {
    /// The table's own paths: the web's, and the Linux desktop's neutral
    /// look (LLP 1115.000 D17).
    #[default]
    Web,
    /// Windows: Segoe Fluent Icons' shapes.
    Fluent,
    /// Android: Material Symbols' shapes.
    Material,
}

/// The path a name after `symbol:` draws: a role, an icon token's form, or
/// `sf/<name>` that is a role's Apple name; `None` for a name no path draws.
pub fn symbol_path(name: &str) -> Option<SymbolPath<'_>> {
    symbol_path_in(name, SymbolSet::Web)
}

/// [`symbol_path`] for a host that draws `set`'s shapes: a role that set
/// draws as its own takes that shape, by any of its spellings, as the
/// lowering reads a literal (`sf/chevron.backward` is `back`). An icon
/// token is the author's own image and draws as written.
pub fn symbol_path_in(name: &str, set: SymbolSet) -> Option<SymbolPath<'_>> {
    if let Some(icon) = Icon::parse(name) {
        return (!icon.path.is_empty()).then_some(SymbolPath {
            d: icon.path,
            filled: true,
            even_odd: icon.even_odd,
            view_box: icon.view_box,
        });
    }
    let role = match name.strip_prefix("sf/") {
        Some(sf) => crate::SYMBOL_ROLES
            .iter()
            .copied()
            .find(|r| crate::symbol(r).is_some_and(|s| s.0 == sf))?,
        None => portable_role(name),
    };
    let platform = match set {
        SymbolSet::Web => None,
        SymbolSet::Fluent => Some("fluent"),
        SymbolSet::Material => Some("material"),
    };
    let (d, filled) = match platform.and_then(|p| crate::symbol_glyph(role, p)) {
        Some(glyph) => glyph,
        None => crate::symbol(role).map(|(_, d, filled)| (d, filled))?,
    };
    Some(SymbolPath {
        d,
        filled,
        even_odd: filled,
        view_box: "0 0 24 24",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_and_a_roles_apple_name_have_paths() {
        let icon = "icon|bubble.left|0 -960 960 960|M0 0h1Z|icons/reply.svg";
        assert_eq!(apple_symbol_name(icon), "bubble.left");
        let path = symbol_path(icon).unwrap();
        assert_eq!(
            (path.d, path.filled, path.even_odd, path.view_box),
            ("M0 0h1Z", true, false, "0 -960 960 960")
        );
        assert_eq!(symbol_path("icon||0 0 24 24||icons/two.svg"), None);
        let back = crate::symbol("back").unwrap();
        let role = symbol_path("back").unwrap();
        assert_eq!(
            (role.d, role.filled, role.view_box),
            (back.1, back.2, "0 0 24 24")
        );
        assert_eq!(symbol_path(&format!("sf/{}", back.0)), Some(role));
        assert_eq!(symbol_path("sf/flag.checkered"), None);
        assert_eq!(apple_symbol_name("sf/flag.checkered"), "flag.checkered");
        assert!(symbol_path_in("back", SymbolSet::Material).is_some());
    }

    #[test]
    fn even_odd_icon_round_trips_and_rejects_malformed_markers() {
        let source = "icon||0 0 24 24|evenodd:M0 0h4v4H0Z;M1 1h2v2H1Z|icons/ring.svg";
        let icon = Icon::parse(source).unwrap();
        assert!(icon.even_odd);
        assert_eq!(icon.path, "M0 0h4v4H0Z;M1 1h2v2H1Z");
        assert_eq!(icon.form(), source);
        let path = symbol_path(source).unwrap();
        assert_eq!(
            (path.d, path.filled, path.even_odd),
            ("M0 0h4v4H0Z;M1 1h2v2H1Z", true, true)
        );
        assert!(Icon::parse("icon||0 0 24 24|evenodd:|icons/bad.svg").is_none());
        assert!(Icon::parse("icon||0 0 24 24|evenodd:evenodd:M0 0|icons/bad.svg").is_none());
        assert!(Icon::parse("icon||0 0 24 24|nonzero:M0 0|icons/bad.svg").is_none());
    }
}
