//! What each node carries, for a comparison with the current engine's properties.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
{
    /// The session's journal lines, for a comparison of what each engine journals.
    #[doc(hidden)]
    pub fn journal_lines(&self) -> Vec<String> {
        let session = self.session.as_ref();
        session.map_or(vec![], |session| session.journal().to_vec())
    }
    fn properties(&self, node: u32) -> Option<exact_core::scene_delta::Properties> {
        let reader = self.session.as_ref()?.reader();
        let id = self
            .view
            .numbers
            .id(node)
            .or_else(|| reader.resolve(node))?;
        Some(reader.get(id)?.properties)
    }

    /// The retained strings of a published node, including absence, in field order.
    #[doc(hidden)]
    pub fn retained_strings(
        &self,
        node: u32,
        fields: &[exact_core::scene_delta::StringProperty],
    ) -> Result<Vec<Option<String>>, exact_core::CoreFault> {
        let props = self
            .properties(node)
            .ok_or(exact_core::CoreFault::StaleSlot)?;
        fields.iter().map(|&field| props.owned(field)).collect()
    }

    /// The carried columns of the node a host numbers `node`: each property ordinal and
    /// its value written as the kernel's property value of that kind is.
    #[doc(hidden)]
    pub fn carried(&self, node: u32) -> Vec<(u16, String)> {
        use exact_core::scene_delta::columns::Value;
        let Some(set) = self.properties(node).and_then(|props| props.carried()) else {
            return vec![];
        };
        let shown = |value: &Value| match value {
            Value::Str(s) => s.try_string().unwrap_or_default(),
            Value::Bool(b) => b.to_string(),
            Value::Int(n) => n.to_string(),
            Value::Float(bits) => format!("{:?}", f64::from_bits(*bits)),
        };
        (set.rows().iter())
            .map(|(column, value)| (*column, shown(value)))
            .collect()
    }
}

/// The native button's stacking policy is read only in a product with carried columns.
pub(super) fn button_policy(properties: &exact_core::scene_delta::Properties) -> bool {
    use exact_core::scene_delta::columns::Value;
    use exact_core_plan::vocab::PropId;
    let Some(set) = properties.carried() else {
        return false;
    };
    let Some(Value::Str(style)) = set.get(PropId::ButtonStyle as u16) else {
        return false;
    };
    let disabled = matches!(set.get(PropId::Disabled as u16), Some(Value::Bool(true)));
    style.with_str(|word| exact_schema::paint_order::button_policy(word, disabled))
}

/// Carried video media state for `<video>` nodes (`LLP 1042`).
#[cfg(exact_native)]
pub(super) struct VideoRow {
    pub(super) flags: u32,
    pub(super) src: String,
}

/// Read `<video>` playback attributes from carried columns (skipping `<audio>` nodes).
#[cfg(exact_native)]
pub(super) fn video_props(properties: &exact_core::scene_delta::Properties) -> Option<VideoRow> {
    use exact_core::scene_delta::{columns::Value, StringProperty};
    use exact_core_plan::vocab::PropId;
    if properties
        .owned(StringProperty::SemanticTag)
        .ok()
        .flatten()
        .as_deref()
        == Some("audio")
    {
        return None;
    }
    let set = properties.carried()?;
    let src = match set.get(PropId::Src as u16) {
        Some(Value::Str(s)) => s.try_string().ok()?,
        _ => String::new(),
    };
    let flag = |id: PropId, bit: u32| -> u32 {
        if matches!(set.get(id as u16), Some(Value::Bool(true))) {
            bit
        } else {
            0
        }
    };
    let is_url = src.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    });
    let has_other_scheme = !is_url
        && src.split_once(':').is_some_and(|(scheme, _)| {
            !scheme.is_empty()
                && !scheme.contains('/')
                && scheme
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        });
    let bundled = if !src.is_empty() && !is_url && !has_other_scheme {
        1 << 4
    } else {
        0
    };
    let paused = match set.get(PropId::Paused as u16) {
        Some(Value::Bool(v)) => *v,
        _ => match set.get(PropId::Autoplay as u16) {
            Some(Value::Bool(v)) => !*v,
            // Match HTML <video> default: paused unless playback is requested via `paused=false` or `autoplay=true`.
            _ => true,
        },
    };
    let flags = if paused { 1 << 0 } else { 0 }
        | flag(PropId::Loop, 1 << 1)
        | flag(PropId::Muted, 1 << 2)
        | flag(PropId::Playsinline, 1 << 3)
        | bundled;
    Some(VideoRow { flags, src })
}

/// Carried `PropId::Target` string on a link node (`LLP 1212.002` D3).
pub(super) fn target_prop(properties: &exact_core::scene_delta::Properties) -> Option<String> {
    use exact_core::scene_delta::columns::Value;
    use exact_core_plan::vocab::PropId;
    match properties.carried()?.get(PropId::Target as u16) {
        Some(Value::Str(s)) => s.try_string().ok(),
        _ => None,
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
{
    /// Where the node a host numbers `node` comes from in the plan, for a comparison that
    /// holds two engines' nodes to one place: the declaration that made it and, for a node
    /// a region mounted, its row's key, which is its address in the region's render. A
    /// generic method no product calls, so no product holds it.
    #[doc(hidden)]
    pub fn place(&self, node: u32) -> Option<(u32, Option<String>)> {
        let session = self.session.as_ref()?;
        let id = self
            .view
            .numbers
            .id(node)
            .or_else(|| session.reader().resolve(node))?;
        let core = session.core();
        let (_, site) = self.view.sites.site(core, id)?;
        let key = core
            .repeated_row(id)
            .and_then(|row| match row.fields().first() {
                Some(exact_core::keyed::Scalar::Utf8(key)) => Some(key.clone()),
                _ => None,
            });
        Some((site.declaration, key))
    }

    /// Each node of `nodes` that a windowed list owns as a row holder or a gap, as the
    /// core itself holds it: `(node, list, Ok(row))` for a holder and `(node, list, Err(gap))`
    /// for a gap numbered from one. Generic, so no product compiles or links it.
    #[doc(hidden)]
    pub fn windowed_children(&self, nodes: &[u32]) -> Vec<(u32, u32, Result<String, usize>)> {
        let Some(core) = self.session.as_ref().map(|s| s.core()) else {
            return Vec::new();
        };
        let reader = core.reader();
        nodes
            .iter()
            .filter_map(|&node| {
                let id = self.view.numbers.id(node)?;
                let (_, site) = self.view.sites.site(core, id)?;
                if site.declaration != exact_core_plan::lists::VIEW {
                    return None;
                }
                let parent = reader.get(id)?.layout?.parent?;
                let list = self.view.numbers.held(parent)?;
                let key = match core.repeated_row(id)?.fields().first()? {
                    exact_core::keyed::Scalar::Utf8(key) => key,
                    _ => return None,
                };
                if let Some(row) = key.strip_prefix("row/") {
                    Some((node, list, Ok(row.to_owned())))
                } else if let Some(gap) = key.strip_prefix("gap/") {
                    let ordinal = gap.parse::<usize>().ok()? + 1;
                    Some((node, list, Err(ordinal)))
                } else {
                    None
                }
            })
            .collect()
    }
}
