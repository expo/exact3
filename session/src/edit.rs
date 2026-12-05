//! Checked source edits (LLP 1172.020 E3, LLP 1172.025 A2a).
use crate::authored::{test_ids, Sources};
use contract_syntax::{Attr, Expr, File, Node, Span, TypeExpr, VisitSpans};
use exact_session_host::selection::Place;
use exact_session_host::StyleChange;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    ops::Range,
    path::{Path, PathBuf},
};

/// Why an edit is refused, each as its own finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The property or value is outside the typed writer’s vocabulary.
    Type(String),
    /// The target is missing, ambiguous or uses an expression.
    Target(String),
    /// The edited app would not compile.
    Compile(String),
    /// The current spelling, or the insertion point when the property is absent.
    Expectation(String, exact_diag::Range),
}

impl Refusal {
    pub fn message(&self) -> &str {
        let (Refusal::Type(m)
        | Refusal::Target(m)
        | Refusal::Compile(m)
        | Refusal::Expectation(m, _)) = self;
        m
    }

    pub(crate) fn diagnostic(&self) -> exact_diag::Diagnostic {
        use exact_diag::{ids, Applicability, Diagnostic, Fix};
        let id = match self {
            Self::Target(_) => ids::SESSION_NO_TARGET,
            Self::Expectation(..) => ids::SESSION_EXPECTATION,
            _ => ids::SESSION_REFUSED,
        };
        let mut diagnostic = Diagnostic::new(id, self.message())
            .lost("Nothing ran.")
            .fix(Fix::command(
                format!("Read the rule for {}", id.name),
                Applicability::None,
                ["exact", "explain", id.name],
            ));
        if let Self::Expectation(_, range) = self {
            diagnostic.range = Some(range.clone());
        }
        diagnostic
    }
}

pub fn no_selection(reason: impl std::fmt::Display) -> exact_diag::Diagnostic {
    use exact_diag::{ids, Applicability, Diagnostic, Fix};
    Diagnostic::new(
        ids::SESSION_NO_SELECTION,
        format!("{reason}. Run exact select <host> <test id | node n | --point x,y> and retry."),
    )
    .lost("Nothing ran.")
    .fix(Fix::command(
        "Select a mounted node",
        Applicability::None,
        [
            "exact",
            "select",
            "<host>",
            "<test id | node n | --point x,y>",
        ],
    ))
}

pub(crate) fn held(
    answer: exact_session_host::selection::Selection,
) -> Result<exact_session_host::selection::Selected, &'static str> {
    use exact_session_host::selection::{Absence, Selection};
    match answer {
        Selection::Mounted(selected) => Ok(selected),
        Selection::Absent {
            reason: Absence::Unselected,
        } => Err("No node is selected"),
        _ => Err("The held selection no longer names a mounted node"),
    }
}

pub(crate) struct SelectedSite {
    pub place: Place,
    pub revision: String,
}

pub(crate) fn selected_site(
    app: &Path,
    selected: exact_session_host::selection::Selected,
    file: String,
    site: &exact_engine_api::Site,
    identity: Option<&exact_session_host::selection::Identity>,
) -> Result<(String, SelectedSite), exact_diag::Diagnostic> {
    let place = Place::at(file, site);
    if place != selected.place {
        return Err(no_selection("The selected declaration changed"));
    }
    let refused = |error| Refusal::Compile(error).diagnostic();
    let sources = Sources::read(app).map_err(refused)?;
    sources
        .verify(&selected.source_revision, &place.file)
        .map_err(refused)?;
    if let Some(identity) = identity {
        let expected = sources.resolve(identity).map_err(|stale| {
            refused(format!(
                "selection.stale: {} changed from {} to {}; select a mounted declaration",
                stale.file, stale.from_revision, stale.to_revision
            ))
        })?;
        if place != expected || selected.node.keys.as_ref() != Some(&identity.keys) {
            return Err(refused(
                "The host returned a node outside the held authored identity; reopen the host and select again".into(),
            ));
        }
    }
    let revision = sources
        .file_revision(&place.file)
        .ok_or_else(|| no_selection("The selected declaration has no source"))?;
    let label = selected.node.test_id.unwrap_or_else(|| {
        format!(
            "node {}",
            selected.node.node.expect("the selected node was verified")
        )
    });
    Ok((
        label,
        SelectedSite {
            place,
            revision: revision.into(),
        },
    ))
}

/// A checked edit of one source file: its text before and after, and the changed lines.
#[derive(Clone, Debug)]
pub struct Edit {
    pub path: PathBuf,
    pub before: String,
    pub after: String,
    pub diff: Vec<String>,
    pub at: Span,
    cut: Range<usize>,
    entry: PathBuf,
    overlays: Vec<(PathBuf, String)>,
}

pub(crate) struct StyleTarget<'a> {
    pub test_id: &'a str,
    pub place: Option<&'a Place>,
    pub expect: Option<&'a str>,
    pub revision: Option<&'a str>,
}

impl<'a> From<&'a str> for StyleTarget<'a> {
    fn from(test_id: &'a str) -> Self {
        Self {
            test_id,
            place: None,
            expect: None,
            revision: None,
        }
    }
}

