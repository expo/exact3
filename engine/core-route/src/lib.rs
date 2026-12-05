#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
//! The format's positional Router, Tab, Entry and Params values at the
//! boundary to the pure route operations.
extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
use alloc::collections::BTreeSet;
use core::cell::RefCell;
use exact_plan::{Plan, Value};
use exact_route::{Entry, Router, Tab, Table};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;

pub struct Routes {
    pub table: Table,
    names: Vec<String>,
    refused: Option<String>,
    /// The router value last read, one allocation, and what it read as. A turn reads its
    /// router once for the step, once for each admission, once for each `top` or `stack`
    /// a binding calls and once for the projection, and matches every visit each time.
    last: RefCell<Option<Read>>,
}
/// The selected tab's stack, and how many visits the tabs before it hold.
pub struct Selected<'a> {
    before: usize,
    stack: &'a [Value],
}
impl<'a> Selected<'a> {
    /// The visits over the one that `order` numbers among the visits of every tab, or none
    /// where it is not on this stack.
    pub fn over(&self, order: u32) -> Option<impl Iterator<Item = u64> + 'a> {
        let at = (order as usize).checked_sub(self.before)?;
        let over = self.stack.get(at + 1..)?;
        Some(
            over.iter()
                .filter_map(|visit| integer(fields(visit)?.first()?)),
        )
    }
}
/// A router value's reading and, once a caller has asked, its top visit's spelling.
struct Read {
    value: Value,
    router: Option<Router>,
    spelling: Option<Option<String>>,
}
/// One record allocation: what it holds cannot have changed.
fn same(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::Record(a), Value::Record(b)) if exact_plan::Items::ptr_eq(a, b))
}
impl Routes {
    pub fn new(p: &Plan) -> Result<Self, String> {
        let table = Table {
            routes: p
                .routes
                .iter()
                .map(|r| exact_route::Route {
                    name: p.str(r.name).into(),
                    pattern: p.str(r.pattern).into(),
                    parent: r.parent.map(|id| id.0 as usize),
                    tab: r.tab,
                    notfound: r.notfound,
                })
                .collect(),
        };
        table.check().map_err(|e| e.message)?;
        let names = table.param_names().into_iter().map(str::to_owned).collect();
        let routes = Self {
            table,
            names,
            refused: None,
            last: RefCell::new(None),
        };
        routes.check_shape(p)?;
        Ok(routes)
    }
    fn check_shape(&self, p: &Plan) -> Result<(), String> {
        use exact_plan::{TypeKind, TypesId};
        let check = || -> Option<()> {
            let fields = |id, name: &str, keys: &[&str]| -> Option<Vec<TypesId>> {
                let row = p.type_(id);
                if row.kind != TypeKind::Record
                    || p.str(row.name) != name
                    || row.fields.len as usize != keys.len()
                {
                    return None;
                }
                row.fields
                    .iter()
                    .zip(keys)
                    .map(|(id, key)| {
                        let f = p.field(id);
                        (p.str(f.name) == *key).then_some(f.ty)
                    })
                    .collect()
            };
            let element = |id| {
                let row = p.type_(id);
                (row.kind == TypeKind::List).then_some(row.elem).flatten()
            };
            let router = fields(p.slot(p.router?).ty, "Router", &["tab", "tabs", "next"])?;
            let tab = fields(element(router[1])?, "Tab", &["name", "stack"])?;
            let e = fields(
                element(tab[1])?,
                "Entry",
                &["id", "name", "url", "tab", "params", "fragment"],
            )?;
            let keys: Vec<_> = self.names.iter().map(String::as_str).collect();
            let params = fields(e[4], "Params", &keys)?;
            let strings = [router[0], tab[0], e[1], e[2], e[3], e[5]];
            (p.type_(router[2]).kind == TypeKind::Number
                && p.type_(e[0]).kind == TypeKind::Number
                && strings
                    .iter()
                    .chain(&params)
                    .all(|id| p.type_(*id).kind == TypeKind::String))
            .then_some(())
        };
        check().ok_or_else(|| {
            "router slot requires the declared Router, Tab, Entry and Params shapes".into()
        })
    }
    /// A refused location boots `/` and is journaled, as the runner does.
    pub fn from_launch(p: &Plan, location: &str) -> Result<(Self, Value), String> {
        let mut routes = Self::new(p)?;
        let initial = routes.launch(location).or_else(|message| {
            routes.refused = Some(format!("router launch refused: {message}"));
            routes.launch("/")
        })?;
        Ok((routes, initial))
    }
    pub fn launch_refusal(&self) -> Option<&str> {
        self.refused.as_deref()
    }
    pub fn launch(&self, location: &str) -> Result<Value, String> {
        let (router, refusal) = Router::launch(&self.table, location);
        match refusal {
            None => Ok(self.value(&router)),
            Some(e) => Err(e.message),
        }
    }
    pub fn value(&self, r: &Router) -> Value {
        Value::record(vec![
            Value::str(&r.tab),
            Value::list(
                r.tabs
                    .iter()
                    .map(|t| {
                        Value::record(vec![
                            Value::str(&t.name),
                            Value::list(t.stack.iter().map(|e| self.entry_value(e)).collect()),
                        ])
                    })
                    .collect(),
            ),
            Value::Number(r.next as f64),
        ])
    }
    pub fn entry_value(&self, e: &Entry) -> Value {
        let params = self
            .names
            .iter()
            .map(|n| Value::str(e.params.get(n).map_or("", String::as_str)))
            .collect();
        Value::record(vec![
            Value::Number(e.id as f64),
            Value::str(&e.name),
            Value::str(&e.url),
            Value::str(&e.tab),
            Value::record(params),
            Value::str(&e.fragment),
        ])
    }
    pub fn entry(&self, value: &Value) -> Option<Entry> {
        let [id, name, url, tab, params, fragment] = fields(value)? else {
            return None;
        };
        let values = fields(params)?;
        if values.len() != self.names.len() {
            return None;
        }
        Some(Entry {
            id: integer(id)?,
            name: name.as_str()?.into(),
            url: url.as_str()?.into(),
            tab: tab.as_str()?.into(),
            params: self
                .names
                .iter()
                .zip(values)
                .map(|(n, v)| Some((n.clone(), v.as_str()?.into())))
                .collect::<Option<_>>()?,
            fragment: fragment.as_str()?.into(),
        })
    }
    pub fn router(&self, value: &Value) -> Option<Router> {
        if let Some(read) = self
            .last
            .borrow()
            .as_ref()
            .filter(|r| same(&r.value, value))
        {
            return read.router.clone();
        }
        let router = self.read(value);
        if matches!(value, Value::Record(_)) {
            *self.last.borrow_mut() = Some(Read {
                value: value.clone(),
                router: router.clone(),
                spelling: None,
            });
        }
        router
    }
    /// A router value's selected tab, read where the value holds it: none where the tab is
    /// not a declared one. `read` is told each declaration read.
    pub fn selected<'a>(&self, value: &'a Value, read: impl Fn()) -> Option<Selected<'a>> {
        let [tab, Value::List(tabs), _] = fields(value)? else {
            return None;
        };
        let tab = tab.as_str()?;
        let declared = |route: &exact_route::Route| {
            read();
            route.tab && route.name == tab
        };
        self.table.routes.iter().any(declared).then_some(())?;
        let mut before = 0;
        for held in tabs.iter() {
            let [name, Value::List(stack)] = fields(held)? else {
                return None;
            };
            if name.as_str()? == tab {
                return Some(Selected { before, stack });
            }
            before += stack.len();
        }
        None
    }
    /// The spelling `spell` gives a router value's reading, `None` for a value that reads
    /// as no router. `spell` is a function of the router alone, so the value last read
    /// keeps what it gave.
    pub fn spelled(
        &self,
        value: &Value,
        spell: impl FnOnce(&Router) -> Option<String>,
    ) -> Option<Option<String>> {
        let router = self.router(value)?;
        let held = |r: &&Read| same(&r.value, value);
        if let Some(spelling) = self.last.borrow().as_ref().filter(held) {
            if let Some(spelling) = &spelling.spelling {
                return Some(spelling.clone());
            }
        }
        let spelling = spell(&router);
        if let Some(read) = self
            .last
            .borrow_mut()
            .as_mut()
            .filter(|r| same(&r.value, value))
        {
            read.spelling = Some(spelling.clone());
        }
        Some(spelling)
    }
    fn read(&self, value: &Value) -> Option<Router> {
        let [tab, Value::List(tabs), next] = fields(value)? else {
            return None;
        };
        let next = integer(next)?;
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let tabs = tabs
            .iter()
            .map(|value| {
                let [name, Value::List(entries)] = fields(value)? else {
                    return None;
                };
                let name = name.as_str()?;
                if !names.insert(name) {
                    return None;
                }
                let stack: Vec<_> = entries
                    .iter()
                    .map(|v| {
                        let e = self.entry(v)?;
                        let m = self.table.matches(&e.url)?;
                        (e.tab == name
                            && e.id < next
                            && ids.len() < 1 << 31
                            && ids.insert(e.id)
                            && exact_route::canonical(&e.url) == e.url
                            && m.name == e.name
                            && m.params == e.params)
                            .then_some(e)
                    })
                    .collect::<Option<_>>()?;
                (stack.first()?.name == name).then(|| Tab {
                    name: name.into(),
                    stack,
                })
            })
            .collect::<Option<_>>()?;
        let r = Router {
            tab: tab.as_str()?.into(),
            tabs,
            next,
        };
        exact_route::top(&r).is_some().then_some(r)
    }
}
fn fields(value: &Value) -> Option<&[Value]> {
    if let Value::Record(v) = value {
        Some(v)
    } else {
        None
    }
}
fn integer(value: &Value) -> Option<u64> {
    let n = value.as_number()?;
    ((0.0..=9_007_199_254_740_991.).contains(&n) && (n as u64) as f64 == n).then_some(n as u64)
}
