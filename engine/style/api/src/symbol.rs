//! Portable symbol roles and icon token decoding (LLP 1116.007 D3.1, LLP 1121 D10, LLP 1210.000 D1).

include!(concat!(env!("OUT_DIR"), "/symbol_schema.rs"));

/// An icon token's source form after `symbol:` (LLP 1121 D10):
/// `icon|<sf>|<view_box>|<path>|<svg>`, each empty for none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icon<'a> {
    /// The SF Symbol Apple draws.
    pub sf: &'a str,
    /// The SVG's viewBox, `min-x min-y width height`.
    pub view_box: &'a str,
    /// Its paths' `d`, drawn as a template (filled), its rule's marker stripped.
    pub path: &'a str,
    /// The SVG's path under `assets/`.
    pub svg: &'a str,
    /// Its paths are filled even-odd (the `evenodd:` marker), else nonzero.
    pub even_odd: bool,
}

impl<'a> Icon<'a> {
    /// The marker an even-odd icon's path starts with.
    pub const EVEN_ODD: &'static str = "evenodd:";

    /// The icon a name after `symbol:` is, when it is one.
    pub fn parse(name: &'a str) -> Option<Icon<'a>> {
        let mut parts = name.strip_prefix("icon|")?.splitn(4, '|');
        let (sf, view_box, path, svg) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        Icon::of_row(sf, view_box, path, svg)
    }

    /// The icon a plan `icons` row is, from its stored fields.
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

    /// The file the Apple build rasterizes, when neither an SF Symbol nor
    /// a template path supplies the icon.
    pub fn apple_asset(&self) -> Option<&'a str> {
        (self.sf.is_empty() && self.path.is_empty() && !self.svg.is_empty()).then_some(self.svg)
    }

    /// The source form a host reads, after `symbol:`.
    pub fn form(&self) -> alloc::string::String {
        let rule = if self.even_odd { Self::EVEN_ODD } else { "" };
        alloc::format!(
            "icon|{}|{}|{rule}{}|{}",
            self.sf,
            self.view_box,
            self.path,
            self.svg
        )
    }
}

/// The portable role `name` spells (itself, Apple's name for it or a table
/// alias), or `name` as given when it spells none.
fn portable_role(name: &str) -> &str {
    symbol_role(name).unwrap_or(name)
}

/// The Apple system symbol a `symbol:` role draws: an `sf/<name>`'s own
/// name, an icon token's SF Symbol (LLP 1121 D10), or a portable role's
/// Apple name; `""` for a role with none.
pub fn apple_symbol_name(role: &str) -> &str {
    if let Some(icon) = Icon::parse(role) {
        return icon.sf;
    }
    role.strip_prefix("sf/")
        .or_else(|| symbol(portable_role(role)).map(|s| s.0))
        .unwrap_or("")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolPath<'a> {
    pub d: &'a str,
    pub filled: bool,
    pub even_odd: bool,
    pub view_box: &'a str,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SymbolSet {
    #[default]
    Web,
    Fluent,
    Material,
}

pub fn symbol_path(name: &str) -> Option<SymbolPath<'_>> {
    symbol_path_in(name, SymbolSet::Web)
}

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
        Some(sf) => SYMBOL_ROLES
            .iter()
            .copied()
            .find(|r| symbol(r).is_some_and(|s| s.0 == sf))?,
        None => portable_role(name),
    };
    let platform = match set {
        SymbolSet::Web => None,
        SymbolSet::Fluent => Some("fluent"),
        SymbolSet::Material => Some("material"),
    };
    let (d, filled) = match platform.and_then(|p| symbol_glyph(role, p)) {
        Some(glyph) => glyph,
        None => symbol(role).map(|(_, d, filled)| (d, filled))?,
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
    fn apple_symbol_name_resolves_icons_sf_and_portable_roles() {
        assert_eq!(apple_symbol_name("sf/flag.checkered"), "flag.checkered");
        assert_eq!(
            apple_symbol_name("icon|heart|0 0 24 24|evenodd:M0 0h1Z|x.svg"),
            "heart"
        );
        let home = symbol("home").expect("home role");
        assert_eq!(apple_symbol_name("home"), home.0);
        assert_eq!(apple_symbol_name("house"), home.0);
        assert_eq!(apple_symbol_name("no-such-role"), "");
    }
}
