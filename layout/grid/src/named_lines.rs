#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::collections::BTreeMap;
use exact_layout::GridLine;

/// Named lines in an unrepeated explicit track list. Lookup is done before
/// constructing the computed grid item style (CSS Grid 2 §8.3).
#[derive(Clone, Debug, Default)]
pub struct GridLineNames(BTreeMap<String, i32>);

impl GridLineNames {
    #[inline]
    pub fn split_template(template: &str) -> Result<(String, Self), &'static str> {
        let mut names = Self::default();
        let mut tracks = Vec::new();
        let mut rest = template.trim();
        while let Some(first) = rest.chars().next() {
            if first == '[' {
                let (group, tail) = rest[1..].split_once(']').ok_or("grid-line")?;
                let line = i32::try_from(tracks.len() + 1).map_err(|_| "grid-line")?;
                for name in group.split_ascii_whitespace() {
                    if !valid_name(name) {
                        return Err("grid-line");
                    }
                    names.0.entry(name.to_owned()).or_insert(line);
                }
                rest = tail.trim_start();
                continue;
            }
            let mut parens = 0usize;
            let mut end = rest.len();
            for (at, ch) in rest.char_indices() {
                match ch {
                    '(' => parens += 1,
                    ')' => parens = parens.checked_sub(1).ok_or("grid-line")?,
                    '[' | ']' if parens != 0 => return Err("grid-line"),
                    '[' | '\t' | '\n' | '\r' | '\u{c}' | ' ' if parens == 0 => {
                        end = at;
                        break;
                    }
                    ']' => return Err("grid-line"),
                    _ => (),
                }
            }
            if parens != 0 {
                return Err("grid-line");
            }
            tracks.push(&rest[..end]);
            rest = rest[end..].trim_start();
        }
        if tracks.is_empty()
            || tracks
                .iter()
                .any(|track| track.starts_with("repeat(") || matches!(*track, "subgrid" | "none"))
        {
            return Err("grid-line");
        }
        Ok((tracks.join(" "), names))
    }

    /// The implicit named lines of a `grid-template-areas` value, one quoted
    /// row a string (CSS Grid 2 §7.3.2): each area's `name-start` and
    /// `name-end` lines, for the block axis and the inline axis. Each named
    /// area is a rectangle; `.` cells are unnamed.
    #[inline]
    pub fn from_areas(rows: &[&str]) -> Result<[Self; 2], &'static str> {
        let cells: Vec<Vec<&str>> = rows
            .iter()
            .map(|row| row.split_ascii_whitespace().collect())
            .collect();
        let width = cells.first().map_or(0, Vec::len);
        if width == 0 || cells.iter().any(|row| row.len() != width) {
            return Err("grid-area");
        }
        let mut bounds: BTreeMap<&str, [usize; 4]> = BTreeMap::new();
        for (r, row) in cells.iter().enumerate() {
            for (c, &name) in row.iter().enumerate() {
                if name.chars().all(|ch| ch == '.') {
                    continue;
                }
                if !valid_name(name) {
                    return Err("grid-area");
                }
                let b = bounds.entry(name).or_insert([r, r + 1, c, c + 1]);
                *b = [b[0].min(r), b[1].max(r + 1), b[2].min(c), b[3].max(c + 1)];
            }
        }
        let mut lines = [Self::default(), Self::default()];
        for (&name, &[r0, r1, c0, c1]) in &bounds {
            // A name must fill its rectangle and nothing else.
            let filled = (r0..r1).all(|r| (c0..c1).all(|c| cells[r][c] == name));
            let count = cells.iter().flatten().filter(|&&cell| cell == name).count();
            if !filled || count != (r1 - r0) * (c1 - c0) {
                return Err("grid-area");
            }
            for (axis, [start, end]) in [[r0, r1], [c0, c1]].into_iter().enumerate() {
                let line = |at: usize| i32::try_from(at + 1).map_err(|_| "grid-area");
                lines[axis]
                    .0
                    .entry(format!("{name}-start"))
                    .or_insert(line(start)?);
                lines[axis]
                    .0
                    .entry(format!("{name}-end"))
                    .or_insert(line(end)?);
            }
        }
        Ok(lines)
    }

    /// Adds another set's names: a name both give keeps its first line, in
    /// line order, whichever set gave it.
    #[inline]
    pub fn merge(&mut self, other: &Self) {
        for (name, &line) in &other.0 {
            self.0
                .entry(name.clone())
                .and_modify(|first| *first = (*first).min(line))
                .or_insert(line);
        }
    }

    /// The rows and columns a `grid-template-areas` value gives the explicit
    /// grid (CSS Grid 2 §7.3.2), whether or not an item names an area.
    #[inline]
    pub fn area_tracks(rows: &[&str]) -> [usize; 2] {
        let columns = rows
            .first()
            .map_or(0, |row| row.split_ascii_whitespace().count());
        [rows.len(), columns]
    }

    /// A placement edge named `name` (CSS Grid 2 §8.3.1): the first line
    /// named `name-start` for a start edge or `name-end` for an end edge,
    /// which an area also gives, else the first line named `name`.
    #[inline]
    pub fn resolve_edge(&self, name: &str, end: bool) -> Result<GridLine, &'static str> {
        let implicit = format!("{name}-{}", if end { "end" } else { "start" });
        self.0
            .get(&implicit)
            .or_else(|| self.0.get(name))
            .copied()
            .map(GridLine::Line)
            .ok_or("grid-line")
    }

    #[inline]
    pub fn resolve(&self, name: &str) -> Result<GridLine, &'static str> {
        if self.0.contains_key(&format!("{name}-start"))
            || self.0.contains_key(&format!("{name}-end"))
        {
            return Err("grid-line");
        }
        self.0
            .get(name)
            .copied()
            .map(GridLine::Line)
            .ok_or("grid-line")
    }
}