fn literal(
    property: &str,
    rows: &[exact_style_api::StyleId],
    value: &str,
) -> Result<String, Refusal> {
    use exact_style_api::StyleCodec::*;
    if value.trim().eq_ignore_ascii_case("unset") {
        return Err(Refusal::Type(format!(
            "Use --remove to delete the authored `{property}` attribute."
        )));
    }
    let numeric = rows
        .iter()
        .all(|row| matches!(row.codec(), Dimension | F32));
    let text = rows.iter().all(|row| {
        matches!(
            row.codec(),
            Dimension | F32 | ColorValue | KeywordColor | Paint | BoxShadow | TextShadow
        ) && exact_style_api::css::takes_text(*row)
    });
    if numeric {
        if let Ok(n) = value.parse::<f64>() {
            if n.is_finite() {
                let unsigned = value.strip_prefix('-').unwrap_or(value);
                let spelled = contract_syntax::Lexer::tokenize(unsigned, 1).is_ok_and(|tokens| {
                    tokens.first().is_some_and(|token| {
                        matches!(token.kind, contract_syntax::TokenKind::Number(_))
                            && token.span.col == 1
                            && token.span.end_col as usize == unsigned.len() + 1
                    })
                });
                return Ok(if spelled {
                    value.to_owned()
                } else {
                    n.to_string()
                });
            }
        }
    }
    if text && !value.trim().is_empty() && !value.contains(['\n', '\r']) {
        if !style_text(value, rows) {
            return Err(Refusal::Type(format!(
                "`{property}` expects a literal of its schema type ({}). Give a CSS value of that type, or use set-token on its declaration.",
                contract_lower::vocab::codec(rows[0])
            )));
        }
        return Ok(serde_json::Value::String(value.to_owned()).to_string());
    }
    let fix = if numeric {
        "give a finite number, such as 16"
    } else {
        "edit the property in Contract or change its token with set-token"
    };
    Err(Refusal::Type(format!(
        "`{property}` cannot take `{value}` through this writer. {fix}."
    )))
}

pub(crate) fn valid_offer(property: &str, value: &StyleChange) -> bool {
    use contract_lower::tags::AttrTarget;
    let StyleChange::Set(value) = value else {
        return false;
    };
    match contract_lower::style_names::lookup(property) {
        Some(AttrTarget::Styles(rows)) => literal(property, rows, value).is_ok(),
        _ => false,
    }
}

fn style_text(text: &str, rows: &[exact_style_api::StyleId]) -> bool {
    use exact_style_api::{
        css::{roles, sides, StyleProps, StyleValue},
        StyleCodec,
    };
    if rows.iter().any(|row| {
        matches!(
            row.codec(),
            StyleCodec::ColorValue
                | StyleCodec::KeywordColor
                | StyleCodec::Paint
                | StyleCodec::BoxShadow
                | StyleCodec::TextShadow
        )
    }) && (roles::role(text).is_some()
        || text
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ','))
            .any(|word| roles::role(word).is_some()))
    {
        return false;
    }
    let mut style = StyleProps::default();
    let check = |value: &str| {
        let value = StyleValue::Text(value.into());
        rows.iter()
            .all(|&row| value.unsets(row) || style.set_dynamic(row, &value).is_ok())
    };
    let mut check = check;
    check(text) || (rows.len() > 1 && sides::values(text).into_iter().all(check))
}

/// Replay an already admitted edit against its recorded preimage.
pub fn apply<'a>(
    text: &str,
    test_id: &str,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
) -> Result<(String, Vec<String>), Refusal> {
    let file = parse(text)?;
    let mut targets = Targets::default();
    targets.read(Path::new("app.contract"), &file, test_id);
    // The recorded edit already passed source-graph and compiler admission.
    targets.computed.clear();
    let target = targets.only(test_id)?;
    apply_to(
        text,
        file,
        target.head,
        test_id,
        property,
        value.into(),
        None,
        None,
    )
    .map(|(after, diff, _, _)| (after, diff))
}

fn parse(text: &str) -> Result<File, Refusal> {
    contract_syntax::parse(text)
        .map_err(|e| Refusal::Compile(format!("the source does not parse: {}", e.message)))
}

fn nodes(file: &File) -> impl Iterator<Item = &Node> {
    file.components
        .iter()
        .chain(&file.members)
        .flat_map(|component| Node::walk(&component.view))
}

struct Target {
    path: PathBuf,
    head: Span,
    at: Span,
}

#[derive(Default)]
struct Targets {
    literal: Vec<Target>,
    computed: Vec<Target>,
}

impl Targets {
    fn read(&mut self, path: &Path, file: &File, id: &str) {
        for (span, attr) in test_ids(file) {
            let target = || Target {
                path: path.into(),
                head: span,
                at: attr.span,
            };
            match &attr.value {
                Expr::Str(value, _) if value == id => self.literal.push(target()),
                Expr::Str(..) => {}
                value if may_name(value, id) => self.computed.push(target()),
                _ => {}
            }
        }
    }

    fn only(self, id: &str) -> Result<Target, Refusal> {
        let locations = |sites: &[Target]| {
            sites
                .iter()
                .map(|site| format!("{}:{}", site.path.display(), site.at))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match (self.literal.len(), self.computed.is_empty()) {
            (1, true) => Ok(self.literal.into_iter().next().unwrap()),
            (2.., _) => Err(Refusal::Target(format!(
                "testId {id:?} is ambiguous at {}. Use a literal written by one element, or select the node and omit the target.",
                locations(&self.literal)
            ))),
            (_, false) => Err(Refusal::Target(format!(
                "testId {id:?} cannot be resolved: the testId at {} is not literal. Use a literal written by one element, or select the node and omit the target.",
                locations(&self.computed)
            ))),
            (0, true) => Err(Refusal::Target(format!(
                "no element of the app's source writes testId {id:?}; give a literal test id, or select the node and omit the target"
            ))),
        }
    }
}

fn may_name(value: &Expr, id: &str) -> bool {
    use contract_syntax::TemplatePart::Text;
    match value {
        Expr::Str(value, _) => value == id,
        Expr::Template(parts, _) => {
            !matches!(parts.first(), Some(Text(prefix)) if !id.starts_with(prefix))
                && !matches!(parts.last(), Some(Text(suffix)) if !id.ends_with(suffix))
        }
        Expr::Ternary(_, yes, no, _) => may_name(yes, id) || may_name(no, id),
        _ => true,
    }
}

type SourceFiles<'a> = BTreeMap<PathBuf, (&'a str, File)>;

