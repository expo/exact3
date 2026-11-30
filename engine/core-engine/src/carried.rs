//! What each node carries, for a comparison with the current engine's properties.
use super::*;

impl<const DATA: bool, const EDITS: bool> CoreEngine<'_, DATA, EDITS> {
    /// The session's journal lines, for a comparison of what each engine journals.
    #[doc(hidden)]
    pub fn journal_lines(&self) -> Vec<String> {
        let session = self.session.as_ref();
        session.map_or(vec![], |session| session.journal().to_vec())
    }
    /// The carried columns of the node a host numbers `node`: each property ordinal and
    /// its value written as the kernel's property value of that kind is.
    #[doc(hidden)]
    pub fn carried(&self, node: u32) -> Vec<(u16, String)> {
        use exact_core::scene_delta::columns::Value;
        let row = self
            .numbers
            .id(node)
            .zip(self.session.as_ref())
            .and_then(|(id, session)| session.reader().get(id));
        let Some(set) = row.and_then(|row| row.properties.carried()) else {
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
