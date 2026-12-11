//! Contract vNext AST metadata and first-class typed variants (LLP 1218.000, LLP 1223.001).
//!
//! Auxiliary metadata lives optionally inside [`crate::NameSpans`] (`None` when
//! untouched) so apps that use none of these forms pay zero allocation overhead
//! while multi-file `use` merges carry declarations across files automatically.

use crate::ast::{Attr, Binding, Expr, Node, Param, Stmt, TypeExpr};
use crate::Span;
use std::collections::BTreeMap;

/// Synthetic attribute carrying `style=[...]` composed styles until post-merge normalization.
pub const STYLE_LIST_ATTR: &str = "@style-list";

/// Outcome state discriminator for `expr is Ok|Pending|Failed|Idle` (`LLP 1223.001` D1/D6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutcomeVariant {
    /// Settled successfully with a value.
    Ok,
    /// In-flight request.
    Pending,
    /// Settled with a `Failure`.
    Failed,
    /// Inactive gated resource or uninvoked mutation.
    Idle,
}

impl OutcomeVariant {
    /// Canonical spelling (`"Ok"`, `"Pending"`, `"Failed"`, `"Idle"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "Ok",
            Self::Pending => "Pending",
            Self::Failed => "Failed",
            Self::Idle => "Idle",
        }
    }

    /// Parse from identifier spelling.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Ok" => Some(Self::Ok),
            "Pending" => Some(Self::Pending),
            "Failed" => Some(Self::Failed),
            "Idle" => Some(Self::Idle),
            _ => None,
        }
    }
}

/// Resolved resource or mutation subject attached to an `Outcome` `match` (`LLP 1223.001` D6).
#[derive(Debug, Clone, PartialEq)]
pub struct OutcomeSubject {
    /// Resource or mutation identifier (rewritten to lifted name on route-resource lifting).
    pub name: String,
    /// `true` when matching a `mutation`, `false` when matching a `resource`.
    pub is_mutation: bool,
    /// For gated `resource ... when cond`, the hoisted gate expression (`__gate_<r>`).
    pub gate: Option<Box<Expr>>,
}

/// Pattern on a multi-arm `match` over `Outcome`, tagged `enum`, or string-vocab `enum` (`LLP 1223.001` D6).
#[derive(Debug, Clone, PartialEq)]
pub enum MatchPattern {
    /// `[Enum.]Variant[(a, b)]` (covers tagged `enum` variants and `Outcome` `Ok`/`Pending`/`Failed`/`Idle`).
    Variant {
        /// Optional enum qualifier written before `.Variant`.
        qualifier: Option<String>,
        /// Variant name.
        variant: String,
        /// Bound payload names in positional order.
        bindings: Vec<String>,
    },
    /// One or more string-vocabulary literal patterns (`"featured"` or `"price-asc" | "price-desc"`).
    StrLits(Vec<String>),
    /// Catch-all wildcard `_`.
    Wildcard,
}

impl MatchPattern {
    /// Bound variable names introduced by this pattern in source order.
    pub fn bindings(&self) -> &[String] {
        match self {
            Self::Variant { bindings, .. } => bindings,
            Self::StrLits(_) | Self::Wildcard => &[],
        }
    }

    /// Variant name if this is a [`MatchPattern::Variant`].
    pub fn variant_name(&self) -> Option<&str> {
        match self {
            Self::Variant { variant, .. } => Some(variant),
            Self::StrLits(_) | Self::Wildcard => None,
        }
    }
}

/// One arm of an [`crate::ast::Expr::EnumMatch`] (`LLP 1196` D2b, `LLP 1223.001` D6).
#[derive(Debug, Clone, PartialEq)]
pub struct EnumMatchArm {
    /// Pattern matched by this arm.
    pub pattern: MatchPattern,
    /// Arm expression.
    pub body: Expr,
    /// Where.
    pub span: Span,
}

/// One arm of a view [`Node::MatchArms`] (`LLP 1223.001` D1/D6).
#[derive(Debug, Clone, PartialEq)]
pub struct ViewMatchArm {
    /// Pattern matched by this arm.
    pub pattern: MatchPattern,
    /// Arm view body.
    pub body: Vec<Node>,
    /// Where.
    pub span: Span,
}

/// One arm of an action [`Stmt::MatchArms`] (`LLP 1223.001` D1/D6).
#[derive(Debug, Clone, PartialEq)]
pub struct StmtMatchArm {
    /// Pattern matched by this arm.
    pub pattern: MatchPattern,
    /// Arm statement body.
    pub body: Vec<Stmt>,
    /// Where.
    pub span: Span,
}