struct Compiled<'a> {
    plan: &'a exact_plan::Plan,
    map: &'a contract::SourceMap,
}

impl Compiled<'_> {
    fn nodes_at<'a>(
        &'a self,
        path: &'a Path,
        head: Span,
    ) -> impl Iterator<Item = (usize, exact_plan::NodesRow)> + 'a {
        self.plan
            .nodes
            .iter()
            .enumerate()
            .filter(move |(index, _)| {
                self.map.node(*index).is_some_and(|(file, (span, _))| {
                    file == path && (span.line, span.col) == (head.line, head.col)
                })
            })
    }

    fn excludes_id(&self, path: &Path, head: Span, id: &str, slots: &IdSlots) -> bool {
        use exact_plan::BindingKind;
        let mut nodes = self.nodes_at(path, head).peekable();
        nodes.peek().is_some()
            && nodes.all(|(_, node)| {
                node.bindings
                    .iter()
                    .map(|row| self.plan.binding(row))
                    .any(|row| {
                        row.kind == BindingKind::Prop
                            && row.id == exact_scene_schema::PropId::TestId as u16
                            && self.id_excludes(row.expr, id, slots)
                    })
            })
    }

    fn instructions(
        &self,
        expr: exact_plan::Code,
    ) -> impl Iterator<
        Item = Result<
            exact_engine_api::host_seams::vm::Instruction,
            exact_engine_api::host_seams::vm::Trap,
        >,
    > + '_ {
        exact_engine_api::host_seams::vm::instructions(self.plan.read_code(self.plan.code(expr)).0)
    }

    fn value_instruction(
        &self,
        expr: exact_plan::Code,
    ) -> Option<exact_engine_api::host_seams::vm::Instruction> {
        let mut ops = self.instructions(expr);
        match (ops.next(), ops.next(), ops.next()) {
            (Some(Ok(value)), Some(Ok(end)), None) if end.op == exact_plan::Opcode::Return => {
                Some(value)
            }
            _ => None,
        }
    }

    fn id_excludes(&self, expr: exact_plan::Code, id: &str, slots: &IdSlots) -> bool {
        use exact_plan::{Opcode, StrId};
        if let Some(value) = self.value_instruction(expr) {
            return match value.op {
                Opcode::Str => self.plan.str(StrId(value.args[0] as u32)) != id,
                Opcode::LoadSlot => slots
                    .0
                    .get(&(value.args[0] as u32))
                    .is_some_and(|texts| !texts.iter().any(|text| text == id)),
                _ => false,
            };
        }
        self.constant_id(expr)
            .is_some_and(|value| value.text() != id)
    }

    fn constant_id(&self, expr: exact_plan::Code) -> Option<exact_plan::Value> {
        use exact_engine_api::host_seams::vm::{self, Env};
        use exact_plan::Opcode;
        if !self.instructions(expr).all(|result| {
            result.is_ok_and(|op| matches!(op.op, Opcode::Str | Opcode::Concat | Opcode::Return))
        }) {
            return None;
        }
        let env = Env {
            demand: None,
            plan: self.plan,
            strings: &vm::intern(self.plan),
            router: None,
            format: None,
            geometry: None,
            slots: &[],
            derives: &[],
            resources: [].as_slice().into(),
            params: &[],
            frames: &[],
            now_ms: 0.0,
            pending_resources: [].as_slice().into(),
            current_resources: [].as_slice().into(),
            failed_resources: [].as_slice().into(),
            failed_why: [].as_slice().into(),
            pending_mutations: &[],
            failed_mutations: &[],
            store_dependent_derives: &[],
            store_dependent_resources: [].as_slice().into(),
        };
        let code = self.plan.read_code(self.plan.code(expr)).0;
        let value = vm::eval(code, &env, &[]).ok()?.value;
        value.is_str().then_some(value)
    }

    fn literal(
        &self,
        path: &Path,
        head: Span,
        attr: &Attr,
        rows: &[exact_style_api::StyleId],
    ) -> bool {
        use exact_plan::{BindingKind, Opcode, StrId};
        let Ok(origins) =
            serde_json::from_str::<serde_json::Value>(&self.map.json(&self.plan.encode()))
        else {
            return false;
        };
        let mut found = false;
        for (index, node) in self.nodes_at(path, head) {
            let mut written = false;
            for binding in node.bindings.iter().map(|id| self.plan.binding(id)) {
                if binding.kind != BindingKind::Style || !binding.written {
                    continue;
                }
                let Some(row) = exact_style_api::StyleId::from_bit(binding.id.into()) else {
                    continue;
                };
                if !rows.contains(&row) {
                    continue;
                }
                let authored_here = origins["nodes"][index]["bindings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|origin| {
                        origin["row"] == row.name()
                            && origin["attr"] == attr.name
                            && origin["at"]["line"] == attr.span.line
                            && origin["at"]["col"] == attr.span.col
                    });
                if !authored_here {
                    return false;
                }
                written = true;
                let Some(value) = self.value_instruction(binding.expr) else {
                    return false;
                };
                match value.op {
                    Opcode::Number => {}
                    Opcode::Str => {
                        let text = self.plan.str(StrId(value.args[0] as u32));
                        if self.reads_style_name(text, row) {
                            return false;
                        }
                    }
                    _ => return false,
                }
            }
            if !written {
                return false;
            }
            found = true;
        }
        // An omitted or uninstantiated binding has no lowered literal to edit.
        found && matches!(attr.value, Expr::Str(..) | Expr::Number(..))
    }

    fn reads_style_name(&self, text: &str, row: exact_style_api::StyleId) -> bool {
        use exact_style_api::css::{roles, scale, theme};
        let colors = theme::admits(theme::Kind::Color, row);
        let mentions = |name: &str| contract::forma_uses::names(text, name);
        self.plan.theme.iter().any(|token| {
            theme::Kind::of(token.kind).is_some_and(|kind| theme::admits(kind, row))
                && (mentions(self.plan.str(token.name))
                    || (self.plan.str(token.role) != "" && mentions(self.plan.str(token.role))))
        }) || ((theme::admits(theme::Kind::Length, row)
            || matches!(
                row.codec(),
                exact_style_api::StyleCodec::BoxShadow | exact_style_api::StyleCodec::TextShadow
            ))
            && !scale::named_in(text).is_empty())
            || (colors
                && (roles::role(text).is_some()
                    || text
                        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ','))
                        .any(|word| roles::role(word).is_some())))
    }
}

