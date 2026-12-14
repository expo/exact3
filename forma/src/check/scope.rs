//! Name resolution records direct reads before the fold uses a value.
use super::*;
pub(super) struct Scope<'c, 'a> {
    pub(super) checker: &'c mut Checker<'a>,
    pub(super) tuple: usize,
}
impl Scope<'_, '_> {
    pub(super) fn declared(&mut self, name: &str) -> Option<Result<Value, FoldError>> {
        let c = &mut *self.checker;
        let token = c.names.get(name).copied().or_else(|| {
            c.names
                .get(&c.role_key(name)?.1.to_ascii_lowercase())
                .copied()
        });
        if let Some(j) = token {
            c.note_token(j);
            return Some(c.value(j, self.tuple).ok_or_else(|| FoldError {
                id: "",
                message: String::new(),
            }));
        }
        if let Some((d, value)) = c.dials.get(name) {
            if let Some(&i) = c.stack.last() {
                c.reads[i].insert(*d);
            }
            return Some(Ok(match value {
                DialValue::Inherited(k) => Value::Inherited(Kind::parse(k.name()).unwrap()),
                DialValue::Color(f) => Value::Color(f.clone()),
                DialValue::Number(n) => Value::Number(*n),
                DialValue::Length(n) => Value::Length(Length::Px(*n)),
            }));
        }
        None
    }
}
impl Names for Scope<'_, '_> {
    fn base(&mut self, name: &str) -> bool {
        let c = &mut *self.checker;
        let base = c.bases.iter().any(|b| b == name) && !c.names.contains_key(name);
        if let (true, Some(&i)) = (base, c.stack.last()) {
            c.note_base(name);
            if !c.based[i].iter().any(|b| b == name) {
                c.based[i].push(name.to_string());
            }
        }
        base
    }

    fn named(&mut self, name: &str) -> Result<Named, FoldError> {
        if self.base(name) {
            return Err(FoldError { id: "forma-base-expression", message: format!("`{name}` is a base length, each platform's own: a length or a shadow's length names it (`card.pad = {name}`, `calc({name} * 2)`, `0 {name} 4px black`), but no other value can, unless the design sets it") });
        }
        if let Some(v) = self.declared(name) {
            return v.and_then(|v| {
                Ok(match v {
                    Value::Inherited(_) => return Err(inherit::computed(name)),
                    Value::Color(f) => Named::Color(f),
                    Value::Length(l) => Named::Length(l),
                    Value::Number(n) => Named::Number(n),
                    Value::Shadow(s) => Named::Shadow(s),
                    Value::Duration(ms) => Named::Duration(ms),
                    Value::Easing(e) => Named::Easing(e),
                    Value::Type(t) => Named::Type(t),
                    Value::Family(f) => Named::Family(f),
                })
            });
        }
        let c = &mut *self.checker;
        let lower = name.to_ascii_lowercase();
        if c.refused_names.contains(name) || c.refused_names.contains(&lower) {
            return Err(FoldError {
                id: "",
                message: String::new(),
            });
        }
        if c.icons.contains(name) {
            return Err(FoldError {
                id: "forma-kind",
                message: format!("`{name}` is an icon: a `symbol:` source names it, not a value"),
            });
        }
        if let Some((_, row)) = c.roles.get(&lower) {
            return Ok(Named::Role(row.clone()));
        }
        Ok(Named::Unknown)
    }
}

impl Checker<'_> {
    pub(super) fn note_token(&mut self, j: usize) {
        if let Some(&i) = self.stack.last() {
            self.refs[i].insert(j);
            if let Some(&Some(t)) = self.at.last() {
                let refs = &mut self.tuple_refs.entry((i, t)).or_default().0;
                if !refs.contains(&(j as u32)) {
                    refs.push(j as u32);
                }
            }
        }
    }
}
