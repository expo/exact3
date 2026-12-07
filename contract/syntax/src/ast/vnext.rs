//! Contract vNext AST metadata (LLP 1218.000).
//!
//! Stored optionally inside [`crate::NameSpans`] (`None` when untouched) so
//! apps that use none of these forms pay zero allocation overhead while
//! multi-file `use` merges carry declarations across files automatically.

use crate::ast::{Attr, Expr, Node, Param, TypeExpr};
use crate::Span;
use std::collections::{BTreeMap, BTreeSet};

/// Sentinel identifier emitted for a dev-only typed hole `?` (LLP 1218.000 D5).
/// Cannot be written as an authored identifier because it contains `?`.
pub const TYPED_HOLE_IDENT: &str = "?hole";

/// Sentinel tag emitted for a component-local named slot placeholder `@name`.
pub const SLOT_PLACEHOLDER_PREFIX: &str = "@slot:";

/// Sentinel tag emitted for a call-site `@section` child block.
pub const SECTION_TAG_PREFIX: &str = "@section:";

/// Sentinel attribute carrying a component-local `with style(...)` frame until
/// normalization propagates lexical defaults.
pub const WITH_STYLE_TAG: &str = "@with-style";

/// Sentinel attribute carrying `style=[...]` composed styles until normalization.
pub const STYLE_LIST_ATTR: &str = "@style-list";

/// Sentinel tag carrying an empty view branch (`empty`).
pub const EMPTY_NODE_TAG: &str = "@empty";

/// Top-level and component-level Contract vNext metadata carried beside a [`crate::File`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VNextSyntax {
    /// Default prop expressions keyed by `(component_name, prop_name)`.
    pub prop_defaults: BTreeMap<(String, String), Expr>,
    /// Props or injects declared with explicit zero-parameter `action()`.
    pub action_zero_arity: BTreeSet<(String, String)>,
    /// Shorthand string-vocabulary enums (`enum Sort = *"featured" | "price-asc"`).
    pub enum_vocabs: BTreeMap<String, EnumVocab>,
    /// Inline bounded scalar refinements (`number where lo..hi`, `string where !isEmpty`).
    pub refinements: Vec<ScalarRefinement>,
    /// Parameterized `style name(p: T)` declarations and inherited `style B = A with ...`.
    pub param_styles: BTreeMap<String, ParamStyleDecl>,
    /// Component-local pure `fragment` declarations keyed by `(component, fragment)`.
    pub fragments: BTreeMap<(String, String), FragmentDecl>,
    /// Named `@section` slots declared by custom components.
    pub named_slots: BTreeMap<String, Vec<String>>,
    /// Pure upward `chrome` declarations keyed by component name.
    pub chrome: BTreeMap<String, ChromeDecl>,
    /// Compile-time normalizing assertions (`assert lhs === rhs` / `assert expr`).
    pub asserts: Vec<AssertDecl>,
    /// Source-resident component preview declarations (`preview "Name" (...)`).
    pub previews: Vec<PreviewDecl>,
    /// Explicit root & capability header (`app Root uses [...]`).
    pub app: Option<AppDecl>,
    /// Spans of dev-only typed holes (`?`) written in the file.
    pub holes: Vec<Span>,
    /// Directional `out` pure observations keyed by component name.
    pub outputs: BTreeMap<String, Vec<OutDecl>>,
    /// `api` endpoint aliases `(api_name, endpoint_name) -> lowered_source_name`.
    pub api_aliases: BTreeMap<(String, String), String>,
    /// Declared `source` return shapes keyed by lowered source name (for `resource` shape inference).
    pub source_shapes: BTreeMap<String, TypeExpr>,
}

impl VNextSyntax {
    /// Merge another file's vNext metadata into this one.
    pub fn extend(&mut self, other: Self) {
        self.prop_defaults.extend(other.prop_defaults);
        self.action_zero_arity.extend(other.action_zero_arity);
        self.enum_vocabs.extend(other.enum_vocabs);
        self.refinements.extend(other.refinements);
        self.param_styles.extend(other.param_styles);
        self.fragments.extend(other.fragments);
        self.named_slots.extend(other.named_slots);
        self.chrome.extend(other.chrome);
        self.asserts.extend(other.asserts);
        self.previews.extend(other.previews);
        if self.app.is_none() {
            self.app = other.app;
        }
        self.holes.extend(other.holes);
        self.outputs.extend(other.outputs);
        self.api_aliases.extend(other.api_aliases);
        self.source_shapes.extend(other.source_shapes);
    }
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

/// Bounded scalar refinement attached to a shape field or parameter (`T where pred`).
#[derive(Debug, Clone, PartialEq)]
pub struct ScalarRefinement {
    /// Owning declaration name (shape, component, or fn).
    pub owner: String,
    /// Field or parameter name.
    pub field: String,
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
    /// Non-empty string (`!isEmpty`).
    NonEmpty,
}

/// Parameterized or inherited `style` declaration (`style chip(active: bool)` or `style B = A with ...`).
#[derive(Debug, Clone, PartialEq)]
pub struct ParamStyleDecl {
    /// Style name.
    pub name: String,
    /// Optional base style name for `with` inheritance.
    pub base: Option<String>,
    /// Optional typed parameters.
    pub params: Vec<Param>,
    /// Declared style rows (may hold dynamic expressions over `params`).
    pub attrs: Vec<Attr>,
    /// Optional `@media (prefers-reduced-motion: reduce)` rows.
    pub reduced_motion: Vec<Attr>,
    /// Declaration span.
    pub span: Span,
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

/// Directional pure output observation (`out name: T = expr`).
#[derive(Debug, Clone, PartialEq)]
pub struct OutDecl {
    /// Exported derive name.
    pub name: String,
    /// Declared type.
    pub ty: TypeExpr,
    /// Pure body expression.
    pub expr: Expr,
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

/// Top-level source-resident component preview (`preview "Name" (scheme="dark", ...)`).
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewDecl {
    /// Human-readable preview name.
    pub name: String,
    /// Preview environment options (`scheme`, `text-scale`, `width`, `height`, etc.).
    pub options: Vec<Attr>,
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
}