/// The compiler identifies which state is read and which slots actions write.
/// The declared enum survives in the source mapped to that slot.
struct IdSlots(BTreeMap<u32, Vec<String>>);

impl IdSlots {
    fn new(compiled: &Compiled<'_>, files: &SourceFiles<'_>) -> Self {
        let writes: BTreeSet<_> = compiled
            .plan
            .writes
            .iter()
            .map(|write| write.slot)
            .collect();
        let mut domains = BTreeMap::new();
        for (i, slot) in compiled.plan.slots.iter().enumerate() {
            if slot.late || slot.persist {
                continue;
            }
            let Some((path, at)) = compiled.map.declared(compiled.plan.str(slot.name)) else {
                continue;
            };
            let Some((_, source)) = files.get(path) else {
                continue;
            };
            let state = source
                .components
                .iter()
                .chain(&source.members)
                .flat_map(|component| &component.states)
                .find(|state| (state.span.line, state.span.col) == (at.line, at.col));
            let domain = match state.map(|state| &state.expr) {
                Some(Expr::Typed(_, TypeExpr::Enum(values, _), _)) => values.clone(),
                Some(_) if !writes.contains(&exact_plan::SlotsId(i as u32)) => {
                    let Some(value) = compiled
                        .value_instruction(slot.init)
                        .filter(|value| value.op == exact_plan::Opcode::Str)
                    else {
                        continue;
                    };
                    vec![compiled
                        .plan
                        .str(exact_plan::StrId(value.args[0] as u32))
                        .to_owned()]
                }
                _ => continue,
            };
            domains.insert(i as u32, domain);
        }
        Self(domains)
    }
}

fn apply_to(
    text: &str,
    mut file: File,
    head: Span,
    test_id: &str,
    property: &str,
    change: StyleChange<&str>,
    compiled: Option<(&Compiled<'_>, &Path)>,
    expectation: Option<(&str, &str)>,
) -> Result<(String, Vec<String>, Span, Range<usize>), Refusal> {
    use contract_lower::tags::AttrTarget;
    let Some(AttrTarget::Styles(rows)) = contract_lower::style_names::lookup(property) else {
        return Err(Refusal::Type(format!(
            "`{property}` is no style property an element authors; set one such as `gap`"
        )));
    };
    let literal = match change {
        StyleChange::Set(value) => Some(literal(property, rows, value)?),
        StyleChange::Remove => None,
    };
    let Some(Node::Element { attrs, .. }) = nodes(&file).find(|node| node.span() == head) else {
        return Err(Refusal::Target(format!(
            "testId {test_id:?} has no element at {head}"
        )));
    };
    let attr = attrs
        .iter()
        .find(|attr| attr.name == property && attr.written);
    let (at, cut, replacement) = match (attr, literal.as_deref()) {
        (Some(attr), literal) => {
            let end = file
                .names
                .extents
                .get(&attr.span)
                .copied()
                .unwrap_or_else(|| attr.value.span());
            if !matches!(attr.value, Expr::Str(..) | Expr::Number(..))
                || compiled
                    .is_some_and(|(compiled, path)| !compiled.literal(path, head, attr, rows))
            {
                let from = offset(text, Span::point(attr.span.line, attr.span.end_col));
                let to = offset(text, Span::point(end.line, end.end_col));
                let binding = text[from..to].trim_start().trim_start_matches('=').trim();
                return Err(Refusal::Target(format!(
                    "`{test_id}` binds `{property}` to {binding}. Edit its source expression or use set-token on its declaration."
                )));
            }

            if let Some((file, expected)) = expectation {
                let start = attr.value.span();
                let spelling = byte_range(text, start, start);
                if text[spelling.clone()] != *expected {
                    return Err(expectation_refusal(file, text, spelling));
                }
            }
            if let Some(value) = literal {
                let at = attr.value.span();
                if end.line != at.line {
                    return Err(Refusal::Target(format!(
                        "`{test_id}` writes `{property}` across lines. Edit its literal in Contract."
                    )));
                }
                (at, byte_range(text, at, at), value.to_owned())
            } else {
                let cut = removal_range(text, byte_range(text, attr.span, end));
                (attr.span, cut, String::new())
            }
        }
        (None, Some(value)) => {
            let last = attrs
                .iter()
                .filter(|a| a.written && a.span != head && !a.name.starts_with(':'))
                .map(|a| file.names.extents.get(&a.span).unwrap_or(&a.span))
                .map(|end| end.line)
                .max()
                .unwrap_or(head.line);
            let at = header_end(text, head, last).ok_or_else(|| {
                Refusal::Target(format!(
                    "Cannot append `{property}` to `{test_id}`'s header. Add it in Contract."
                ))
            })?;
            let cut = byte_range(text, at, at);
            if let Some((file, expected)) = expectation {
                if !expected.is_empty() {
                    return Err(expectation_refusal(file, text, cut));
                }
            }
            (at, cut, format!(" {property}={value}"))
        }
        (None, None) => {
            return Err(Refusal::Target(format!(
                "`{test_id}` does not author `{property}`. Inspect its style origin or remove a property it writes."
            )));
        }
    };

    let after = format!("{}{replacement}{}", &text[..cut.start], &text[cut.end..]);
    if !proves_edit(
        text,
        &after,
        &cut,
        &mut file,
        head,
        property,
        literal.as_deref(),
    ) {
        return Err(Refusal::Target(format!(
            "Cannot prove this edit changes only `{property}` on testId {test_id:?}. Edit its declaration in Contract."
        )));
    }
    let diff = changed_lines(text, cut.clone(), &replacement);
    Ok((after, diff, at, cut))
}

fn expectation_refusal(file: &str, text: &str, bytes: Range<usize>) -> Refusal {
    let range = exact_diag::Range::in_text(file, text, bytes.start, bytes.end);
    Refusal::Expectation(
        format!(
            "The present spelling is {:?} at {file}:{}..{}. Check the source and retry with its present spelling.",
            &text[bytes], range.start, range.end
        ),
        range,
    )
}

fn offset(text: &str, at: Span) -> usize {
    text.split_inclusive('\n')
        .take(at.line as usize - 1)
        .map(str::len)
        .sum::<usize>()
        + at.col as usize
        - 1
}

fn byte_range(text: &str, begin: Span, end: Span) -> Range<usize> {
    offset(text, begin)..offset(text, Span::point(end.line, end.end_col))
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |before| before + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |after| at + after)
}

