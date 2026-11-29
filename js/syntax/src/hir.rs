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
    /// A captured binding a closure holds by value, with no cell: nothing
    /// assigns it after its declaration, and every closure that captures it
    /// is made after its declaration has run.
    pub by_value: bool,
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
    Object(Vec<(Key, Pattern)>, Option<Box<Pattern>>),
    Array(Vec<Option<Pattern>>, Option<Box<Pattern>>),
    Default(Box<Pattern>, Expr),
    Reference(Box<Expr>),
}
#[derive(Debug, Clone)]
pub struct Function {
    pub scope: Id,
    pub name: Option<Id>,
    pub receiver: Option<Id>,
    pub derived_constructor: bool,
    pub arguments: Option<Id>,
    pub new_target: Option<Id>,
    pub display_name: String,
    pub source: String,
    pub constructable: bool,
    pub generator: bool,
    pub asynchronous: bool,
    pub params: Vec<Pattern>,
    pub rest: Option<Pattern>,
    pub body: Vec<Stmt>,
}
#[derive(Debug, Clone)]
pub enum Key {
    Named(String),
    Computed(Box<Expr>),
    Private(Id),
}
#[derive(Debug, Clone)]
pub struct Class {
    pub name: String,
    pub binding: Option<Id>,
    pub prototype: Id,
    pub value: Id,
    pub heritage: Option<(Id, Box<Expr>)>,
    pub private_names: Vec<(String, Id)>,
    pub constructor: Option<Function>,
    pub initializer: Option<Function>,
    pub elements: Vec<ClassElement>,
}
#[derive(Debug, Clone)]
pub enum ClassElement {
    Method {
        key: Key,
        accessor: Option<bool>,
        is_static: bool,
        function: Function,
    },
    Field {
        key: Key,
        captured_key: Option<Id>,
        static_value: Option<Expr>,
    },
    Block(Vec<Stmt>),
}
#[derive(Debug, Clone)]
pub enum ObjectEntry {
    Property(Key, Expr, Option<bool>),
    Spread(Expr),
    /// `__proto__: value` (ECMA-262 §13.2.5.5).
    Prototype(Expr),
}
#[derive(Debug, Clone)]
pub struct TemplatePart {
    pub cooked: Option<Vec<u8>>,
    pub raw: Vec<u8>,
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
    Class(Box<Class>),
    Object(Vec<ObjectEntry>),
    Array(Vec<Option<Expr>>),
    Spread(Box<Expr>),
    SuperMember(Box<Expr>, Box<Expr>, Key),
    SuperCall {
        parent: Id,
        receiver: Id,
        new_target: Id,
        class: Id,
        args: Vec<Expr>,
    },
    CheckedThis(Id),
    PrivateIn(Id, Box<Expr>),
    DefineField(Box<Expr>, Key, Box<Expr>),
    Yield(Option<Box<Expr>>, bool),
    Await(Box<Expr>),
    DynamicImport {
        root: Id,
        request: usize,
        options: Option<Box<Expr>>,
    },
    Member(Box<Expr>, Key),
    Call(Box<Expr>, Vec<Expr>, bool),
    Chain(Box<Expr>),
    OptionalMember(Box<Expr>, Key),
    OptionalCall(Box<Expr>, Vec<Expr>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Update(String, Box<Expr>, bool),
    Assign(String, Box<Expr>, Box<Expr>),
    Destructure(Box<Pattern>, Box<Expr>),
    Conditional(Box<Expr>, Box<Expr>, Box<Expr>),
    Sequence(Vec<Expr>),
    Template(Vec<Expr>),
    TaggedTemplate(Box<Expr>, Vec<TemplatePart>, Vec<Expr>),
    RegExp(Vec<u8>, Vec<u8>),
    /// The magnitude of a BigInt literal, in lowercase hexadecimal digits.
    BigInt(Vec<u8>),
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
    ForOf(Pattern, Expr, Box<Stmt>, bool, bool),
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
            PatternKind::Object(fields, rest) => {
                fields.iter().for_each(|(_, p)| p.bindings(out));
                if let Some(rest) = rest {
                    rest.bindings(out);
                }
            }
            PatternKind::Array(items, rest) => {
                items.iter().flatten().for_each(|p| p.bindings(out));
                if let Some(rest) = rest {
                    rest.bindings(out);
                }
            }
            PatternKind::Default(p, _) => p.bindings(out),
            PatternKind::Reference(_) => {}
        }
    }
}
