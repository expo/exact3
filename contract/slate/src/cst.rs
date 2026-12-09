//! Lossless Contract Slate lexer and sparse-indentation CST parser
//! (`LLP 1225.000` D1, `LLP 1228.003` D2).
//!
//! - Strictly 2 ASCII spaces per indent level (tabs and odd indents fail `S001`).
//! - Trailing `:` at bracket depth 0 strictly opens non-empty indented blocks.
//! - Brace-delimited records always use `:`; `=` binds values everywhere else (`S010`).
//! - Unescaped `${` in double-quoted strings fails lexing (`S009`); `//` is the sole comment (`S002`).
//! - Isolated `/-` slashdash discards subtrees cleanly so `/- text(?)` never leaks holes.
//! - `Option<&mut CstSink>` gives zero CST allocations on headless release compile.

use contract_hir_api::{ModuleId, Span};
use std::collections::BTreeSet;

/// Single UTF-8 byte-range replacement within a Slate module (`LLP 1230.000` D3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByteEdit {
    pub start: u32,
    pub end: u32,
    pub text: String,
}

/// Applicability class matching `exact_diag::Applicability` (`P13`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlateFixApplicability {
    MachineApplicable,
    PossiblyWrong,
}

/// Structured repair suggestion attached to a [`SlateDiag`] (`LLP 1230.000` D3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlateFix {
    pub title: String,
    pub applicability: SlateFixApplicability,
    pub edits: Vec<ByteEdit>,
}

/// Structured diagnostic produced by Slate lexing, parsing, HIR checking, or lowering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlateDiag {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub fix: Option<String>,
    pub fixes: Vec<SlateFix>,
}

impl SlateDiag {
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            fix: None,
            fixes: Vec::new(),
        }
    }

    pub fn with_fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    pub fn with_machine_fix(
        mut self,
        title: impl Into<String>,
        start: u32,
        end: u32,
        text: impl Into<String>,
    ) -> Self {
        self.fixes.push(SlateFix {
            title: title.into(),
            applicability: SlateFixApplicability::MachineApplicable,
            edits: vec![ByteEdit {
                start,
                end,
                text: text.into(),
            }],
        });
        self
    }

    pub fn with_machine_edits(mut self, title: impl Into<String>, edits: Vec<ByteEdit>) -> Self {
        self.fixes.push(SlateFix {
            title: title.into(),
            applicability: SlateFixApplicability::MachineApplicable,
            edits,
        });
        self
    }

    pub fn with_possible_fix(
        mut self,
        title: impl Into<String>,
        start: u32,
        end: u32,
        text: impl Into<String>,
    ) -> Self {
        self.fixes.push(SlateFix {
            title: title.into(),
            applicability: SlateFixApplicability::PossiblyWrong,
            edits: vec![ByteEdit {
                start,
                end,
                text: text.into(),
            }],
        });
        self
    }

    pub fn with_possible_edits(mut self, title: impl Into<String>, edits: Vec<ByteEdit>) -> Self {
        self.fixes.push(SlateFix {
            title: title.into(),
            applicability: SlateFixApplicability::PossiblyWrong,
            edits,
        });
        self
    }
}

/// Optional lossless green-token CST sink (`0` allocations when `None`, `LLP 1230.000` D1).
#[derive(Clone, Debug, Default)]
pub struct CstSink {
    pub tokens: Vec<(TokenKind, String, Span)>,
    /// Exact byte start offsets of ternary `?` tokens marked during parsing (`LLP 1230.000` D2).
    pub ternary_questions: BTreeSet<u32>,
    /// Exact byte start offsets of ternary `:` tokens marked during parsing (`LLP 1230.000` D2).
    pub ternary_colons: BTreeSet<u32>,
}

