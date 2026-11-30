//! Declared record slots are ordinary GC edges. Undefined is an unread slot:
//! every admitted plan value imports as a defined JavaScript value.
use super::*;
use exact_plan::{Items, Value};
use shape::{ShapeId, DICTIONARY};

/// Per-realm work counters for the seam's eightfold scaling check.
#[derive(Clone, Copy, Default)]
pub struct SeamStats {
    pub imported_values: u64,
    pub exported_values: u64,
    pub retained_cells_visited: u64,
    pub materialized_records: u64,
}
impl SeamStats {
    pub fn visits(self) -> u64 {
        self.imported_values + self.exported_values + self.retained_cells_visited
    }
}

#[derive(Clone)]
pub(super) enum Layout {
    Number,
    Bool,
    String,
    Unit,
    Option(Rc<Self>),
    List(Rc<Self>),
    Record(ShapeId, Vec<(String, Rc<Self>)>),
}
impl Layout {
    pub fn build<E: From<Refusal>>(
        s: &Shape,
        edge: &mut impl FnMut(ShapeId, &[u8]) -> Result<ShapeId, E>,
    ) -> Result<Rc<Self>, E> {
        Ok(Rc::new(match s {
            Shape::Number => Self::Number,
            Shape::Bool => Self::Bool,
            Shape::String => Self::String,
            Shape::Unit => Self::Unit,
            Shape::Option(s) => Self::Option(Self::build(s, edge)?),
            Shape::List(s) => Self::List(Self::build(s, edge)?),
            Shape::Record(fields) => {
                let mut id = ShapeId(0);
                let mut out = Vec::new();
                for (key, s) in fields {
                    id = edge(id, key.as_bytes())?;
                    out.push((key.clone(), Self::build(s, edge)?));
                }
                if id == DICTIONARY {
                    let mut names = std::collections::BTreeSet::new();
                    if fields.iter().any(|(key, _)| !names.insert(key)) {
                        return Err(Refusal::new("Shape", "duplicate declared field").into());
                    }
                }
                Self::Record(id, out)
            }
        }))
    }
    pub fn shape(&self) -> Shape {
        match self {
            Self::Number => Shape::Number,
            Self::Bool => Shape::Bool,
            Self::String => Shape::String,
            Self::Unit => Shape::Unit,
            Self::Option(s) => Shape::Option(Box::new(s.shape())),
            Self::List(s) => Shape::List(Box::new(s.shape())),
            Self::Record(_, fields) => {
                Shape::Record(fields.iter().map(|(k, s)| (k.clone(), s.shape())).collect())
            }
        }
    }
    fn bytes(&self) -> usize {
        32 + match self {
            Self::List(s) | Self::Option(s) => s.bytes(),
            Self::Record(_, fields) => fields.iter().map(|(k, s)| k.len() + s.bytes()).sum(),
            _ => 0,
        }
    }
    fn name(&self) -> &str {
        match self {
            Self::Number => "number",
            Self::Bool => "boolean",
            Self::String => "string",
            Self::Unit => "unit (null or undefined)",
            Self::Option(_) => "option",
            Self::List(_) => "array",
            Self::Record(..) => "record",
        }
    }
}

