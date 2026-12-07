//! The trial surface's declarations: types, functions, routes, sources,
//! styles and components, read into a small tree that `lower_ast` turns
//! into Contract's. Expressions and statements are Contract's own nodes;
//! JSX is read by `jsx`.

use crate::diag_map::Refusal;
use crate::lexer::{Lexer, Tok, Token};
use contract_syntax::{Expr, Field, MutationMode, Param, Span, Stmt, TypeExpr};

type R<T> = Result<T, Refusal>;

/// A file of the trial surface.
#[derive(Debug, Clone, Default)]
pub struct Module {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub enum Item {
    /// `type T = { … }` or `interface T { … }`.
    Record {
        name: String,
        fields: Vec<Field>,
        span: Span,
    },
    /// `type T = { kind: "A"; … } | { kind: "B"; … }`.
    Union {
        name: String,
        variants: Vec<(String, Vec<Field>, Span)>,
        span: Span,
    },
    /// `type T = <any other type>`, written in place of `T`.
    Alias {
        name: String,
        ty: TypeExpr,
    },
    /// `function f(a: T): U { return e; }` outside a component.
    Fn {
        name: String,
        params: Vec<Param>,
        ret: TypeExpr,
        body: Expr,
        span: Span,
    },
    /// `const nav = defineRoutes({ … })`.
    Routes {
        slot: String,
        rows: Vec<Route>,
        span: Span,
    },
    /// `const s = defineSource((a: T): U => ({ url: "…" }))`.
    Source {
        name: String,
        params: Vec<Param>,
        shape: TypeExpr,
        lines: Vec<(String, Expr, Span)>,
        span: Span,
    },
    /// `const Card = defineStyle({ padding: 16 })`.
    Style {
        name: String,
        rows: Vec<(String, Expr, Span)>,
        span: Span,
    },
    Component(Comp),
}

#[derive(Debug, Clone)]
pub struct Route {
    pub name: String,
    pub pattern: String,
    pub tab: bool,
    pub parent: Option<usize>,
    pub span: Span,
}

/// A function that returns JSX.
#[derive(Debug, Clone)]
pub struct Comp {
    pub name: String,
    pub props: Vec<Param>,
    /// Its props name `children`.
    pub slot: bool,
    pub members: Vec<Member>,
    pub view: Vec<crate::jsx::Jsx>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Member {
    State {
        name: String,
        ty: Option<TypeExpr>,
        init: Expr,
        span: Span,
    },
    Derive {
        name: String,
        expr: Expr,
        span: Span,
    },
    Resource {
        name: String,
        source: String,
        args: Vec<Expr>,
        shape: TypeExpr,
        when: Option<Expr>,
        span: Span,
    },
    Mutation {
        name: String,
        shape: TypeExpr,
        mode: MutationMode,
        refreshes: Vec<(String, Span)>,
        then: Option<(String, Span)>,
        span: Span,
    },
    Action {
        name: String,
        params: Vec<Param>,
        body: Vec<Stmt>,
        span: Span,
    },
    /// `task(every(ms, act))`, `task(after(ms, act), { when: c, key: k })`.
    Task {
        name: String,
        kind: String,
        ms: Expr,
        action: (String, Span),
        when: Option<Expr>,
        key: Option<Expr>,
        span: Span,
    },
}

pub struct P<'a> {
    pub text: &'a str,
    pub lx: Lexer<'a>,
    pub depth: u32,
    pub fresh: u32,
    /// JSX may stand in the expression being read.
    pub jsx: bool,
    /// The elements read inside the current braces, by placeholder.
    pub stash: Vec<Vec<crate::jsx::Jsx>>,
}

/// Read a file of the trial surface.
pub fn parse(text: &str) -> R<Module> {
    let mut p = P { text, lx: Lexer::new(text), depth: 0, fresh: 0, jsx: false, stash: Vec::new() };
    let mut m = Module::default();
    while p.peek()?.tok != Tok::Eof {
        m.items.push(p.item()?);
    }
    Ok(m)
}

impl<'a> P<'a> {
    pub fn peek(&self) -> R<Token> {
        self.lx.peek()
    }

    pub fn next(&mut self) -> R<Token> {
        self.lx.next()
    }

    pub fn eat(&mut self, p: &str) -> R<bool> {
        let hit = matches!(self.peek()?.tok, Tok::Punct(q) if q == p);
        if hit {
            self.next()?;
        }
        Ok(hit)
    }

    pub fn eat_word(&mut self, w: &str) -> R<bool> {
        let hit = matches!(self.peek()?.tok, Tok::Ident(ref q) if q == w);
        if hit {
            self.next()?;
        }
        Ok(hit)
    }

    pub fn expect(&mut self, p: &str) -> R<Span> {
        let t = self.next()?;
        match t.tok {
            Tok::Punct(q) if q == p => Ok(t.span),
            other => Err(Refusal::new(
                "tsx-expected",
                format!("expected `{p}`, found {}", describe(&other)),
                t.span,
            )),
        }
    }