/// Top-level and component-level Contract vNext metadata carried beside a [`crate::File`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VNextSyntax {
    /// Default prop expressions keyed by `(component_name, prop_name)`.
    pub prop_defaults: BTreeMap<(String, String), Expr>,
    /// Shorthand string-vocabulary enums (`enum Sort = *"featured" | "price-asc"`).
    pub enum_vocabs: BTreeMap<String, EnumVocab>,
    /// Inline bounded scalar refinements (`number where lo..hi`, `string where !isEmpty`).
    pub refinements: Vec<ScalarRefinement>,
    /// Component-local pure `fragment` declarations keyed by `(component, fragment)`.
    pub fragments: BTreeMap<(String, String), FragmentDecl>,
    /// Named `@section` slots declared by custom components.
    pub named_slots: BTreeMap<String, Vec<String>>,
    /// Pure upward `chrome` declarations keyed by component name.
    pub chrome: BTreeMap<String, ChromeDecl>,
    /// Compile-time normalizing assertions (`assert lhs === rhs` / `assert expr`).
    pub asserts: Vec<AssertDecl>,
    /// Build-time pure component state-transition assertions (`LLP 1223.002` D2).
    pub assert_scenarios: Vec<AssertScenarioDecl>,
    /// Source-resident component preview declarations (`preview "Name" (...)`).
    pub previews: Vec<PreviewDecl>,
    /// Explicit root & capability header (`app Root uses [...]`).
    pub app: Option<AppDecl>,
    /// Spans of dev-only typed holes (`?`) written in the file.
    pub holes: Vec<Span>,
    /// `api` endpoint aliases `(api_name, endpoint_name) -> lowered_source_name`.
    pub api_aliases: BTreeMap<(String, String), String>,
    /// Declared `source` return shapes keyed by lowered source name (for `resource` shape inference).
    pub source_shapes: BTreeMap<String, TypeExpr>,
    /// Build-time typed static data declarations (`data name: T from "./path"`, `LLP 1234`).
    pub data_decls: Vec<DataDecl>,
    /// Evaluated static route page slugs keyed by route name (`pages=<pure-expr>`, `LLP 1235`).
    pub route_static_pages: BTreeMap<String, Vec<String>>,
}

impl VNextSyntax {
    /// Merge another file's vNext metadata into this one.
    pub fn extend(&mut self, other: Self) {
        self.prop_defaults.extend(other.prop_defaults);
        self.enum_vocabs.extend(other.enum_vocabs);
        self.refinements.extend(other.refinements);
        self.fragments.extend(other.fragments);
        self.named_slots.extend(other.named_slots);
        self.chrome.extend(other.chrome);
        self.asserts.extend(other.asserts);
        self.assert_scenarios.extend(other.assert_scenarios);
        self.previews.extend(other.previews);
        if self.app.is_none() {
            self.app = other.app;
        }
        self.holes.extend(other.holes);
        self.api_aliases.extend(other.api_aliases);
        self.source_shapes.extend(other.source_shapes);
        self.data_decls.extend(other.data_decls);
        self.route_static_pages.extend(other.route_static_pages);
    }
}

/// Admitted static data file format (`LLP 1234` D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StaticDataFormat {
    /// Strict RFC 8259 JSON (`.json`), validated against the declared Contract type.
    Json,
    /// UTF-8 text (`.md` or `.txt`), bound as `string` (or `string where !isEmpty`).
    Text,
}

/// Contents of a static data file loaded by the Contract file driver (`LLP 1234` D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedDataFile {
    /// Format selected by the resolved file extension.
    pub format: StaticDataFormat,
    /// Public display path relative to the app or package root (for diagnostics).
    pub display_path: String,
    /// Full UTF-8 file contents, loaded under the 16 MiB cap.
    pub text: std::sync::Arc<str>,
}

/// Build-time typed static data binding:
/// - `data name: T from "./path"` (`LLP 1234` D1)
/// - `data name: T = expr` (`LLP 1254.001` D1)
#[derive(Debug, Clone, PartialEq)]
pub struct DataDecl {
    /// Binding name (lives in `Kind::Call`, rescoped across `use` boundaries).
    pub name: String,
    /// Declared Contract type (validated against file contents or inline expr in `contract/types`).
    pub ty: TypeExpr,
    /// Relative path specifier written after `from` (empty when `inline_expr` is `Some`).
    pub path: String,
    /// Optional pure constant inline initializer (`data name: T = expr`, `LLP 1254.001` D1).
    pub inline_expr: Option<Expr>,
    /// Declaration span.
    pub span: Span,
    /// Span of the path string literal or inline initializer expression.
    pub path_span: Span,
    /// File contents loaded by the driver (`None` in standalone text-only compiles or inline `data`).
    pub loaded: Option<LoadedDataFile>,
}

