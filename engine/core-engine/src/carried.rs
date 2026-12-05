//! What each node carries, for a comparison with the current engine's properties.
use super::*;

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
{
    /// The session's journal lines, for a comparison of what each engine journals.
    #[doc(hidden)]
    pub fn journal_lines(&self) -> Vec<String> {
        let session = self.session.as_ref();
        session.map_or(vec![], |session| session.journal().to_vec())
    }
    fn properties(&self, node: u32) -> Option<exact_core::scene_delta::Properties> {
        let id = self.numbers.id(node)?;
        Some(self.session.as_ref()?.reader().get(id)?.properties)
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
    use exact_scene_schema::PropId;
    let Some(set) = properties.carried() else {
        return false;
    };
    let Some(Value::Str(style)) = set.get(PropId::ButtonStyle as u16) else {
        return false;
    };
    let disabled = matches!(set.get(PropId::Disabled as u16), Some(Value::Bool(true)));
    style.with_str(|word| exact_style_api::paint_order::button_policy(word, disabled))
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
{
    /// Where the node a host numbers `node` comes from in the plan, for a comparison that
    /// holds two engines' nodes to one place: the declaration that made it and, for a node
    /// a region mounted, its row's key, which is its address in the region's render. A
    /// generic method no product calls, so no product holds it.
    #[doc(hidden)]
    pub fn place(&self, node: u32) -> Option<(u32, Option<String>)> {
        let id = self.numbers.id(node)?;
        let core = self.session.as_ref()?.core();
        let (_, site) = self.sites.site(core, id)?;
        let key = core
            .repeated_row(id)
            .and_then(|row| match row.fields().first() {
                Some(exact_core::keyed::Scalar::Utf8(key)) => Some(key.clone()),
                _ => None,
            });
        Some((site.declaration, key))
    }
}
