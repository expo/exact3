//! Values across the seam as JSON, directed by the plan's declared shapes
//! (LLP 1027 D2): records are objects keyed by their declared field names,
//! lists are arrays, `option` is `null` or the value, numbers are finite.
//! The plan's `sources` table says which shape each argument and each answer
//! has; the conversion never guesses.

use exact_plan::{Plan, TypeKind, TypesId, Value};
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

pub mod declared;
mod decode;
pub mod json;
mod parse;
pub mod slab;
pub use decode::{
    from_json_text, reply_from_json_slice, reply_from_json_text, reply_reusing, Reply, Rows,
};

/// A record's declared fields, shared across repeated plan references.
#[derive(Debug, Clone)]
pub struct RecordFields(Arc<[(String, Shape)]>);

impl RecordFields {
    /// Wrap declared fields for sharing across `Shape` references.
    pub fn new(fields: impl Into<Vec<(String, Shape)>>) -> Self {
        Self(Arc::from(fields.into()))
    }

    /// Address of the shared field slice backing this record shape.
    pub fn as_ptr(&self) -> *const (String, Shape) {
        self.0.as_ptr()
    }
}

impl PartialEq for RecordFields {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        let mut seen = HashSet::new();
        fields_eq(&self.0, &other.0, &mut seen)
    }
}

fn shape_eq(a: &Shape, b: &Shape, seen: &mut HashSet<(usize, usize)>) -> bool {
    match (a, b) {
        (Shape::Number, Shape::Number)
        | (Shape::Bool, Shape::Bool)
        | (Shape::String, Shape::String)
        | (Shape::Unit, Shape::Unit) => true,
        (Shape::Option(x), Shape::Option(y)) | (Shape::List(x), Shape::List(y)) => {
            if Arc::ptr_eq(x, y) {
                return true;
            }
            let pair = (Arc::as_ptr(x) as usize, Arc::as_ptr(y) as usize);
            if seen.contains(&pair) {
                return true;
            }
            let eq = shape_eq(x, y, seen);
            if eq {
                seen.insert(pair);
            }
            eq
        }
        (Shape::Record(x), Shape::Record(y)) => {
            if Arc::ptr_eq(&x.0, &y.0) {
                return true;
            }
            let pair = (x.as_ptr() as usize, y.as_ptr() as usize);
            if seen.contains(&pair) {
                return true;
            }
            let eq = fields_eq(&x.0, &y.0, seen);
            if eq {
                seen.insert(pair);
            }
            eq
        }
        _ => false,
    }
}

fn fields_eq(
    a: &[(String, Shape)],
    b: &[(String, Shape)],
    seen: &mut HashSet<(usize, usize)>,
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|((na, sa), (nb, sb))| na == nb && shape_eq(sa, sb, seen))
}

impl Deref for RecordFields {
    type Target = [(String, Shape)];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<[(String, Shape)]> for RecordFields {
    fn as_ref(&self) -> &[(String, Shape)] {
        &self.0
    }
}

impl<'a> IntoIterator for &'a RecordFields {
    type Item = &'a (String, Shape);
    type IntoIter = std::slice::Iter<'a, (String, Shape)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl From<Vec<(String, Shape)>> for RecordFields {
    fn from(fields: Vec<(String, Shape)>) -> Self {
        Self(Arc::from(fields))
    }
}

/// A declared shape, owned: what one `TypesId` in a plan denotes.
///
/// Composite children are reference-counted so a plan's type DAG stays
/// proportional to its distinct type rows rather than expanding into an
/// exponential tree.
#[derive(Debug, Clone)]
pub enum Shape {
    /// `number`.
    Number,
    /// `bool`.
    Bool,
    /// `string`.
    String,
    /// `unit`.
    Unit,
    /// `option<T>`.
    Option(Arc<Shape>),
    /// `T[]`.
    List(Arc<Shape>),
    /// A record: named fields in declared order.
    Record(RecordFields),
}

impl PartialEq for Shape {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Shape::Number, Shape::Number)
            | (Shape::Bool, Shape::Bool)
            | (Shape::String, Shape::String)
            | (Shape::Unit, Shape::Unit) => true,
            (Shape::Option(x), Shape::Option(y)) | (Shape::List(x), Shape::List(y)) => {
                if Arc::ptr_eq(x, y) {
                    return true;
                }
                let mut seen = HashSet::new();
                shape_eq(x, y, &mut seen)
            }
            (Shape::Record(x), Shape::Record(y)) => x == y,
            _ => false,
        }
    }
}

const MAX_DEPTH: usize = 64;

/// Builds [`Shape`] values from one [`Plan`], memoizing each visited `TypesId`
/// so repeated references across fields, parameters and sources share one
/// allocation per plan type row.
pub struct PlanShapes<'a> {
    plan: &'a Plan,
    built: HashMap<TypesId, Arc<Shape>>,
    max_depth: HashMap<TypesId, usize>,
    visiting: Vec<TypesId>,
    constructions: usize,
}