/// Finite string vocabulary with an optional `*` default (`enum Sort = *"featured" | "price-asc"`).
#[derive(Debug, Clone, PartialEq)]
pub struct EnumVocab {
    /// Distinct allowed string values in declaration order.
    pub values: Vec<String>,
    /// Optional default value marked with `*`.
    pub default: Option<String>,
    /// Declaration span.
    pub span: Span,
}

/// Typed declaration site to which a [`ScalarRefinement`] attaches (`LLP 1223.002` D3).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RefinementTarget {
    /// Field of a declared `shape`.
    ShapeField {
        /// Shape name.
        shape: String,
        /// Field name.
        field: String,
    },
    /// Component `prop` / `in` parameter.
    Prop {
        /// Component name.
        component: String,
        /// Prop name.
        prop: String,
    },
    /// Component `state` slot.
    State {
        /// Component name.
        component: String,
        /// State name.
        state: String,
    },
    /// Parameter of a top-level `fn`.
    FnParam {
        /// Function name.
        func: String,
        /// Parameter name.
        param: String,
    },
    /// Return type of a top-level `fn`.
    FnRet {
        /// Function name.
        func: String,
    },
    /// Parameter of a component `action`.
    ActionParam {
        /// Component name.
        component: String,
        /// Action name.
        action: String,
        /// Parameter name.
        param: String,
    },
    /// Top-level build-time `data` binding (`LLP 1234` D3).
    Data {
        /// Binding name.
        name: String,
    },
}

impl RefinementTarget {
    /// Human-readable description of this refinement site for diagnostics.
    pub fn describe(&self) -> String {
        match self {
            Self::ShapeField { shape, field } => format!("{shape}.{field}"),
            Self::Prop { component, prop } => format!("{component}.{prop}"),
            Self::State { component, state } => format!("{component}.{state}"),
            Self::FnParam { func, param } => format!("fn {func}({param})"),
            Self::FnRet { func } => format!("fn {func}() return"),
            Self::ActionParam {
                component,
                action,
                param,
            } => format!("{component}.{action}({param})"),
            Self::Data { name } => format!("data {name}"),
        }
    }
}

/// Bounded scalar refinement attached to a shape field, prop, state, fn, or action (`T where pred`).
#[derive(Debug, Clone, PartialEq)]
pub struct ScalarRefinement {
    /// Typed declaration target (`LLP 1223.002` D3).
    pub target: RefinementTarget,
    /// Constraint kind.
    pub kind: RefinementKind,
    /// Declaration span.
    pub span: Span,
}

/// Bounded predicate admitted on scalar types (`LLP 1218.000` D2).
#[derive(Debug, Clone, PartialEq)]
pub enum RefinementKind {
    /// Inclusive numeric range `lo..hi`.
    Range {
        /// Inclusive lower bound.
        min: f64,
        /// Inclusive upper bound.
        max: f64,
    },
    /// Non-empty string or list (`!isEmpty`).
    NonEmpty,
}

/// Component-local pure view fragment (`fragment name(p: T, ...)`).
#[derive(Debug, Clone, PartialEq)]
pub struct FragmentDecl {
    /// Fragment name.
    pub name: String,
    /// Typed parameters.
    pub params: Vec<Param>,
    /// View body nodes.
    pub body: Vec<Node>,
    /// Declaration span.
    pub span: Span,
}

/// Pure upward `chrome` preference declaration on a route component.
#[derive(Debug, Clone, PartialEq)]
pub struct ChromeDecl {
    /// Navigation bar title expression.
    pub title: Option<Expr>,
    /// Whether the enclosing tab bar is shown (`true` / `false`).
    pub tab_bar: Option<Expr>,
    /// Navigation bar mode (`"none"`, `"auto"`, etc.).
    pub bar: Option<Expr>,
    /// Whether `scroll-edge = primary` auto-binds the first scroll/list descendant.
    pub scroll_edge_primary: bool,
    /// Declaration span.
    pub span: Span,
}

/// Top-level compile-time normalizing assertion (`assert lhs === rhs` or `assert expr`).
#[derive(Debug, Clone, PartialEq)]
pub struct AssertDecl {
    /// Left-hand (or sole boolean) expression.
    pub lhs: Expr,
    /// Optional expected right-hand expression for `lhs === rhs`.
    pub rhs: Option<Expr>,
    /// Declaration span.
    pub span: Span,
}

/// One step inside a pure component state-transition `assert` scenario (`LLP 1223.002` D2).
#[derive(Debug, Clone, PartialEq)]
pub enum AssertStep {
    /// `do actionName` or `do actionName(arg1, ...)`.
    Do {
        /// Action name on the target component.
        action: String,
        /// Pure argument expressions.
        args: Vec<Expr>,
        /// Step span.
        span: Span,
    },
    /// `expect expr` or `expect lhs === rhs`.
    Expect {
        /// Condition or left-hand side expression.
        lhs: Expr,
        /// Optional right-hand side expression for `===`.
        rhs: Option<Expr>,
        /// Step span.
        span: Span,
    },
}