fn removal_range(text: &str, attribute: Range<usize>) -> Range<usize> {
    let first = line_start(text, attribute.start);
    let last = line_end(text, attribute.end);
    let leading = &text[first..attribute.start];
    let trailing = &text[attribute.end..last];
    if leading.trim().is_empty() {
        if trailing.trim().is_empty() {
            return first..(last + usize::from(last < text.len()));
        }
        let skip = trailing.len() - trailing.trim_start_matches([' ', '\t']).len();
        return attribute.start..attribute.end + skip;
    }
    first + leading.trim_end_matches([' ', '\t']).len()..attribute.end
}

pub(crate) fn changed_lines(text: &str, cut: Range<usize>, replacement: &str) -> Vec<String> {
    let first = line_start(text, cut.start);
    let last = if text[..cut.end].ends_with('\n') {
        cut.end
    } else {
        line_end(text, cut.end)
    };
    let after = format!(
        "{}{replacement}{}",
        &text[first..cut.start],
        &text[cut.end..last]
    );
    text[first..last]
        .split_terminator('\n')
        .map(|line| format!("-{line}"))
        .chain(after.split_terminator('\n').map(|line| format!("+{line}")))
        .collect()
}

fn header_end(text: &str, head: Span, last_line: u32) -> Option<contract_syntax::Span> {
    use contract_syntax::{Lexer, Span, TokenKind};
    let tokens = Lexer::tokenize(text, 1).ok()?;
    let mut end = head;
    for token in tokens.iter().skip_while(|token| token.span < head) {
        match token.kind {
            TokenKind::Newline if end.line >= last_line => {
                return Some(Span::point(end.line, end.end_col));
            }
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof => {}
            _ => end = token.span,
        }
    }
    None
}

fn element_attrs(nodes: &mut [Node], head: Span) -> Option<&mut Vec<Attr>> {
    for node in nodes {
        if node.span() == head {
            return match node {
                Node::Element { attrs, .. } => Some(attrs),
                _ => None,
            };
        }
        for (children, _) in node.scoped_child_lists_mut() {
            if let Some(attrs) = element_attrs(children, head) {
                return Some(attrs);
            }
        }
    }
    None
}

fn proves_edit(
    original: &str,
    candidate: &str,
    cut: &Range<usize>,
    file: &mut File,
    head: Span,
    property: &str,
    literal: Option<&str>,
) -> bool {
    candidate
        .strip_prefix(&original[..cut.start])
        .and_then(|rest| rest.strip_suffix(&original[cut.end..]))
        .is_some()
        && same_except_property(file, candidate, head, property, literal)
}

/// Compare the parsed files after removing the intended property from the intended element.
fn same_except_property(
    before: &mut File,
    text: &str,
    head: Span,
    property: &str,
    literal: Option<&str>,
) -> bool {
    fn remove(file: &mut File, head: Span, property: &str) -> Option<Span> {
        let attrs = file
            .components
            .iter_mut()
            .chain(&mut file.members)
            .find_map(|component| element_attrs(&mut component.view, head))?;
        let index = attrs
            .iter()
            .position(|attr| attr.written && attr.name == property)?;
        Some(attrs.remove(index).value.span())
    }

    let Ok(mut after) = contract_syntax::parse(text) else {
        return false;
    };
    match (literal, remove(&mut after, head, property)) {
        (None, None) => {}
        (Some(value), Some(span)) if text.get(byte_range(text, span, span)) == Some(value) => {}
        _ => return false,
    }
    if remove(before, head, property).is_none() && literal.is_none() {
        return false;
    }
    for file in [&mut *before, &mut after] {
        file.names = Default::default();
        file.visit_spans(&mut |span| *span = Span::default());
    }
    *before == after
}

/// Check an entry-file edit for a replay carrier.
pub fn check<'a>(
    app: &Path,
    test_id: &str,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
) -> Result<Edit, Refusal> {
    check_target(app, test_id.into(), property, value, None)
}