impl<'a> PlanShapes<'a> {
    /// Prepare a memoizing shape builder over `plan`.
    pub fn new(plan: &'a Plan) -> Self {
        Self {
            plan,
            built: HashMap::new(),
            max_depth: HashMap::new(),
            visiting: Vec::new(),
            constructions: 0,
        }
    }

    /// The shape `ty` denotes in the plan, sharing any already-built subshapes.
    pub fn shape(&mut self, ty: TypesId) -> Result<Shape, String> {
        let (shape, _) = self.build(ty, 0)?;
        Ok((*shape).clone())
    }

    /// How many distinct plan type rows were constructed by this builder.
    pub fn constructions(&self) -> usize {
        self.constructions
    }

    fn build(&mut self, ty: TypesId, depth: usize) -> Result<(Arc<Shape>, usize), String> {
        if depth > MAX_DEPTH {
            return Err("a shape nests deeper than 64".into());
        }
        if let Some(&sub_depth) = self.max_depth.get(&ty) {
            if depth + sub_depth > MAX_DEPTH {
                return Err("a shape nests deeper than 64".into());
            }
            return Ok((self.built[&ty].clone(), sub_depth));
        }
        if self.visiting.contains(&ty) {
            return Err("a shape nests deeper than 64".into());
        }
        let row = self
            .plan
            .types
            .get(ty.0 as usize)
            .ok_or_else(|| format!("no type row {}", ty.0))?;
        self.visiting.push(ty);
        let built = match row.kind {
            TypeKind::Number => Ok((Shape::Number, 0)),
            TypeKind::Bool => Ok((Shape::Bool, 0)),
            TypeKind::String => Ok((Shape::String, 0)),
            TypeKind::Unit => Ok((Shape::Unit, 0)),
            TypeKind::Option | TypeKind::List => {
                let elem_ty = row
                    .elem
                    .ok_or_else(|| "an option or list without an element type".to_string());
                elem_ty.and_then(|e| {
                    let (inner, child_depth) = self.build(e, depth + 1)?;
                    let shape = match row.kind {
                        TypeKind::Option => Shape::Option(inner),
                        _ => Shape::List(inner),
                    };
                    Ok((shape, child_depth + 1))
                })
            }
            TypeKind::Record => {
                let start = row.fields.start as usize;
                let end = start + row.fields.len as usize;
                let rows = self
                    .plan
                    .fields
                    .get(start..end)
                    .ok_or_else(|| "a record's fields run past the table".to_string());
                rows.and_then(|rows| {
                    let mut fields = Vec::with_capacity(rows.len());
                    let mut max_child_depth = 0usize;
                    for f in rows {
                        let (field_shape, child_depth) = self.build(f.ty, depth + 1)?;
                        max_child_depth = max_child_depth.max(child_depth + 1);
                        let name = self.plan.strings.get(f.name.0 as usize).ok_or_else(|| {
                            "a record's field name runs past the string table".to_string()
                        })?;
                        fields.push((name.to_string(), (*field_shape).clone()));
                    }
                    Ok((Shape::Record(RecordFields::from(fields)), max_child_depth))
                })
            }
        };
        self.visiting.pop();
        let (shape, sub_depth) = built?;
        let shared = Arc::new(shape);
        self.constructions += 1;
        self.built.insert(ty, shared.clone());
        self.max_depth.insert(ty, sub_depth);
        Ok((shared, sub_depth))
    }
}

impl Shape {
    /// The shape `ty` denotes in `plan`.
    pub fn from_plan(plan: &Plan, ty: TypesId) -> Result<Shape, String> {
        PlanShapes::new(plan).shape(ty)
    }

    /// Wrap an `option<T>` shape.
    pub fn option(inner: Shape) -> Shape {
        Shape::Option(Arc::new(inner))
    }

    /// Wrap a `T[]` shape.
    pub fn list(inner: Shape) -> Shape {
        Shape::List(Arc::new(inner))
    }

    /// Wrap a record shape from declared `(name, shape)` pairs.
    pub fn record(fields: impl Into<Vec<(String, Shape)>>) -> Shape {
        Shape::Record(RecordFields::new(fields))
    }
}

/// A value as the module sees it, in serde_json's form (native callers).
pub fn to_json(v: &Value, shape: &Shape) -> Result<serde_json::Value, String> {
    json::encode(v, shape).map(Into::into)
}

/// A value as the runner needs it, from serde_json's form (native callers).
pub fn from_json(j: &serde_json::Value, shape: &Shape) -> Result<Value, String> {
    decode_tree(j, shape, false)
}

/// A value read from a server's JSON into `shape` (LLP 1162.001 D2): a
/// record reads the fields it declares and ignores the rest, and a field
/// that is absent is `none` for an `option`; everything else as [`from_json`].
pub fn project_json(j: &serde_json::Value, shape: &Shape) -> Result<Value, String> {
    decode_tree(j, shape, true)
}

pub(crate) fn from_lean(j: &json::Json, shape: &Shape) -> Result<Value, String> {
    decode_tree(j, shape, false)
}