    pub fn name(&mut self) -> R<(String, Span)> {
        let t = self.next()?;
        match t.tok {
            Tok::Ident(w) => Ok((w, t.span)),
            other => Err(Refusal::new(
                "tsx-expected",
                format!("expected a name, found {}", describe(&other)),
                t.span,
            )),
        }
    }

    pub fn refuse(&self, id: &'static str, message: impl Into<String>) -> Refusal {
        Refusal::new(id, message, self.peek().map(|t| t.span).unwrap_or(self.lx.here()))
    }

    fn item(&mut self) -> R<Item> {
        self.eat_word("export")?;
        let (word, span) = self.name()?;
        match word.as_str() {
            "type" => self.type_item(span),
            "interface" => {
                let (name, _) = self.name()?;
                let fields = self.record_fields()?;
                Ok(Item::Record { name, fields, span })
            }
            "function" => self.function(span),
            "const" | "let" => self.define(span),
            "import" => Err(Refusal::new(
                "tsx-refused",
                "the trial surface has no imports: an app is one file",
                span,
            )),
            w => Err(Refusal::new(
                "tsx-refused",
                format!("`{w}` at the top level: {}", crate::diag_map::why_not(w)),
                span,
            )),
        }
    }

    fn type_item(&mut self, span: Span) -> R<Item> {
        let (name, _) = self.name()?;
        self.expect("=")?;
        self.eat("|")?;
        if self.peek()?.tok != Tok::Punct("{") {
            let ty = self.type_expr()?;
            self.eat(";")?;
            return Ok(Item::Alias { name, ty });
        }
        let mut arms = vec![(self.peek()?.span, self.record_fields()?)];
        while self.eat("|")? {
            arms.push((self.peek()?.span, self.record_fields()?));
        }
        self.eat(";")?;
        if arms.len() == 1 {
            let (_, fields) = arms.pop().unwrap();
            return Ok(Item::Record { name, fields, span });
        }
        let mut variants = Vec::new();
        for (at, mut fields) in arms {
            let tag =
                match fields.first() {
                    Some(Field { name, ty: TypeExpr::Enum(tags, _), .. })
                        if name == "kind" && tags.len() == 1 =>
                    {
                        tags[0].clone()
                    }
                    _ => return Err(Refusal::new(
                        "tsx-union",
                        "each member of a union of records starts with its tag, `kind: \"Name\"`",
                        at,
                    )),
                };
            fields.remove(0);
            variants.push((tag, fields, at));
        }
        Ok(Item::Union { name, variants, span })
    }

    fn record_fields(&mut self) -> R<Vec<Field>> {
        self.expect("{")?;
        let mut fields = Vec::new();
        while !self.eat("}")? {
            let (name, span) = self.name()?;
            if self.eat("?")? {
                return Err(Refusal::new(
                    "tsx-refused",
                    format!("an optional field is written `{name}: T | undefined`"),
                    span,
                ));
            }
            self.expect(":")?;
            let ty = self.type_expr()?;
            fields.push(Field { name, ty, span });
            if !(self.eat(";")? || self.eat(",")?) {
                self.expect("}")?;
                break;
            }
        }
        Ok(fields)
    }

    /// `string`, `number`, `boolean`, a declared name, `T[]`, `T | undefined`,
    /// a union of string literals, or a function type (an action).
    pub fn type_expr(&mut self) -> R<TypeExpr> {
        let t = self.peek()?;
        if self.arrow_ahead()? {
            self.arrow_params()?;
            let (ret, _) = self.name()?;
            if ret != "void" {
                return Err(Refusal::new(
                    "tsx-type",
                    "a function prop is an event handler and returns `void`",
                    t.span,
                ));
            }
            return Ok(TypeExpr::Named("action".into(), t.span));
        }
        let mut ty = match self.next()?.tok {
            Tok::Str(s) => {
                let mut tags = vec![s];
                while self.eat("|")? {
                    match self.next()?.tok {
                        Tok::Str(s) => tags.push(s),
                        other => {
                            return Err(Refusal::new(
                                "tsx-type",
                                format!(
                                    "a union of strings lists strings only, found {}",
                                    describe(&other)
                                ),
                                t.span,
                            ))
                        }
                    }
                }
                return Ok(TypeExpr::Enum(tags, t.span));
            }
            Tok::Ident(w) => {
                let w = match w.as_str() {
                    "boolean" => "bool".to_string(),
                    "any" | "unknown" | "object" => {
                        return Err(Refusal::new(
                            "tsx-type",
                            format!("the trial surface has no `{w}`: name the type"),
                            t.span,
                        ))
                    }
                    _ => w,
                };
                TypeExpr::Named(w, t.span)
            }
            other => {
                return Err(Refusal::new(
                    "tsx-type",
                    format!("expected a type, found {}", describe(&other)),
                    t.span,
                ))
            }
        };
        while self.peek()?.tok == Tok::Punct("[") {
            self.next()?;
            self.expect("]")?;
            ty = TypeExpr::List(Box::new(ty), t.span);
        }
        if self.eat("|")? {
            let (w, at) = self.name()?;
            if w != "undefined" && w != "null" {
                return Err(Refusal::new("tsx-type", "a union of types is `T | undefined`, or a union of records each with its `kind`", at));
            }
            ty = TypeExpr::Option(Box::new(ty), t.span);
        }
        Ok(ty)
    }

