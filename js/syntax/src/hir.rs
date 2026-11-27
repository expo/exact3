//! Binding IDs are module-local. A function owns its register bindings and
//! accesses other functions' captured bindings through cells.
use crate::Analysis;
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}
pub type Id = usize;
#[derive(Debug)]
pub struct Symbol {
    pub name: String,
    pub owner: Id,
    pub global: bool,
    pub captured: bool,
    pub immutable: bool,
    pub lexical: bool,
}
#[derive(Debug)]
pub struct Module {
    pub body: Vec<Stmt>,
    pub symbols: Vec<Symbol>,
    pub exports: Vec<(String, Id)>,
    pub analysis: Analysis,
}
#[derive(Debug, Clone)]
pub struct Node<T> {
    pub span: Span,
    pub kind: T,
}
pub type Expr = Node<ExprKind>;
pub type Stmt = Node<StmtKind>;
pub type Pattern = Node<PatternKind>;
#[derive(Debug, Clone)]
pub enum ForInTarget {
    Binding(Pattern, bool),
    Assignment(Expr),
}

#[derive(Debug, Clone)]
pub enum PatternKind {
    Id(Id),
    Object(Vec<(String, Pattern)>),
    Array(Vec<Option<Pattern>>),
    Default(Box<Pattern>, Expr),
}
#[derive(Debug, Clone)]
pub struct Function {
    pub scope: Id,
    pub name: Option<Id>,
    pub receiver: Option<Id>,
    pub arguments: Option<Id>,
    pub display_name: String,
    pub source: String,
    pub constructable: bool,
    pub params: Vec<Pattern>,
    pub rest: Option<Pattern>,
    pub body: Vec<Stmt>,
}
#[derive(Debug, Clone)]
pub enum Key {
    Named(String),
    Computed(Box<Expr>),
}
#[derive(Debug, Clone)]
pub struct Method {
    pub name: String,
    pub kind: String,
    pub function: Function,
}
#[derive(Debug, Clone)]
pub enum ExprKind {
    Number(f64),
    String(Vec<u8>),
    Bool(bool),
    Null,
    Undefined,
    Local(Id),
    Global(String),
    Function(Box<Function>),
    Class(Vec<Method>, Option<(Id, Box<Expr>)>),
    Object(Vec<(Key, Expr, Option<bool>)>),
    Array(Vec<Option<Expr>>),
    SuperMember(Box<Expr>, Box<Expr>, Key),
    SuperCall(Box<Expr>, Box<Expr>, Vec<Expr>),
    Member(Box<Expr>, Key),
    Call(Box<Expr>, Vec<Expr>, bool),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Update(String, Box<Expr>, bool),
    Assign(String, Box<Expr>, Box<Expr>),
    Conditional(Box<Expr>, Box<Expr>, Box<Expr>),
    Sequence(Vec<Expr>),
    Template(Vec<Expr>),
}
#[derive(Debug, Clone)]
pub enum StmtKind {
    Empty,
    Block(Vec<Stmt>),
    Expr(Expr),
    Decl(Vec<(Pattern, Option<Expr>)>, bool),
    Function(Id, Function),
    Return(Option<Expr>),
    Throw(Expr),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    Loop {
        init: Option<Box<Stmt>>,
        test: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
        post: bool,
    },
    ForOf(Pattern, Expr, Box<Stmt>, bool),
    ForIn(ForInTarget, Expr, Box<Stmt>),
    Switch(Expr, Vec<(Option<Expr>, Vec<Stmt>)>),
    Label(String, Box<Stmt>),
    Break(Option<String>),
    Continue(Option<String>),
    Try(
        Vec<Stmt>,
        Option<(Option<Pattern>, Vec<Stmt>)>,
        Option<Vec<Stmt>>,
    ),
}

impl Pattern {
    pub fn bindings(&self, out: &mut Vec<Id>) {
        match &self.kind {
            PatternKind::Id(i) => out.push(*i),
            PatternKind::Object(fields) => fields.iter().for_each(|(_, p)| p.bindings(out)),
            PatternKind::Array(items) => items.iter().flatten().for_each(|p| p.bindings(out)),
            PatternKind::Default(p, _) => p.bindings(out),
        }
    }
}