#[inline]
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    !matches!(
        name,
        "auto" | "span" | "initial" | "inherit" | "unset" | "revert" | "revert-layer"
    ) && chars
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || matches!(ch, '_' | '-'))
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_give_implicit_lines_and_edges_prefer_them() {
        let [rows, columns] =
            GridLineNames::from_areas(&["head head side", "main . side"]).unwrap();
        assert_eq!(columns.resolve_edge("head", false), Ok(GridLine::Line(1)));
        assert_eq!(columns.resolve_edge("head", true), Ok(GridLine::Line(3)));
        assert_eq!(columns.resolve_edge("side", false), Ok(GridLine::Line(3)));
        assert_eq!(rows.resolve_edge("side", true), Ok(GridLine::Line(3)));
        assert_eq!(rows.resolve_edge("main", false), Ok(GridLine::Line(2)));
        assert_eq!(columns.resolve_edge("missing", false), Err("grid-line"));
        for bad in [&["a b a"][..], &["a a", "a b", "b b"], &["a", "b c"]] {
            assert_eq!(GridLineNames::from_areas(bad).unwrap_err(), "grid-area");
        }
        let (_, mut explicit) = GridLineNames::split_template("[side] 5px [x] 6px").unwrap();
        explicit.merge(&columns);
        assert_eq!(explicit.resolve_edge("side", false), Ok(GridLine::Line(3)));
        assert_eq!(explicit.resolve_edge("x", false), Ok(GridLine::Line(2)));
    }

    /// An explicit `a-start` on line 2 and an area's on line 1: the first
    /// line wins in either order of merging.
    #[test]
    fn coincident_names_keep_the_first_line_in_either_order() {
        let [_, columns] = GridLineNames::from_areas(&["a b"]).unwrap();
        let (_, explicit) = GridLineNames::split_template("[x] 20px [a-start] 20px").unwrap();
        let mut one = explicit.clone();
        one.merge(&columns);
        let mut other = columns.clone();
        other.merge(&explicit);
        for lines in [one, other] {
            assert_eq!(lines.resolve_edge("a", false), Ok(GridLine::Line(1)));
            assert_eq!(lines.resolve_edge("x", false), Ok(GridLine::Line(1)));
            assert_eq!(lines.resolve_edge("b", false), Ok(GridLine::Line(2)));
        }
        assert_eq!(GridLineNames::area_tracks(&["a b c", "d e f"]), [2, 3]);
    }

    #[test]
    fn duplicate_names_select_the_first_explicit_line() {
        let (sizes, lines) =
            GridLineNames::split_template("[a] minmax(25px, 1fr) [b a] 32px [end]").unwrap();
        assert_eq!(sizes, "minmax(25px, 1fr) 32px");
        assert_eq!(lines.resolve("a"), Ok(GridLine::Line(1)));
        assert_eq!(lines.resolve("b"), Ok(GridLine::Line(2)));
        assert_eq!(lines.resolve("end"), Ok(GridLine::Line(3)));
        assert_eq!(lines.resolve("missing"), Err("grid-line"));
        let (_, ambiguous) =
            GridLineNames::split_template("[slot-start] 16px [slot] 12px").unwrap();
        assert_eq!(ambiguous.resolve("slot"), Err("grid-line"));
        for unsupported in [
            "[a] repeat(2, 10px)",
            "[auto] 10px",
            "[bad 10px",
            "[a] subgrid",
        ] {
            assert_eq!(
                GridLineNames::split_template(unsupported).unwrap_err(),
                "grid-line"
            );
        }
    }
}
