//! The development envelope retains intent before a compatible binding disappears.
use super::{selection_sites::LineStarts, SourceMap};
use serde_json::{json, Value};
impl SourceMap {
    /// Omitted row records retained by lowering, before envelope construction.
    #[doc(hidden)]
    pub fn omitted_style_record_count(&self) -> usize {
        self.sites.nodes.iter().map(|site| site.omitted.len()).sum()
    }

    pub(super) fn omitted_sites(&self, lines: &mut LineStarts) -> Result<Value, String> {
        let mut records = serde_json::Map::new();
        let mut designs = vec![];
        for (source, text) in self.sources.texts.iter().enumerate() {
            if self.sources.app_design_source == Some(source)
                || self
                    .sources
                    .home(source)
                    .is_some_and(|p| p.ends_with(".forma"))
            {
                designs.push((
                    source,
                    exact_forma::parse(text).map_err(|e| format!("{e:?}"))?,
                ));
            }
        }
        for (node, site) in self.sites.nodes.iter().enumerate() {
            for (row, applying, name) in &site.omitted {
                let key = (((node as u64) << 32) | *row as u64).to_string();
                let refuse = |id: &str| json!({"refused":format!("{id}: omitted `{name}` needs supported provenance; use one unconditional alias to an inherited dial and rebuild development sites")});
                if site.rows.iter().any(|(r, _)| r == row) {
                    continue;
                }
                let found: Vec<_> = designs
                    .iter()
                    .filter_map(|(source, d)| {
                        d.tokens
                            .iter()
                            .find(|t| t.name.value == *name)
                            .map(|t| (*source, d, t))
                    })
                    .collect();
                let winner = found
                    .iter()
                    .find(|(source, _, _)| Some(*source) == self.sources.app_design_source)
                    .or(match found.as_slice() {
                        [only] => Some(only),
                        _ => None,
                    });
                let record = if let Some((source, design, token)) = winner {
                    let dial = design
                        .dials
                        .iter()
                        .find(|d| d.name.value == token.value.value.trim());
                    if !token.whens.is_empty() {
                        refuse("dial-provenance.when")
                    } else if let Some(dial) = dial.filter(|d| d.value.value.trim() == "inherit") {
                        if dial.kind.name() != "color" {
                            records.insert(key, json!({"refused":format!("dial-provenance.kind: omitted `{name}` is not a colour; query an omitted colour, or rebuild after length provenance is supported")}));
                            continue;
                        }
                        let applying = self.selection_range(*applying, lines)?;
                        let mut range =
                            |line, col| self.declaration_range(*source, line, col, lines);
                        json!({"token":name,"applying":applying,
                            "alias":range(token.name.line,token.name.col)?,"dial":dial.name.value,
                            "declaration":range(dial.name.line,dial.name.col)?,"kind":dial.kind.name(),"value":"inherit"})
                    } else {
                        refuse("dial-provenance.chain")
                    }
                } else {
                    refuse("dial-provenance.chain")
                };
                records.insert(key, record);
            }
        }
        Ok(Value::Object(records))
    }
}