/// A JSON value tree, as `decode_tree` reads one: the rules are written
/// once, for the lean tree and for serde_json's.
pub(crate) trait Tree: Sized {
    fn kind(&self) -> Kind<'_, Self>;
    /// The member at `name` of an object.
    fn member(&self, name: &str) -> Option<&Self>;
    /// An object's member count.
    fn members(&self) -> usize;
    /// An object's first key (in key order) that `keep` refuses.
    fn first_key(&self, keep: &dyn Fn(&str) -> bool) -> Option<String>;
}

pub(crate) enum Kind<'a, T> {
    Null,
    Bool(bool),
    Number(Option<f64>),
    String(&'a str),
    Array(&'a [T]),
    Object,
}

impl Tree for json::Json {
    fn kind(&self) -> Kind<'_, Self> {
        match self {
            json::Json::Null => Kind::Null,
            json::Json::Bool(b) => Kind::Bool(*b),
            json::Json::Number(_) => Kind::Number(self.as_f64()),
            json::Json::String(s) => Kind::String(s),
            json::Json::Array(items) => Kind::Array(items),
            json::Json::Object(_) => Kind::Object,
        }
    }
    fn member(&self, name: &str) -> Option<&Self> {
        self.get(name)
    }
    fn members(&self) -> usize {
        self.as_object().map_or(0, json::Object::len)
    }
    fn first_key(&self, keep: &dyn Fn(&str) -> bool) -> Option<String> {
        self.as_object()?.keys().find(|k| !keep(k)).cloned()
    }
}

impl Tree for serde_json::Value {
    fn kind(&self) -> Kind<'_, Self> {
        match self {
            serde_json::Value::Null => Kind::Null,
            serde_json::Value::Bool(b) => Kind::Bool(*b),
            serde_json::Value::Number(n) => Kind::Number(n.as_f64()),
            serde_json::Value::String(s) => Kind::String(s),
            serde_json::Value::Array(items) => Kind::Array(items),
            serde_json::Value::Object(_) => Kind::Object,
        }
    }
    fn member(&self, name: &str) -> Option<&Self> {
        self.get(name)
    }
    fn members(&self) -> usize {
        self.as_object().map_or(0, serde_json::Map::len)
    }
    fn first_key(&self, keep: &dyn Fn(&str) -> bool) -> Option<String> {
        self.as_object()?.keys().find(|k| !keep(k)).cloned()
    }
}

fn decode_tree<T: Tree>(j: &T, shape: &Shape, project: bool) -> Result<Value, String> {
    Ok(match (shape, j.kind()) {
        (Shape::Number, Kind::Number(n)) => {
            let n = n.ok_or("a number out of range")?;
            if !n.is_finite() {
                return Err("a non-finite number".into());
            }
            Value::Number(n)
        }
        (Shape::Bool, Kind::Bool(b)) => Value::Bool(b),
        (Shape::String, Kind::String(s)) => Value::str(s),
        (Shape::Unit, Kind::Null) => Value::Unit,
        (Shape::Option(_), Kind::Null) => Value::Option(None),
        (Shape::Option(inner), _) => Value::Option(Some(Rc::new(decode_tree(j, inner, project)?))),
        (Shape::List(inner), Kind::Array(items)) => Value::list(
            items
                .iter()
                .map(|i| decode_tree(i, inner, project))
                .collect::<Result<_, _>>()?,
        ),
        (Shape::Record(fields), Kind::Object) => {
            let mut values = Vec::with_capacity(fields.len());
            for (name, shape) in fields {
                let v = match (j.member(name), shape) {
                    (Some(v), _) => decode_tree(v, shape, project),
                    (None, Shape::Option(_)) if project => Ok(Value::Option(None)),
                    (None, _) => return Err(format!("field `{name}` is missing")),
                };
                values.push(v.map_err(|e| format!("field `{name}`: {e}"))?);
            }
            if !project && j.members() != fields.len() {
                let extra = j
                    .first_key(&|k| fields.iter().any(|(n, _)| n == k))
                    .unwrap_or_default();
                return Err(format!("field `{extra}` is not in the shape"));
            }
            Value::record(values)
        }
        (shape, other) => {
            return Err(format!(
                "expected {}, got {}",
                describe(shape),
                match other {
                    Kind::Null => "null",
                    Kind::Bool(_) => "a bool",
                    Kind::Number(_) => "a number",
                    Kind::String(_) => "a string",
                    Kind::Array(_) => "an array",
                    Kind::Object => "an object",
                }
            ))
        }
    })
}

fn describe(shape: &Shape) -> String {
    match shape {
        Shape::Number => "a number".into(),
        Shape::Bool => "a bool".into(),
        Shape::String => "a string".into(),
        Shape::Unit => "null".into(),
        Shape::Option(inner) => format!("null or {}", describe(inner)),
        Shape::List(_) => "an array".into(),
        Shape::Record(_) => "an object".into(),
    }
}