/// Build-time pure component state-transition assertion (`LLP 1223.002` D2):
/// `assert Component(prop=expr, ...) { do act(...); expect ... }`.
#[derive(Debug, Clone, PartialEq)]
pub struct AssertScenarioDecl {
    /// Target component name.
    pub component: String,
    /// Component prop arguments (`name=expr`).
    pub args: Vec<Attr>,
    /// Sequence of `do` and `expect` steps.
    pub steps: Vec<AssertStep>,
    /// Declaration span.
    pub span: Span,
}

/// Top-level source-resident component preview (`preview "Name" (scheme="dark", ...)`).
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewDecl {
    /// Human-readable preview name.
    pub name: String,
    /// Preview environment options (`scheme`, `text-scale`, `width`, `height`, `now`, etc.).
    pub options: Vec<Attr>,
    /// Optional `provide { ... }` bindings injected into previewed components (`LLP 1223.003` D3).
    pub provides: Vec<Binding>,
    /// Previewed view tree (typically one `Node::Use`).
    pub body: Vec<Node>,
    /// Declaration span.
    pub span: Span,
}

/// Capability-closed explicit root declaration (`app RootComponent uses [...]`).
#[derive(Debug, Clone, PartialEq)]
pub struct AppDecl {
    /// Explicit root component name.
    pub root: String,
    /// Allowed capability grants.
    pub capabilities: Vec<AppCapability>,
    /// Declaration span.
    pub span: Span,
}

/// One capability listed inside `app Name uses [...]`.
#[derive(Debug, Clone, PartialEq)]
pub enum AppCapability {
    /// Allowed HTTP origin prefix, e.g. `http("https://notes.example")`.
    Http(String, Span),
    /// Declarative routing (`routes`).
    Routes(Span),
    /// Timers (`every` / `after` tasks).
    Timers(Span),
    /// Local persistence / collections (`storage`).
    Storage(Span),
    /// Named package or capability identifier.
    Named(String, Span),
}

impl crate::NameSpans {
    /// Read-only access to Contract vNext metadata, when present.
    pub fn vnext(&self) -> Option<&VNextSyntax> {
        self.vnext.as_deref()
    }

    /// Mutable access to Contract vNext metadata, allocating lazily on first use.
    pub fn vnext_mut(&mut self) -> &mut VNextSyntax {
        self.vnext.get_or_insert_with(Box::default)
    }

    /// Clear empty vNext metadata before semantic AST comparison (`LLP 1223.000` D5).
    pub(crate) fn clear_vnext(&mut self) {
        self.vnext = None;
    }
}

impl crate::File {
    /// Read-only access to Contract vNext metadata on this file.
    pub fn vnext(&self) -> Option<&VNextSyntax> {
        self.names.vnext()
    }

    /// Compile-time assertions declared in this file.
    pub fn asserts(&self) -> &[AssertDecl] {
        self.vnext().map_or(&[], |v| &v.asserts)
    }

    /// Build-time pure component state-transition assertions (`LLP 1223.002` D2).
    pub fn assert_scenarios(&self) -> &[AssertScenarioDecl] {
        self.vnext().map_or(&[], |v| &v.assert_scenarios)
    }

    /// Source-resident previews declared in this file.
    pub fn previews(&self) -> &[PreviewDecl] {
        self.vnext().map_or(&[], |v| &v.previews)
    }

    /// Explicit `app Root uses [...]` header, when declared.
    pub fn app_decl(&self) -> Option<&AppDecl> {
        self.vnext().and_then(|v| v.app.as_ref())
    }

    /// Spans of dev-only typed holes (`?`) written in this file.
    pub fn typed_holes(&self) -> &[Span] {
        self.vnext().map_or(&[], |v| &v.holes)
    }

    /// Default expression for a component prop, when declared.
    pub fn prop_default(&self, component: &str, prop: &str) -> Option<&Expr> {
        self.vnext()?
            .prop_defaults
            .get(&(component.to_string(), prop.to_string()))
    }

    /// Build-time static `data` declarations in this file (`LLP 1234`).
    pub fn data_decls(&self) -> &[DataDecl] {
        self.vnext().map_or(&[], |v| &v.data_decls)
    }

    /// Evaluated static route page slugs for a route name (`LLP 1235`).
    pub fn route_static_pages(&self, route_name: &str) -> Option<&[String]> {
        self.vnext()?
            .route_static_pages
            .get(route_name)
            .map(Vec::as_slice)
    }
}