/// Check the sources an edit's private compiler actually reads.
pub fn check_in_capture<'a>(
    app: &Path,
    host: &str,
    test_id: &str,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
) -> Result<Edit, Refusal> {
    check_target(app, test_id.into(), property, value, Some(host))
}

pub(crate) fn check_target<'a>(
    app: &Path,
    target: StyleTarget<'_>,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
    host: Option<&str>,
) -> Result<Edit, Refusal> {
    let edit = locate_in_with(app, target, property, value, &[], host)?;
    edit.entry_only()?;
    compile(&edit, false, |entry, texts| {
        contract::with_contract_texts(texts, || contract::compile_path(entry))
    })
    .map_err(|error| compile_refusal(error, app, host))?;
    Ok(edit)
}

pub(crate) fn locate<'a>(
    app: &Path,
    target: StyleTarget<'_>,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
    in_place: bool,
) -> Result<Edit, Refusal> {
    let timing = in_place
        .then(exact_session_host::edit_timing::start)
        .flatten();
    let edit = locate_in_with(app, target, property, value, &[], None)?;
    if timing.is_some() {
        exact_session_host::edit_timing::finish(
            timing,
            "locate source literal",
            serde_json::json!({"source_bytes":edit.after.len()}),
        );
    }
    Ok(edit)
}

/// Resolve one authored element in the same graph the compiler loads.
pub fn locate_in<'a>(
    app: &Path,
    test_id: &str,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
    overlays: &[(PathBuf, String)],
) -> Result<Edit, Refusal> {
    locate_in_with(app, test_id.into(), property, value, overlays, None)
}

/// Locate a style target in a host's private source directory.
pub fn locate_in_capture<'a>(
    app: &Path,
    host: &str,
    test_id: &str,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
    overlays: &[(PathBuf, String)],
) -> Result<Edit, Refusal> {
    locate_in_with(app, test_id.into(), property, value, overlays, Some(host))
}

/// Replay a style edit at the declaration already admitted by the session.
pub fn locate_at<'a>(
    app: &Path,
    place: &Place,
    test_id: &str,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
    overlays: &[(PathBuf, String)],
) -> Result<Edit, Refusal> {
    let target = StyleTarget {
        test_id,
        place: Some(place),
        expect: None,
        revision: None,
    };
    locate_in_with(app, target, property, value, overlays, None)
}

fn locate_in_with<'a>(
    app: &Path,
    selection: StyleTarget<'_>,
    property: &str,
    value: impl Into<StyleChange<&'a str>>,
    overlays: &[(PathBuf, String)],
    host: Option<&str>,
) -> Result<Edit, Refusal> {
    let StyleTarget {
        test_id,
        place,
        expect,
        revision,
    } = selection;
    let app = app
        .canonicalize()
        .map_err(|e| Refusal::Compile(format!("{}: {e}", app.display())))?;
    let entry = app.join("app.contract");
    let overlays = overlays
        .iter()
        .map(|(path, text)| {
            (
                path.canonicalize().unwrap_or_else(|_| path.clone()),
                text.clone(),
            )
        })
        .collect::<Vec<_>>();
    let compile_error = |error| compile_refusal(error, &app, host);
    let graph = Sources::read_contracts(&app, &overlays, |error| {
        compile_error(error).message().to_owned()
    })
    .map_err(Refusal::Compile)?;
    if let Some((place, revision)) = place.zip(revision) {
        if graph.file_revision(&place.file) != Some(revision) {
            return Err(Refusal::Compile(format!(
                "{} changed since the selection was read; reopen the page before editing.",
                place.file
            )));
        }
    }
    let mut files = SourceFiles::new();
    let mut targets = Targets::default();
    let mut selected = None;
    for (name, path, before) in graph.contracts() {
        let display = path.strip_prefix(&app).unwrap_or(path);
        let before = before
            .ok_or_else(|| Refusal::Compile(format!("{} is not UTF-8", display.display())))?;
        let file = parse(before)
            .map_err(|e| Refusal::Compile(format!("{}: {}", display.display(), e.message())))?;
        if let Some(place) = place {
            if place.file == name {
                selected = declaration_at(before, &file, place).map(|head| (path.to_owned(), head));
            }
        } else {
            targets.read(display, &file, test_id);
        }
        files.insert(path.to_owned(), (before, file));
    }
    let compile_before = || {
        let texts = files
            .iter()
            .map(|(path, (text, _))| (path.clone(), text.to_string()))
            .collect();
        contract::with_contract_texts(texts, || contract::compile_path_mapped(&entry))
            .map_err(compile_error)
    };
    let mut before_build = None;
    if !targets.computed.is_empty() && targets.literal.len() <= 1 {
        before_build = Some(compile_before()?);
        let (plan, map) = before_build.as_ref().unwrap();
        let compiled = Compiled { plan, map };
        let slots = IdSlots::new(&compiled, &files);
        targets.computed.retain(|target| {
            !compiled.excludes_id(&app.join(&target.path), target.head, test_id, &slots)
        });
    }
    let (path, head) = if let Some(place) = place {
        selected.ok_or_else(|| {
            Refusal::Target(format!(
            "The selected range {}:{}..{} has no authored element. Select the mounted node again.",
            place.file, place.start, place.end
        ))
        })?
    } else {
        let target = targets.only(test_id)?;
        (app.join(target.path), target.head)
    };
    if !path.starts_with(&app) {
        return Err(Refusal::Target(format!(
            "testId {test_id:?} is declared outside this app at {}:{head}. Edit it in its owning app.",
            path.display()
        )));
    }
    let (_, file) = files.get(&path).expect("located source is in the graph");
    if before_build.is_none()
        && nodes(file).any(|node| {
            matches!(node, Node::Element { attrs, span, .. } if *span == head
            && attrs.iter().any(|attr| attr.written && attr.name == property))
        })
    {
        before_build = Some(compile_before()?);
    }
    let compiled = before_build
        .as_ref()
        .map(|(plan, map)| Compiled { plan, map });
    let (before, file) = files.remove(&path).expect("located source is in the graph");
    let file_name = path
        .strip_prefix(&app)
        .expect("an edit stays in the app")
        .to_string_lossy();
    let (after, diff, at, cut) = apply_to(
        before,
        file,
        head,
        test_id,
        property,
        value.into(),
        compiled.as_ref().map(|compiled| (compiled, path.as_path())),
        expect.map(|spelling| (file_name.as_ref(), spelling)),
    )?;
    Ok(Edit {
        path,
        before: before.to_owned(),
        after,
        diff,
        at,
        cut,
        entry,
        overlays,
    })
}