impl CstSink {
    /// Reconstruct the exact input source bytes by concatenating all recorded leaf tokens.
    pub fn reconstruct_text(&self) -> String {
        let mut out = String::new();
        for (kind, text, _) in &self.tokens {
            if !matches!(kind, TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof) {
                out.push_str(text);
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Ident,
    Int,
    Float,
    UnitLit,
    FieldNum,
    Str,
    HashWord,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Colon,
    Comma,
    Dot,
    DotDot,
    Question,
    QuestionQuestion,
    QuestionDot,
    Eq,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    AmpAmp,
    PipePipe,
    Arrow,
    FatArrow,
    Pipe,
    SlashDash,
    Indent,
    Dedent,
    Newline,
    TriviaSpace,
    TriviaComment,
    TriviaNewline,
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) text: String,
    pub(crate) span: Span,
    /// True if preceded by ASCII space/whitespace on the same line (used for `HashWord`
    /// and `tag (` disambiguation per `LLP 1225.000` D1).
    pub(crate) spaced: bool,
}

// --- Parsed Slate AST (lossless CST front end -> HIR input) ---

#[derive(Clone, Debug, PartialEq)]
pub struct SlateModule {
    pub module: ModuleId,
    pub uses: Vec<UseDecl>,
    pub types: Vec<TypeDecl>,
    pub enums: Vec<EnumDecl>,
    pub routes: Vec<RoutesDecl>,
    pub apis: Vec<ApiDecl>,
    pub sources: Vec<SourceDecl>,
    pub collections: Vec<CollectionDecl>,
    pub styles: Vec<StyleDecl>,
    pub tokens: Vec<(String, Expr, Span)>,
    pub theme: Vec<(String, Expr, Span)>,
    pub pure_fns: Vec<DefDecl>,
    pub components: Vec<ComponentDecl>,
    pub asserts: Vec<AssertDecl>,
    pub previews: Vec<PreviewDecl>,
    pub tests: Vec<TestDecl>,
    pub properties: Vec<PropertyDecl>,
    /// Raw byte spans of unparsed media/decoration blocks preserved verbatim by `format_slate`.
    pub opaque_blocks: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumDecl {
    pub exported: bool,
    pub name: String,
    pub variants: Vec<SumVariant>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SumVariant {
    StringLit(String),
    Tag {
        name: String,
        params: Vec<(String, TypeExpr)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefinementPred {
    Range(String, String),
    NotEmpty,
    MaxLength(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoutesDecl {
    pub name: String,
    pub items: Vec<RouteItem>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RouteItem {
    Route {
        is_tab: bool,
        name: String,
        pattern: String,
        target: Option<RouteTarget>,
        render: Option<String>,
        presentation: Option<String>,
        children: Vec<RouteItem>,
        span: Span,
    },
    Redirect {
        from: String,
        to: String,
        span: Span,
    },
    NotFound {
        target: Option<RouteTarget>,
        render: Option<String>,
        presentation: Option<String>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RouteTarget {
    pub component: String,
    pub args: Vec<(String, Option<Expr>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApiDecl {
    pub name: String,
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body_json: bool,
    pub sources: Vec<SourceDecl>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskDecl {
    pub name: String,
    pub mount: bool,
    pub when_gate: Option<Expr>,
    pub key: Option<Expr>,
    pub stmts: Vec<(String, Vec<Expr>, Span)>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestDecl {
    pub name: String,
    pub raw_span: Span,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyDecl {
    pub kind: String,
    pub raw_span: Span,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UseDecl {
    pub names: Vec<String>,
    pub aliases: Vec<Option<String>>,
    pub path: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeDecl {
    pub exported: bool,
    pub name: String,
    pub body: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeExpr {
    Name(String),
    Option(Box<TypeExpr>),
    List(Box<TypeExpr>),
    BoundedList(Box<TypeExpr>, u32),
    Id(String),
    IdCarrier(String, String),
    Record(Vec<(String, TypeExpr)>),
    Sum(Vec<SumVariant>),
    Refined(Box<TypeExpr>, RefinementPred),
    Event(Vec<TypeExpr>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceDecl {
    pub name: String,
    pub params: Vec<(String, TypeExpr)>,
    pub ret: TypeExpr,
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body_json: bool,
    pub graphql: Option<String>,
    pub pointer: Option<String>,
    pub remote_profile: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CollectionDecl {
    pub name: String,
    pub row_type: String,
    pub key_field: String,
    pub origin: bool,
    pub order: Vec<(String, bool)>,
    pub partition_account: bool,
    pub keep_sealed: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StyleDecl {
    pub exported: bool,
    pub name: String,
    pub params: Vec<(String, TypeExpr)>,
    pub extends: Option<String>,
    pub props: Vec<(String, Expr, Span)>,
    pub states: Vec<(String, Vec<(String, Expr, Span)>)>,
    pub when_blocks: Vec<(Expr, Vec<(String, Expr, Span)>)>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentDecl {
    pub exported: bool,
    pub name: String,
    pub props: Vec<PropParam>,
    pub states: Vec<StateDecl>,
    pub derives: Vec<DeriveDecl>,
    pub loads: Vec<LoadDecl>,
    pub sends: Vec<SendDecl>,
    pub provides: Vec<(String, Expr, Span)>,
    pub injects: Vec<(String, TypeExpr, Span)>,
    pub slots: Vec<(Option<String>, Span)>,
    pub chrome_entries: Vec<(String, Expr, Span)>,
    pub tasks: Vec<TaskDecl>,
    pub defs: Vec<DefDecl>,
    pub ons: Vec<OnDecl>,
    pub fragments: Vec<FragmentDecl>,
    pub styles: Vec<StyleDecl>,
    pub view: Vec<ViewNode>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropParam {
    pub name: String,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateHome {
    State,
    Url,
    Entry,
    Persist,
    Secret,
    Session,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StateDecl {
    pub home: StateHome,
    pub name: String,
    pub key: Option<String>,
    pub ty: Option<TypeExpr>,
    pub init: Expr,
    pub persist: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeriveDecl {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadDecl {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub source: String,
    pub args: Vec<Expr>,
    pub for_each: Option<(String, Expr)>,
    pub when_gate: Option<Expr>,
    pub remote_profile: Option<String>,
    pub fallback: Option<Expr>,
    pub keep: bool,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendPolicyKind {
    Exclusive,
    Latest,
    Queue(u8),
    Parallel(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SendDecl {
    pub name: String,
    pub params: Vec<(String, TypeExpr)>,
    pub ty: Option<TypeExpr>,
    pub source: String,
    pub args: Vec<Expr>,
    pub policy: SendPolicyKind,
    pub queue_key: Option<Expr>,
    pub refreshes: Vec<String>,
    pub then_action: Option<String>,
    pub optimistic: Vec<(String, Expr, Span)>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DefDecl {
    pub exported: bool,
    pub is_fn: bool,
    pub name: String,
    pub params: Vec<(String, TypeExpr)>,
    pub ret: Option<TypeExpr>,
    pub when_guard: Option<Expr>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OnDecl {
    pub target: String,
    pub kind: String, // "ok", "err", "sent", "settled", "mount", etc.
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FragmentDecl {
    pub name: String,
    pub params: Vec<(String, TypeExpr)>,
    pub view: Vec<ViewNode>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AssertDecl {
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreviewDecl {
    pub name: String,
    pub options: Vec<ViewAttr>,
    pub provides: Vec<(String, Expr, Span)>,
    pub body: Vec<ViewNode>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MatchPattern {
    Wildcard(Span),
    Str(String, Span),
    StrOr(Vec<String>, Span),
    Int(i64, Span),
    Bool(bool, Span),
    Null(Span),
    Outcome {
        tag: String,
        binders: Vec<String>,
        span: Span,
    },
    Variant {
        qualifier: Option<String>,
        name: String,
        args: Vec<MatchPattern>,
        span: Span,
    },
    Ident(String, Span),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Let {
        name: String,
        ty: Option<TypeExpr>,
        expr: Expr,
        span: Span,
    },
    Assign {
        target: String,
        expr: Expr,
        span: Span,
    },
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        elif_branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Vec<Stmt>,
        span: Span,
    },
    IfLet {
        name: String,
        expr: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
        span: Span,
    },
    Match {
        subject: Expr,
        arms: Vec<(MatchPattern, Vec<Stmt>)>,
        span: Span,
    },
    Return {
        expr: Option<Expr>,
        span: Span,
    },
    Send {
        slot: String,
        source: Option<String>,
        args: Vec<Expr>,
        span: Span,
    },
    Emit {
        event: String,
        args: Vec<Expr>,
        span: Span,
    },
    Go {
        target: String,
        args: Vec<Expr>,
        replace: bool,
        span: Span,
    },
    Back {
        span: Span,
    },
    Reload {
        target: String,
        span: Span,
    },
    Reset {
        target: String,
        span: Span,
    },
    Focus {
        anchor: String,
        span: Span,
    },
    Abort {
        span: Span,
    },
    Expr {
        expr: Expr,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewAttr {
    pub name: String,
    pub value: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewNode {
    Element {
        tag: String,
        anchor: Option<String>,
        attrs: Vec<ViewAttr>,
        inline_content: Option<Expr>,
        children: Vec<ViewNode>,
        span: Span,
    },
    ComponentUse {
        name: String,
        anchor: Option<String>,
        attrs: Vec<ViewAttr>,
        children: Vec<ViewNode>,
        span: Span,
    },
    If {
        cond: Expr,
        then_children: Vec<ViewNode>,
        elif_branches: Vec<(Expr, Vec<ViewNode>)>,
        else_children: Vec<ViewNode>,
        span: Span,
    },
    IfLet {
        name: String,
        expr: Expr,
        then_children: Vec<ViewNode>,
        else_children: Vec<ViewNode>,
        span: Span,
    },
    Match {
        subject: Expr,
        arms: Vec<(MatchPattern, Vec<ViewNode>)>,
        span: Span,
    },
    For {
        item: String,
        index: Option<String>,
        list: Expr,
        key: Option<Expr>,
        body: Vec<ViewNode>,
        empty: Vec<ViewNode>,
        span: Span,
    },
    SlotOutlet {
        name: Option<String>,
        params: Vec<(String, Expr)>,
        fallback: Vec<ViewNode>,
        span: Span,
    },
    SlotFill {
        name: Option<String>,
        binders: Vec<String>,
        inline_expr: Option<Expr>,
        body: Vec<ViewNode>,
        span: Span,
    },
    Chrome {
        name: String,
        body: Vec<ViewNode>,
        span: Span,
    },
    WithStyle {
        attrs: Vec<ViewAttr>,
        body: Vec<ViewNode>,
        span: Span,
    },
    Let {
        name: String,
        expr: Expr,
        span: Span,
    },
    Hole(Span),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Int(i64, Span),
    Float(f64, Span),
    UnitLit(String, Span),
    Bool(bool, Span),
    Str(String, Span),
    Interpolated(Vec<Expr>, Span),
    HexColor(String, Span),
    Anchor(String, Span),
    Null(Span),
    Ident(String, Span),
    Hole(Span),
    Unary {
        op: UnOp,
        expr: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
        span: Span,
    },
    Coalesce {
        left: Box<Expr>,
        right: Box<Expr>,
        span: Span,
    },
    Ternary {
        cond: Box<Expr>,
        yes: Box<Expr>,
        no: Box<Expr>,
        span: Span,
    },
    Field {
        base: Box<Expr>,
        field: String,
        optional: bool,
        span: Span,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        span: Span,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        span: Span,
    },
    NamedArg {
        name: String,
        value: Box<Expr>,
        span: Span,
    },
    With {
        base: Box<Expr>,
        fields: Vec<(String, Expr)>,
        span: Span,
    },
    Match {
        subject: Box<Expr>,
        arms: Vec<(MatchPattern, Expr)>,
        span: Span,
    },
    Lambda {
        params: Vec<String>,
        body: Box<Expr>,
        span: Span,
    },
    Record {
        fields: Vec<(String, Expr)>,
        span: Span,
    },
    List {
        items: Vec<Expr>,
        span: Span,
    },
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Self::Int(_, s)
            | Self::Float(_, s)
            | Self::UnitLit(_, s)
            | Self::Bool(_, s)
            | Self::Str(_, s)
            | Self::Interpolated(_, s)
            | Self::HexColor(_, s)
            | Self::Anchor(_, s)
            | Self::Null(s)
            | Self::Ident(_, s)
            | Self::Hole(s)
            | Self::Unary { span: s, .. }
            | Self::Binary { span: s, .. }
            | Self::Coalesce { span: s, .. }
            | Self::Ternary { span: s, .. }
            | Self::Field { span: s, .. }
            | Self::Index { span: s, .. }
            | Self::Call { span: s, .. }
            | Self::NamedArg { span: s, .. }
            | Self::With { span: s, .. }
            | Self::Match { span: s, .. }
            | Self::Lambda { span: s, .. }
            | Self::Record { span: s, .. }
            | Self::List { span: s, .. } => *s,
        }
    }
}

/// Lex and parse one Contract Slate source module (strict fail-closed).
pub fn parse_module(
    module: ModuleId,
    source: &str,
    mut sink: Option<&mut CstSink>,
) -> Result<SlateModule, Vec<SlateDiag>> {
    let mut diags = Vec::new();
    let tokens = crate::lexer::lex(module, source, &mut sink, &mut diags);
    if !diags.is_empty() {
        return Err(diags);
    }
    let (parsed, parse_diags, ternary_questions, ternary_colons) =
        crate::parser::parse_tokens_recovering(module, source, tokens);
    if let Some(s) = sink.as_deref_mut() {
        s.ternary_questions = ternary_questions;
        s.ternary_colons = ternary_colons;
    }
    if !parse_diags.is_empty() {
        return Err(parse_diags);
    }
    Ok(parsed)
}

/// Lex and parse one Contract Slate source module with error recovery (`LLP 1230.000` D1):
/// continues past recoverable lexical diagnostics so parser diagnostics and best-effort
/// AST items are both returned on one pass.
pub fn parse_module_recovering(
    module: ModuleId,
    source: &str,
    mut sink: Option<&mut CstSink>,
) -> (SlateModule, Vec<SlateDiag>) {
    let mut diags = Vec::new();
    let tokens = crate::lexer::lex(module, source, &mut sink, &mut diags);
    let (parsed, parse_diags, ternary_questions, ternary_colons) =
        crate::parser::parse_tokens_recovering(module, source, tokens);
    if let Some(s) = sink.as_deref_mut() {
        s.ternary_questions = ternary_questions;
        s.ternary_colons = ternary_colons;
    }
    diags.extend(parse_diags);
    (parsed, diags)
}