// Charge a canonical value cell, the collection header and the contents it
// keeps alive, even when another call also holds the same host allocation.
pub(super) fn retained(v: &Value, s: &Layout, visit: &mut impl FnMut() -> Run<()>) -> Run<usize> {
    visit()?;
    let bad = || Refusal::new("Shape", format!("expected plan {}", s.name())).into();
    let extra = match (v, s) {
        (Value::Number(n), Layout::Number) if n.is_finite() => 0,
        (Value::Bool(_), Layout::Bool)
        | (Value::Unit, Layout::Unit)
        | (Value::Option(None), Layout::Option(_)) => 0,
        (v, Layout::String) if v.is_str() => v.text_len(),
        (Value::Option(Some(v)), Layout::Option(s)) => retained(v, s, visit)?,
        (Value::List(xs), Layout::List(s)) => xs.iter().try_fold(16usize, |n, v| {
            n.checked_add(retained(v, s, visit)?).ok_or_else(oom)
        })?,
        (Value::Record(xs), Layout::Record(_, fs)) if xs.len() == fs.len() => {
            xs.iter().zip(fs).try_fold(16usize, |n, (v, (_, s))| {
                n.checked_add(retained(v, s, visit)?).ok_or_else(oom)
            })?
        }
        _ => return Err(bad()),
    };
    extra.checked_add(32).ok_or_else(oom)
}
/// The transition charge of every declared field, refusing a record that
/// declares one name twice.
pub(super) fn distinct_fields(s: &Shape) -> Run<usize> {
    match s {
        Shape::Option(inner) | Shape::List(inner) => distinct_fields(inner),
        Shape::Record(fields) => {
            let mut names = std::collections::BTreeSet::new();
            fields.iter().try_fold(0usize, |sum, (key, s)| {
                if !names.insert(key.as_str()) {
                    return Err(Refusal::new("Shape", "duplicate declared field").into());
                }
                let node = shape::node_charge(key.len()).ok_or_else(oom)?;
                let inner = distinct_fields(s)?;
                sum.checked_add(node)
                    .and_then(|n| n.checked_add(inner))
                    .ok_or_else(oom)
            })
        }
        _ => Ok(0),
    }
}
#[derive(Clone)]
pub(super) struct View {
    pub value: Value,
    pub layout: Rc<Layout>,
    pub charge: usize,
}
impl Realm {
    pub fn seam_stats(&self) -> SeamStats {
        self.seam_stats
    }
    /// The whole layout is validated, metered and its memory checked before
    /// the first transition is published, so a refusal publishes none.
    pub(super) fn declared_layout(&mut self, s: &Shape) -> Run<Rc<Layout>> {
        let bytes = seam::shape_bytes(s, 0)?;
        self.spend(bytes.div_ceil(4) as u64)?;
        let transitions = distinct_fields(s)?;
        self.reserve(bytes.checked_add(transitions).ok_or_else(oom)?)?;
        Layout::build(s, &mut |parent, name| {
            if parent != DICTIONARY && self.state.shapes.slot(parent, name).is_some() {
                return Err(Refusal::new("Shape", "duplicate declared field").into());
            }
            self.transition(parent, name)
        })
    }
    pub fn register_shape(&mut self, s: &Shape) -> Run<()> {
        self.begin(true)?;
        let result = self.declared_layout(s).map(drop);
        self.finish(result)
    }
    fn keep_view(&mut self, obj: V, v: &Value, layout: &Rc<Layout>) -> Run<()> {
        let charge = retained(v, layout, &mut || {
            self.seam_stats.retained_cells_visited += 1;
            self.spend(1)
        })?
        .checked_add(64)
        .and_then(|n| n.checked_add(layout.bytes()))
        .ok_or_else(oom)?;
        self.ensure_roots(&[obj], None, |_| charge)?;
        let id = obj.reference().unwrap().1;
        self.state.views.insert(
            id,
            View {
                value: v.clone(),
                layout: layout.clone(),
                charge,
            },
        );
        self.state.heap.set_side(id, heap::SIDE_VIEW);
        self.state.view_bytes += charge;
        self.state.tables_charge += charge;
        Ok(())
    }
    pub(super) fn cursor(&mut self, rows: Items, s: &Shape) -> Run<V> {
        if !matches!(s, Shape::Record(_)) {
            return Err(Refusal::new("Shape", "cursor row must be a record").into());
        }
        seam::shape_bytes(s, 1)?;
        let layout = Rc::new(Layout::List(self.declared_layout(s)?));
        let obj = self.record(K::Iterator, &[V::UNDEFINED, V::int(0), V::int(0)], None)?;
        self.keep_view(obj, &Value::List(rows), &layout)?;
        Ok(obj)
    }
    pub(super) fn next_plan_row(&mut self, obj: V, index: usize) -> Run<Option<V>> {
        let view = self.view_of(obj)?;
        let (Value::List(rows), Layout::List(row)) = (&view.value, &*view.layout) else {
            return Err(heap::type_error());
        };
        let Some(v) = rows.get(index).cloned() else {
            return Ok(None);
        };
        let layout = row.clone();
        let result = self.import_layout(&v, &layout)?;
        self.state
            .heap
            .set_word(obj, 2, V::number((index + 1) as f64))?;
        Ok(Some(result))
    }
    pub(super) fn import_layout(&mut self, v: &Value, s: &Rc<Layout>) -> Run<V> {
        self.seam_stats.imported_values += 1;
        self.spend(1)?;
        let base = self.roots.len();
        let result = match (v, &**s) {
            (Value::Number(n), Layout::Number) if n.is_finite() => V::number(*n),
            (Value::Bool(b), Layout::Bool) => V::bool(*b),
            (v, Layout::String) if v.is_str() => self.plan_text(v)?,
            (Value::Unit, Layout::Unit) | (Value::Option(None), Layout::Option(_)) => V::NULL,
            (Value::Option(Some(v)), Layout::Option(inner)) => self.import_layout(v, inner)?,
            (Value::List(items), Layout::List(inner)) => {
                for v in items.iter() {
                    let child = self.import_layout(v, inner)?;
                    self.root(child)?;
                }
                self.record_roots(K::Array, base, None)?
            }
            (Value::Record(items), Layout::Record(id, fields)) if items.len() == fields.len() => {
                let obj = if *id == DICTIONARY {
                    for (key, _) in fields {
                        let k = self.text(key.as_bytes())?;
                        self.root(k)?;
                        self.root(V::UNDEFINED)?;
                    }
                    let pairs = self.roots[base..].to_vec();
                    self.pack_object(*id, &pairs, None)?
                } else {
                    self.pack_object_undefined(*id, fields.len())?
                };
                self.keep_view(obj, v, s)?;
                obj
            }
            _ => return Err(Refusal::new("Shape", format!("expected plan {}", s.name())).into()),
        };
        self.roots.truncate(base);
        Ok(result)
    }
    fn view_of(&self, obj: V) -> Run<&View> {
        obj.reference()
            .and_then(|(_, id)| self.state.views.get(&id))
            .ok_or_else(heap::type_error)
    }
    pub(super) fn read_view_slot(&mut self, obj: V, slot: usize) -> Run<V> {
        let view = self.view_of(obj)?;
        let (Value::Record(items), Layout::Record(_, fields)) = (&view.value, &*view.layout) else {
            return Err(heap::type_error());
        };
        let i = (slot / 2).checked_sub(1).ok_or_else(heap::type_error)?;
        let (Some(v), Some((_, s))) = (items.get(i).cloned(), fields.get(i).cloned()) else {
            return Err(heap::type_error());
        };
        let child = self.import_layout(&v, &s)?;
        self.write_slot(obj, slot, child)?;
        Ok(child)
    }
    pub(super) fn materialize_record(&mut self, obj: V) -> Run<()> {
        let Some((K::Object, id)) = obj.reference() else {
            return Ok(());
        };
        if !self.state.heap.has_side(id, heap::SIDE_VIEW) {
            return Ok(());
        }
        for i in 0..self.field_count(obj)? {
            self.slot_value(obj, 2 * i + 2)?;
        }
        self.seam_stats.materialized_records += 1;
        let removed = self.state.views.remove(&id).unwrap().charge;
        self.state.view_bytes -= removed;
        self.state.tables_charge -= removed;
        self.state.heap.clear_side(id, heap::SIDE_VIEW);
        Ok(())
    }
    fn unexpected_field(
        &self,
        obj: V,
        fields: &[(String, Rc<Layout>)],
        path: &mut String,
    ) -> Run<()> {
        // Inspect the stored keys without running script or allocating in the realm.
        let names: std::collections::BTreeSet<_> =
            fields.iter().map(|(name, _)| name.as_bytes()).collect();
        let mut inspect = |bytes: &[u8], symbol: bool| -> Run<()> {
            if symbol || !names.contains(bytes) {
                let name = String::from_utf8_lossy(bytes);
                if symbol {
                    path.push_str(&format!("[Symbol({name})]"));
                } else {
                    field_path(path, &name);
                }
                return Err(Refusal::new(
                    "Shape",
                    format!("field {path}: unexpected record field"),
                )
                .into());
            }
            Ok(())
        };
        let key = |v| -> Run<(&[u8], bool)> {
            if self.kind_matches(v, K::Symbol) {
                return Ok((self.state.heap.bytes(self.word(v, K::Symbol, 0)?)?, true));
            }
            Ok((self.state.heap.bytes(v)?, false))
        };
        let id = self.object_shape(obj)?;
        if id == DICTIONARY {
            for v in self.state.heap.words(obj)?.skip(1).step_by(2) {
                let (bytes, symbol) = key(v)?;
                inspect(bytes, symbol)?;
            }
        } else {
            self.state.shapes.find_slot(id, |k| {
                match k {
                    shape::ShapeKey::Name(name) => inspect(name, false)?,
                    shape::ShapeKey::Symbol(bits) => {
                        let (bytes, symbol) = key(V::word(*bits))?;
                        inspect(bytes, symbol)?;
                    }
                    shape::ShapeKey::Retired => return Err(heap::type_error()),
                }
                Ok(false)
            })?;
        }
        Err(heap::type_error())
    }
    pub(super) fn export_layout(&mut self, v: V, s: &Layout, path: &mut String) -> Run<Value> {
        self.seam_stats.exported_values += 1;
        self.spend(1)?;
        let actual = if let Some(n) = v.as_number() {
            if n.is_nan() {
                "NaN"
            } else if n == f64::INFINITY {
                "Infinity"
            } else if n == f64::NEG_INFINITY {
                "-Infinity"
            } else {
                "number"
            }
        } else if v.as_bool().is_some() {
            "boolean"
        } else if v == V::NULL {
            "null"
        } else {
            match v.reference() {
                Some((K::String, _)) => "string",
                Some((K::BigInt, _)) => "bigint",
                Some((K::Symbol, _)) => "symbol",
                Some((K::Getter, _)) => "accessor",
                Some((K::Array, _)) => "array",
                Some((K::Date, _)) => "Date",
                Some((K::Promise, _)) => "Promise",
                Some((K::ArrayBuffer, _)) => "ArrayBuffer",
                Some((K::TypedArray, _)) => "typed array",
                Some((K::Closure | K::NativeFn | K::BuiltinFn | K::BoundFn | K::Class, _)) => {
                    "function"
                }
                None if v == V::UNDEFINED => "undefined",
                _ => "object",
            }
        };
        let bad = || {
            let place = if path.is_empty() {
                "result".into()
            } else {
                format!("field {path}")
            };
            let expected = if matches!(s, Layout::Number) && v.as_number().is_some() {
                "finite number"
            } else {
                s.name()
            };
            Refusal::new(
                "Shape",
                format!("{place}: expected {expected}, got {actual}"),
            )
        };
        Ok(match s {
            Layout::Number => {
                Value::Number(v.as_number().filter(|n| n.is_finite()).ok_or_else(bad)?)
            }
            Layout::Bool => Value::Bool(v.as_bool().ok_or_else(bad)?),
            Layout::Unit if v == V::NULL || v == V::UNDEFINED => Value::Unit,
            Layout::Option(_) if v == V::NULL || v == V::UNDEFINED => Value::NONE,
            Layout::Option(s) => Value::some(self.export_layout(v, s, path)?),
            Layout::String if actual == "string" => {
                self.spend(self.state.heap.bytes(v)?.len() as u64)?;
                let id = v.handle_id(K::String).unwrap();
                if let Some(s) = self.state.heap.plan_text_str(id) {
                    Value::from(s.clone())
                } else {
                    Value::str(std::str::from_utf8(self.state.heap.bytes(v)?).map_err(|_| {
                        Refusal::new(
                            "LoneSurrogate",
                            format!(
                                "{}: cannot encode a lone surrogate",
                                if path.is_empty() { "result" } else { path }
                            ),
                        )
                    })?)
                }
            }
            Layout::List(s) if actual == "array" => {
                let mut out = Vec::new();
                let prefix = path.len();
                for i in 0..self.array_length(v)? {
                    use std::fmt::Write;
                    write!(path, "[{i}]").unwrap();
                    out.push(self.export_layout(self.array_element(v, i)?, s, path)?);
                    path.truncate(prefix);
                }
                Value::list(out)
            }
            Layout::Record(id, fields)
                if matches!(v.reference(), Some((K::Object | K::Instance, _))) =>
            {
                let v = self.own_object(v)?;
                let fast = *id != DICTIONARY && self.object_shape(v)? == *id;
                let mut out = Vec::new();
                let prefix = path.len();
                for (i, (key, s)) in fields.iter().enumerate() {
                    field_path(path, key);
                    let val = if fast {
                        self.slot_value(v, 2 * i + 2)?
                    } else {
                        self.property(v, seam::Key::Name(key.as_bytes()))?
                            .ok_or_else(|| {
                                let why = if matches!(s.as_ref(), Layout::Option(_)) {
                                    "missing key. Supply null or undefined for an absent value"
                                        .to_owned()
                                } else {
                                    format!("expected {}, got missing key", s.name())
                                };
                                Refusal::new("Shape", format!("field {path}: {why}"))
                            })?
                            .1
                    };
                    out.push(self.export_layout(val, s, path)?);
                    path.truncate(prefix);
                }
                if self.field_count(v)? != fields.len() {
                    self.unexpected_field(v, fields, path)?;
                }
                Value::record(out)
            }
            _ => return Err(bad().into()),
        })
    }
}

pub(super) fn field_path(path: &mut String, key: &str) {
    if !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
    {
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(key);
    } else {
        use std::fmt::Write;
        write!(path, "[{key:?}]").unwrap();
    }
}
