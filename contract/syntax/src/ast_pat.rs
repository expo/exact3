//! Record pattern destructuring AST (`LLP 1217.004` R2/R3).

use crate::Span;

/// A closed nominal record destructuring pattern `{ field, field: alias, nested: { ... } }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordPat {
    /// Pattern entries in written order (always non-empty).
    pub fields: Vec<RecordPatField>,
    /// Span of the `{ ... }` pattern.
    pub span: Span,
}

/// One field entry inside a [`RecordPat`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordPatField {
    /// Field name on the record (or `key`/`value` on `MapEntry`).
    pub field: String,
    /// Span of the field name (for `type-unknown-field` diagnostics).
    pub field_span: Span,
    /// Either a local binding or a nested record pattern.
    pub kind: RecordPatKind,
}

/// Binding target for a [`RecordPatField`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordPatKind {
    /// Bind the field value to local `name` at `span`.
    Bind {
        /// Local variable name introduced into scope.
        name: String,
        /// Where the local name was written.
        span: Span,
    },
    /// Recursively destructure the field as a nested record.
    Nested(RecordPat),
}

impl RecordPat {
    /// Collect every leaf `(local_name, bind_span)` bound by this pattern in written order.
    pub fn bound_names(&self) -> Vec<(String, Span)> {
        let mut out = Vec::new();
        self.collect_names(&mut out);
        out
    }

    fn collect_names(&self, out: &mut Vec<(String, Span)>) {
        for f in &self.fields {
            match &f.kind {
                RecordPatKind::Bind { name, span } => out.push((name.clone(), *span)),
                RecordPatKind::Nested(sub) => sub.collect_names(out),
            }
        }
    }

    /// Collect every leaf `(local_name, bind_span, field_chain)` for projection rewriting.
    pub fn bound_paths(&self) -> Vec<(String, Span, Vec<(String, Span)>)> {
        let mut out = Vec::new();
        let mut path = Vec::new();
        self.collect_paths(&mut path, &mut out);
        out
    }

    fn collect_paths(
        &self,
        path: &mut Vec<(String, Span)>,
        out: &mut Vec<(String, Span, Vec<(String, Span)>)>,
    ) {
        for f in &self.fields {
            path.push((f.field.clone(), f.field_span));
            match &f.kind {
                RecordPatKind::Bind { name, span } => {
                    out.push((name.clone(), *span, path.clone()));
                }
                RecordPatKind::Nested(sub) => sub.collect_paths(path, out),
            }
            path.pop();
        }
    }

    /// Look up the leaf `(local_name, bind_span)` corresponding to a rewritten member chain
    /// (e.g. `["price", "amount"]` -> `("amount", span)`), used by `symbols.rs` navigation.
    pub fn find_chain(&self, chain: &[&str]) -> Option<(&str, Span)> {
        let (&first, rest) = chain.split_first()?;
        for f in &self.fields {
            if f.field == first {
                match (&f.kind, rest) {
                    (RecordPatKind::Bind { name, span }, []) => {
                        return Some((name.as_str(), *span))
                    }
                    (RecordPatKind::Nested(sub), _) if !rest.is_empty() => {
                        if let Some(found) = sub.find_chain(rest) {
                            return Some(found);
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }
}