fn declaration_at(text: &str, file: &File, place: &Place) -> Option<Span> {
    let start = place.start as usize;
    let prefix = text.get(..start)?;
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let col = start - line_start(text, start) + 1;
    nodes(file).find_map(|node| {
        let span = node.span();
        (matches!(node, Node::Element { .. })
            && span.line as usize == line
            && span.col as usize == col)
            .then_some(span)
    })
}

pub(crate) fn replay_at(
    text: &str,
    place: &Place,
    test_id: &str,
    property: &str,
    value: &StyleChange,
) -> Result<String, Refusal> {
    let file = parse(text)?;
    let head = declaration_at(text, &file, place).ok_or_else(|| {
        Refusal::Target(
            "The recorded declaration moved before replay. Reopen on the recorded source.".into(),
        )
    })?;
    apply_to(
        text,
        file,
        head,
        test_id,
        property,
        value.into(),
        None,
        None,
    )
    .map(|(after, _, _, _)| after)
}

impl Edit {
    pub(crate) fn relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        path.strip_prefix(self.entry.parent().unwrap()).ok()
    }

    pub(crate) fn place(&self) -> crate::api::EditPlace {
        let file = self.relative(&self.path).expect("an edit stays in the app");
        crate::api::EditPlace {
            file: file.to_string_lossy().into_owned(),
            start: self.cut.start,
            end: self.cut.end,
            was: self.before[self.cut.clone()].into(),
        }
    }

    /// Require the entry file on hosts whose replay stores a single source preimage.
    pub fn entry_only(&self) -> Result<(), Refusal> {
        if self.path == self.entry {
            Ok(())
        } else {
            Err(Refusal::Target(format!(
                "The source target is stale. The declaration is in {}. This host replays edits to app.contract. Edit the named file in Contract and reopen.",
                self.relative(&self.path).expect("an edit stays in the app").display()
            )))
        }
    }
}

fn compile<T>(
    edit: &Edit,
    mapped: bool,
    compiler: impl FnOnce(&Path, Vec<(PathBuf, String)>) -> Result<T, contract::CompileError>,
) -> Result<T, contract::CompileError> {
    let timing = exact_session_host::edit_timing::start();
    let mut texts = edit.overlays.clone();
    texts.retain(|(path, _)| *path != edit.path);
    texts.push((edit.path.clone(), edit.after.clone()));
    let compiled = compiler(&edit.entry, texts);
    if timing.is_some() {
        exact_session_host::edit_timing::finish(
            timing,
            if mapped {
                "compile source"
            } else {
                "compile edit preflight"
            },
            serde_json::json!({"accepted":compiled.is_ok(),"source_bytes":edit.after.len()}),
        );
    }
    compiled
}

/// Compile the candidate at the app's original entry, with the selected file overlaid.
pub fn mapped(edit: &Edit) -> Result<exact_session_host::CompiledStyle, contract::CompileError> {
    compile(edit, true, |entry, texts| {
        mapped_source(entry, edit.path.clone(), texts)
    })
}

/// Compile mapped source against the publication's held source overlays.
pub fn mapped_source(
    entry: &Path,
    path: PathBuf,
    texts: Vec<(PathBuf, String)>,
) -> Result<exact_session_host::CompiledStyle, contract::CompileError> {
    let plan = contract::with_contract_texts(texts, || {
        contract::compile_path_mapped_with_omissions(entry, true)
    })?;
    Ok(exact_session_host::CompiledStyle { path, plan })
}

/// The authored value addressed by a token edit in the restored design.
pub fn restored_token_value(design: &str, name: &str) -> Option<String> {
    let names = exact_forma::EditNames::parse(design, &contract_lower::forma_vocab()).ok()?;
    let declaration = names.resolve(name).ok()?;
    let parsed = exact_forma::parse(design).ok()?;
    if declaration.is_dial() {
        parsed
            .dials
            .into_iter()
            .find(|dial| dial.name == declaration.name)
            .map(|dial| dial.value.value)
    } else {
        parsed
            .tokens
            .into_iter()
            .find(|token| token.name == declaration.name)
            .map(|token| token.value.value)
    }
}