    pub fn params(&mut self) -> R<Vec<Param>> {
        self.expect("(")?;
        let mut params = Vec::new();
        while !self.eat(")")? {
            let (name, span) = self.name()?;
            let ty = if self.eat(":")? { Some(self.type_expr()?) } else { None };
            params.push(Param { name, ty, span });
            if !self.eat(",")? {
                self.expect(")")?;
                break;
            }
        }
        Ok(params)
    }

    fn function(&mut self, span: Span) -> R<Item> {
        let (name, _) = self.name()?;
        if crate::expr::upper(&name) {
            return self.component(name, span).map(Item::Component);
        }
        let params = self.params()?;
        self.expect(":")?;
        let ret = self.type_expr()?;
        self.expect("{")?;
        if !self.eat_word("return")? {
            return Err(self.refuse(
                "tsx-function",
                "a function outside a component is one `return` of an expression",
            ));
        }
        let body = self.expr()?;
        self.eat(";")?;
        self.expect("}")?;
        Ok(Item::Fn { name, params, ret, body, span })
    }

    /// `const x = defineRoutes|defineSource|defineStyle(…)`.
    fn define(&mut self, span: Span) -> R<Item> {
        let (name, _) = self.name()?;
        self.expect("=")?;
        let (what, at) = self.name()?;
        self.expect("(")?;
        let item = match what.as_str() {
            "defineRoutes" => {
                let mut rows = Vec::new();
                self.routes(None, &mut rows)?;
                Item::Routes { slot: name, rows, span }
            }
            "defineSource" => {
                let params = self.params()?;
                self.expect(":")?;
                let shape = self.type_expr()?;
                self.expect("=>")?;
                self.expect("(")?;
                let lines = self.object_rows()?;
                self.expect(")")?;
                Item::Source { name, params, shape, lines, span }
            }
            "defineStyle" => Item::Style { name, rows: self.object_rows()?, span },
            _ => return Err(Refusal::new("tsx-refused", "a top-level `const` is `defineRoutes`, `defineSource` or `defineStyle`; state lives in a component", at)),
        };
        self.expect(")")?;
        self.eat(";")?;
        Ok(item)
    }

    /// `{ name: "/path", other: tab("/path", { child: "/path/:id" }) }`.
    fn routes(&mut self, parent: Option<usize>, rows: &mut Vec<Route>) -> R<()> {
        self.expect("{")?;
        while !self.eat("}")? {
            let (name, span) = self.name()?;
            self.expect(":")?;
            let tab = self.eat_word("tab")?;
            let nested = tab || self.eat_word("route")?;
            if nested {
                self.expect("(")?;
            }
            let pattern = match self.next()?.tok {
                Tok::Str(s) => s,
                other => {
                    return Err(Refusal::new(
                        "tsx-routes",
                        format!("a route's path is a string, found {}", describe(&other)),
                        span,
                    ))
                }
            };
            rows.push(Route { name, pattern, tab, parent, span });
            if nested {
                if self.eat(",")? && self.peek()?.tok != Tok::Punct(")") {
                    self.routes(Some(rows.len() - 1), rows)?;
                }
                self.expect(")")?;
            }
            if !self.eat(",")? {
                self.expect("}")?;
                break;
            }
        }
        Ok(())
    }

    /// `{ key: value, … }` as rows.
    fn object_rows(&mut self) -> R<Vec<(String, Expr, Span)>> {
        self.expect("{")?;
        let mut rows = Vec::new();
        while !self.eat("}")? {
            let t = self.next()?;
            let key = match t.tok {
                Tok::Ident(w) | Tok::Str(w) => w,
                other => {
                    return Err(Refusal::new(
                        "tsx-expected",
                        format!("expected a key, found {}", describe(&other)),
                        t.span,
                    ))
                }
            };
            self.expect(":")?;
            rows.push((key, self.expr()?, t.span));
            if !self.eat(",")? {
                self.expect("}")?;
                break;
            }
        }
        Ok(rows)
    }
}

pub fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(w) => format!("`{w}`"),
        Tok::Num(n) => format!("number {n}"),
        Tok::Str(_) => "a string".into(),
        Tok::Template(_) => "a template literal".into(),
        Tok::Punct(p) => format!("`{p}`"),
        Tok::Eof => "the end of the file".into(),
    }
}
