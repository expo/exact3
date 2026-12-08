//! Restore a direct colour reader without projecting the route again.
use super::{same_code, same_tables, value, Delta, Publication, Record};
use crate::{census::Census, paint_ranges::Shift, plan::Plan as WebPlan};
use exact_kernel::{style::theme::Kind, Color, ColorValue, StyleId};
use exact_plan::{BindingsRow, Code, Plan, Value};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(super) type Omitted = BTreeMap<String, BTreeMap<usize, String>>;
const COLOR: StyleId = StyleId::TextColor;

pub(crate) fn direct(site: &Json) -> Option<(&str, &str)> {
    let record = site["origins"]["omitted"][COLOR.name()].get("record")?;
    let applying = &record["applying"];
    let node = &site["site"]["source"];
    // A shared or imported declaration requires the full provenance publisher.
    if applying["file"] != "app.contract"
        || record["declaration"]["file"] != "app.forma"
        || record["alias"]["file"] != "app.forma"
        || site["file"] != applying["file"]
        || applying["start"].as_u64()? < node["start"].as_u64()?
        || applying["end"].as_u64()? > node["end"].as_u64()?
        || site.get("selections").is_some()
    {
        return None;
    }
    Some((record["dial"].as_str()?, record["token"].as_str()?))
}

pub(crate) fn literal_color(text: &str) -> bool {
    Color::parse(text).is_some()
        || matches!(
            ColorValue::parse_light_dark(text),
            Some(ColorValue::LightDark(..))
        )
}

impl Publication {
    pub(super) fn author_color(
        &self,
        candidate: &WebPlan,
        name: &str,
        shift: Shift,
        #[cfg(test)] seed: super::Seed,
    ) -> Result<Delta, &'static str> {
        let readers = self
            .omitted
            .get(name)
            .ok_or("no retained direct colour readers")?;
        let start = crate::edit_timing::start();
        let added = added_bindings(
            &self.plan,
            candidate,
            readers,
            #[cfg(test)]
            seed,
        )
        .ok_or("a first colour changed more than the omitted paint bindings")?;
        if start.is_some() {
            crate::edit_timing::finish(
                start,
                "compare paint plan",
                serde_json::json!({"bindings":candidate.bindings.len(),"changes":added.len()}),
            );
        }
        let lowering = crate::edit_timing::start();
        let mut styles = BTreeMap::new();
        let mut paired_color = false;
        let added = added.into_iter();
        #[cfg(test)]
        let added = added.skip(usize::from(seed == super::Seed::DropReaderSet));
        for (site, (binding, token, following)) in added {
            let record = self
                .records
                .get(&site)
                .and_then(Option::as_ref)
                .ok_or("no unique retained record for a restored colour reader")?;
            let (css, themed) = crate::mode::leaf(
                candidate,
                &binding,
                &token,
                &[0].into(),
                &mut Census::default(),
            )
            .map_err(|_| "the restored colour has no fixed declaration")?;
            if !themed || css.root_height {
                return Err("the restored colour changes the declaration policy");
            }
            paired_color |= css.paired;
            let offset = record
                .parts
                .iter()
                .find(|(binding, _)| *binding >= following)
                .map_or(record.css.len(), |(_, range)| range.start);
            #[cfg(test)]
            let offset = if seed == super::Seed::AppendColor {
                record.css.len()
            } else {
                offset
            };
            let mut style = record.css.clone();
            style.insert_str(offset, &css.text);
            styles.insert(site, style);
        }
        let dial_sites = styles
            .keys()
            .map(|&site| (site, COLOR.name()))
            .collect::<Vec<_>>();
        if lowering.is_some() {
            crate::edit_timing::finish(
                lowering,
                "lower paint declarations",
                serde_json::json!({"style_records":styles.len(),"origin_patches":dial_sites.len(),
                    "route_boots":0,"route_projections":0,"scratch_html":0,"ranges":0,"sites":0}),
            );
        }
        Ok(Delta {
            styles,
            shift,
            records: BTreeMap::<usize, Record>::new(),
            dial_sites,
            paired_color,
        })
    }
}

type Added = BTreeMap<usize, (BindingsRow, Value, usize)>;

fn added_bindings(
    before: &Plan,
    after: &Plan,
    readers: &BTreeMap<usize, String>,
    #[cfg(test)] seed: super::Seed,
) -> Option<Added> {
    if before.nodes.len() != after.nodes.len()
        || before.bindings.len().checked_add(readers.len())? != after.bindings.len()
        || !before.axes.is_empty()
        || !after.axes.is_empty()
        || !before.looks.is_empty()
        || !after.looks.is_empty()
    {
        return None;
    }
    let mut masked = after.clone();
    let names = readers
        .values()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let mut themes = BTreeSet::new();
    masked.theme.retain(|row| {
        let name = after.str(row.name);
        if names.contains(name)
            && Kind::of(row.kind) == Some(Kind::Color)
            && row.slices.len == 0
            && after.str(row.role).is_empty()
            && literal_color(after.str(row.value))
        {
            themes.insert(name);
            false
        } else {
            true
        }
    });
    if themes != names {
        return None;
    }
    let mut added = BTreeMap::new();
    let mut accounted = HashMap::<Code, usize>::new();
    let same_strings = before.strings == after.strings;
    let mut masked_nodes = Vec::with_capacity(after.nodes.len());
    for (site, (old_node, new_node)) in before.nodes.iter().zip(after.nodes.iter()).enumerate() {
        let mut old_rows = old_node
            .bindings
            .iter()
            .map(|id| (id.0 as usize, before.binding(id)))
            .peekable();
        for id in new_node.bindings.iter() {
            let next = after.binding(id);
            let same = |old: &BindingsRow| {
                (BindingsRow {
                    expr: old.expr,
                    ..next
                }) == *old
                    && same_code(before, old.expr, after, next.expr, same_strings)
            };
            if let Some((_, old)) = old_rows.next_if(|(_, old)| same(old)) {
                if old.kind == exact_plan::BindingKind::Style
                    && matches!(
                        StyleId::from_bit(old.id.into()),
                        Some(StyleId::ColorScheme | StyleId::Mode)
                    )
                {
                    return None;
                }
                *accounted.entry(old.expr).or_default() += 1;
                continue;
            }
            let token = value(after, next.expr)?;
            let following = old_rows.peek().map_or(usize::MAX, |(id, _)| *id);
            if !super::eligible(&next)
                || next.id != COLOR as u16
                || token.as_str()? != readers.get(&site)?
                || added.insert(site, (next, token, following)).is_some()
            {
                return None;
            }
        }
        if old_rows.next().is_some() {
            return None;
        }
        let mut node = new_node;
        node.bindings = old_node.bindings;
        masked_nodes.push(node);
    }
    masked.nodes = exact_plan::Rows::from(masked_nodes);
    if added.len() != readers.len() || accounted.values().sum::<usize>() != before.bindings.len() {
        return None;
    }
    masked.bindings.clone_from(&before.bindings);
    if !same_tables(
        before.clone(),
        masked,
        same_strings,
        #[cfg(test)]
        seed,
    ) {
        return None;
    }
    // Existing non-binding programs keep their positions and meaning.
    let mut unchanged = true;
    before.each_code(&mut |code| {
        if let Some(remaining) = accounted.get_mut(&code).filter(|n| **n > 0) {
            *remaining -= 1;
        } else {
            unchanged &= same_code(before, code, after, code, same_strings);
        }
    });
    unchanged.then_some(added)
}