/// Keep the compiler's repair. Only an unreadable input in a private copy
/// gets the carrier's recovery instruction.
pub fn compile_refusal(error: contract::CompileError, app: &Path, host: Option<&str>) -> Refusal {
    let message = &error.message;
    let input = match error.id.as_str() {
        "contract-use-unreadable" | "contract-unreadable" => {
            // An import has its range at the `use`; the read diagnostic names the target.
            let (prefix, reason) = message.rsplit_once(": ").unwrap_or(("", message));
            let path = prefix
                .rsplit_once(": /")
                .map_or(prefix, |(_, path)| &prefix[prefix.len() - path.len() - 1..]);
            let path = Path::new(path);
            if path.is_absolute() {
                Some((path, reason))
            } else {
                error.file.as_deref().map(|path| (path, message.as_str()))
            }
        }
        "forma-unreadable" => error.file.as_deref().map(|path| {
            let reason = message
                .rsplit_once("`: ")
                .map_or("cannot read the design", |(_, why)| why);
            (path, reason)
        }),
        "lower-font-unreadable" => message.split_once('`').and_then(|(_, quoted)| {
            let (path, reason) = quoted.split_once('`')?;
            Some((
                Path::new(path),
                reason
                    .trim_start()
                    .strip_prefix("is unreadable: ")
                    .unwrap_or("cannot read the font"),
            ))
        }),
        _ => None,
    };
    if let Some((path, reason)) = input {
        return input_refusal(app, host, path, reason);
    }
    // Value and type ids also cover companion rules and compiler-supplied
    // repairs. The diagnostic has no structured property or repair field.
    Refusal::Compile(format!("the edited app does not compile: {message}"))
}

/// Name the input whose actual read failed, including reads needed to prepare an edit.
pub fn input_refusal(app: &Path, host: Option<&str>, path: &Path, reason: &str) -> Refusal {
    let root = app.canonicalize().unwrap_or_else(|_| app.to_owned());
    let relative = if path.is_absolute() {
        path.strip_prefix(app)
            .or_else(|_| path.strip_prefix(&root))
            .ok()
    } else {
        Some(path)
    };
    if let (Some(host), Some(relative)) = (host, relative) {
        let relative = if relative.as_os_str().is_empty() {
            Path::new(".")
        } else {
            relative
        };
        return Refusal::Compile(format!(
            "captured compiler input {}: {reason}; restore it or close and reopen the {host} host",
            relative.display()
        ));
    }
    let outside;
    let relative = match relative {
        Some(relative) => relative,
        None => {
            let shared = root
                .components()
                .zip(path.components())
                .take_while(|(from, to)| from == to)
                .count();
            outside = root
                .components()
                .skip(shared)
                .map(|_| "..")
                .collect::<PathBuf>()
                .join(path.components().skip(shared).collect::<PathBuf>());
            &outside
        }
    };
    Refusal::Compile(format!(
        "the edited app does not compile: {}: {reason}. Restore the named source file or make it readable.",
        relative.display()
    ))
}

/// Publish the checked bytes atomically. One writer can stage beside a source at a time.
pub(crate) fn commit(edit: &Edit) -> Result<(), String> {
    stage(edit)?.commit().map_err(Into::into)
}

#[derive(Debug)]
pub(crate) enum WriteError {
    Moved(String),
    Failed(String),
}

impl From<WriteError> for String {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::Moved(message) | WriteError::Failed(message) => message,
        }
    }
}

pub(crate) struct Staged {
    path: PathBuf,
    before: String,
    temporary: PathBuf,
    committed: bool,
    claim: Option<exact_session_host::lease::Claim>,
}

impl Staged {
    pub fn commit(mut self) -> Result<(), WriteError> {
        self.check_preimage()?;
        fs::rename(&self.temporary, &self.path)
            .map_err(|error| WriteError::Failed(file_error(&self.path, error)))?;
        self.committed = true;
        drop(self.claim.take());
        Ok(())
    }

    fn check_preimage(&self) -> Result<(), WriteError> {
        let bytes = fs::read(&self.path).map_err(|error| source_write_error(&self.path, error))?;
        if bytes != self.before.as_bytes() {
            return Err(WriteError::Moved(file_error(
                &self.path,
                io::Error::other("the source changed since this edit was checked"),
            )));
        }
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}

pub(crate) fn stage(edit: &Edit) -> Result<Staged, String> {
    stage_text(&edit.path, &edit.before, &edit.after)
}

pub(crate) fn stage_text(path: &Path, before: &str, after: &str) -> Result<Staged, String> {
    let session = format!("writer-{}", std::process::id());
    let holder = exact_session_host::lease::Holder::current(&session, path)?;
    stage_text_for(path, before, after, holder).map_err(Into::into)
}

pub(crate) fn stage_text_for(
    path: &Path,
    before: &str,
    after: &str,
    holder: exact_session_host::lease::Holder,
) -> Result<Staged, WriteError> {
    let failed = |error| WriteError::Failed(file_error(path, error));
    let source_error = |error| source_write_error(path, error);
    let metadata = fs::symlink_metadata(path).map_err(source_error)?;
    if !metadata.is_file() {
        return Err(failed(io::Error::other(
            "the source must be a regular file",
        )));
    }
    OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(source_error)?;
    let temporary = path.with_added_extension("edit");
    let canonical = path.canonicalize().map_err(source_error)?;
    let registry = exact_session_host::lease::Registry::machine().map_err(WriteError::Failed)?;
    let claim = registry
        .claim(&format!("edit:{}", canonical.display()), holder, None)
        .map_err(WriteError::Failed)?;
    match fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(WriteError::Failed(file_error(&temporary, error))),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(failed)?;
    let staged = Staged {
        path: path.into(),
        before: before.into(),
        temporary,
        committed: false,
        claim: Some(claim),
    };
    file.set_permissions(metadata.permissions())
        .map_err(failed)?;
    file.write_all(after.as_bytes()).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    staged.check_preimage()?;
    Ok(staged)
}

fn source_write_error(path: &Path, error: io::Error) -> WriteError {
    if error.kind() == io::ErrorKind::NotFound {
        WriteError::Moved(file_error(path, error))
    } else {
        WriteError::Failed(file_error(path, error))
    }
}

fn file_error(path: &Path, error: io::Error) -> String {
    format!(
        "{}: {error}. Restore write access or read the current source and retry.",
        path.display()
    )
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
