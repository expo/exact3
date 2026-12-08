//! The web's disposition of every expression operation and standard function
//! the plan names: how the page's script prints it, or why it is refused. Two
//! exhaustive matches over the generated `Opcode` and `Stdlib`, so a row the
//! plan's table adds does not compile here until it has a disposition
//! (LLP 1177.010 W1). The check over this table is `expr_tests.rs`, against
//! the runner and the browser's recorded results (`web/tests/expr-chrome.json`).

use crate::plan::Plan;
use crate::projection::props::idref::IdText;
use crate::resource::quote;
use exact_plan::{Code, Opcode, Stdlib, Value};
use std::collections::BTreeMap;

#[path = "expr_alternatives.rs"]
mod alternatives;
#[path = "expr_analysis.rs"]
mod analysis;
#[path = "expr_calls.rs"]
mod calls;
#[path = "expr_cfg.rs"]
mod cfg;
#[path = "expr_print.rs"]
mod printer;
#[path = "expr_script.rs"]
mod scripts;
use analysis::{hint_values, Navigation};
pub(crate) use analysis::{indexed, navigation_hints};
pub(crate) use calls::{can_refuse as call_can_refuse, check as call_check, CallCheck};
use printer::{call, literal, optional_result};
pub(crate) use printer::{
    conditional, event_arguments, fold_function, primitive, primitive_arity, print,
};
pub(crate) use scripts::{finite_helper, script, SCRIPT_START};

#[path = "dataset.rs"]
pub(crate) mod dataset;

/// What the web does with one operation or function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Disposition {
    /// Printed in the page's script in this form; `$name` is a helper emitted
    /// only into a page that reaches it. A call whose arguments are constant
    /// is folded at build by the runner's own function instead.
    Lowered(&'static str),
    /// Lowered, and compared by another fixture, which the reason names.
    Elsewhere(&'static str),
    /// Not lowered; the reason says what lowering it waits on.
    Refused(&'static str),
}

const ACTION: &str = "an action's parameter or effect, lowered into the page's turn; compared by the press, feed and saves fixtures";
const GEOMETRY: &str = "an action's layout read; the page carries no layout reader";
const INTL: &str =
    "the runner's format tables; the page's Intl output is not yet compared with them";
const ROUTER: &str = "a router move the route shell does not lower yet";
const NATIVE: &str = "a native host's command or attributes, with no web carrier";

/// The disposition of operation `op`.
#[rustfmt::skip]
pub(crate) const fn opcode(op: Opcode) -> Disposition {
    use Disposition::*;
    use Opcode as O;
    match op {
        O::Number | O::Bool | O::Str => Lowered("a literal"),
        O::None => Lowered("null"),
        O::Some => Lowered("its value; an option inside an option is refused"),
        O::Unit => Lowered("undefined"),
        O::LoadSlot => Lowered("the page's state variable"),
        O::LoadDerive => Lowered("a kept derive slot, pulled from its declared inputs"),
        O::LoadResource => Lowered("resources[i].value"),
        O::LoadItem | O::LoadIndex | O::LoadBound => Lowered("the name its enclosing row or arm binds, by depth"),
        O::Field => Lowered("{0}[i]"),
        O::Record | O::List => Lowered("[{0},{1}]"),
        O::Add | O::Concat => Lowered("({0}+{1})"),
        O::Sub => Lowered("({0}-{1})"),
        O::Mul => Lowered("({0}*{1})"),
        O::Div => Lowered("({0}/{1})"),
        O::Rem => Lowered("({0}%{1})"),
        O::Neg => Lowered("(-{0})"),
        O::Eq | O::Ne => Lowered("({0}==={1}) beside a scalar, else equal({0},{1})"),
        O::Lt => Lowered("({0}<{1})"),
        O::Le => Lowered("({0}<={1})"),
        O::Gt => Lowered("({0}>{1})"),
        O::Ge => Lowered("({0}>={1})"),
        O::Not => Lowered("(!{0})"),
        O::Jump | O::JumpIfFalse | O::JumpIfNone => Lowered("a conditional expression or statements, with equal arm stack shapes"),
        O::Unwrap | O::Pop | O::BindLocal | O::DropLocal | O::Return => Lowered("the stack discipline it states"),
        O::LoadLocal => Lowered("the local, by its index from the first"),
        O::Call => Lowered("by the function's own disposition"),
        O::Map => Lowered("{0}.map((x,i)=>body)"),
        O::Filter => Lowered("{0}.filter((x,i)=>body)"),
        O::PendingResource => Lowered("resources[i].pending"),
        O::FailedResource => Lowered("resources[i].failed"),
        O::FailureResource => Lowered("resources[i].failure"),
        O::LoadParam | O::StoreSlot | O::Send | O::Refresh | O::PendingMutation | O::FailedMutation
        | O::FailureMutation => Elsewhere(ACTION),
        O::CurrentResource => Elsewhere("Slate v1 load.current option lowered in expr_cfg"),
        O::CollectionWrite | O::CollectionStatus => Elsewhere("origin collection opcodes lowered in expr_cfg when host port is attached"),
        O::LoadEnv => Elsewhere("PIC read-only environment lookup lowered in expr_cfg"),
        O::Emit | O::LoadSessionSlot | O::StoreSessionSlot => Elsewhere("PIC component session/emit opcodes lowered in expr_cfg"),
        O::I53Add | O::I53Sub | O::I53Mul | O::I53Div | O::I53Rem | O::I53Neg
        | O::IntToFloat | O::FloatToInt | O::Int | O::StringScalarCompare => Elsewhere("Slate v1 exact i53/float/string opcodes lowered in expr_cfg"),
        O::ResourcePhase | O::LoadResourceCurrent | O::MutationPhase | O::MutationPhaseKeyed => Elsewhere("Slate v1 async phase/current opcodes lowered in expr_cfg"),
        O::StoreLocal | O::AbortTurn => Elsewhere(ACTION),
        O::Command => Elsewhere("the declared browser command table, released after commit"),
        O::NativeProps => Refused(NATIVE),
    }
}

/// The disposition of standard function `f`.
#[rustfmt::skip]
pub(crate) const fn function(f: Stdlib) -> Disposition {
    use Disposition::*;
    use Stdlib as F;
    match f {
        F::Length => Lowered("{0}.length"),
        F::IsEmpty => Lowered("({0}.length===0)"),
        F::ToString => Lowered("String({0})"),
        F::Floor => Lowered("Math.floor({0})"),
        F::Ceil => Lowered("Math.ceil({0})"),
        F::Round => Lowered("Math.round({0})"),
        F::Max => Lowered("Math.max({0},{1})"),
        F::Min => Lowered("Math.min({0},{1})"),
        F::Includes => Lowered("{0}.includes({1})"),
        F::IndexOf => Lowered("{0}.indexOf({1})"),
        F::StartsWith => Lowered("{0}.startsWith({1})"),
        F::EndsWith => Lowered("{0}.endsWith({1})"),
        F::Trim => Lowered("{0}.trim()"),
        F::ToLowerCase => Lowered("{0}.toLowerCase()"),
        F::ToUpperCase => Lowered("{0}.toUpperCase()"),
        F::EncodeURIComponent => Lowered("encodeURIComponent({0})"),
        F::Join => Lowered("{0}.join({1})"),
        F::Concat => Lowered("{0}.concat({1})"),
        F::Flat => Lowered("{0}.flat()"),
        F::Sum => Lowered("{0}.reduce((s,x)=>s+x,0)"),
        F::First => Lowered("({0}[0]??null)"),
        F::At => Lowered("({0}.at({1})??null)"),
        F::ReplaceAll => Lowered("{0}.replaceAll({1},{2}).toWellFormed()"),
        F::Split => Lowered("{0}.split({1}).map(p=>p.toWellFormed())"),
        F::Slice => Lowered("$slice({0},{1},{2})"),
        F::ParseNumber => Lowered("$num({0})"),
        F::ToFixed => Lowered("$fixed({0},{1})"),
        F::Range => Lowered("$range({0})"),
        F::SortBy => Lowered("$sort({0},{1},{2})"),
        F::Sin | F::Cos => Refused("Math.sin and Math.cos may differ in the last bits, and Chrome's do from the runner's (sin(2.5)); the page would need the runner's routine"),
        F::Map | F::Filter => Refused("never a call: the compiler writes the Map and Filter operations"),
        F::Push | F::Replace | F::Go | F::Open | F::Reset | F::Stack | F::Top | F::SearchParam | F::EncodeRouteSegment
        | F::Fragment | F::Back | F::Select => Elsewhere("a route function, lowered by routes::call where the page carries a router; compared by the routes check"),
        F::Depth | F::Params => Refused(ROUTER),
        F::FormatTime => Lowered("$time({0},{1},{2})"),
        F::FormatDate | F::FormatNumber | F::FormatDecimal | F::FormatDay | F::CalendarDiff => Refused(INTL),
        F::T => Refused("the plan's localized strings are not carried to the page"),
        F::PerformanceNow => Elsewhere("the elapsed time sampled once for an admitted timer action"),
        F::Frame | F::Measure | F::RangeFrame | F::ElementFromPoint | F::ElementsFromPoint | F::QuerySelectorAll => Refused(GEOMETRY),
        F::SharedFiles => Refused("a received share's files, which the web host does not receive"),
        F::Scalars => Lowered("[...{0}].length"),
        F::Utf16Length | F::ListLength => Lowered("{0}.length"),
        F::Utf8Bytes => Lowered("new TextEncoder().encode({0}).length"),
        F::ScalarToUtf16 => Lowered("$s2u16({0},{1})"),
        F::Utf16ToScalar => Lowered("$u162s({0},{1})"),
        F::SliceScalars => Lowered("$sliceScalars({0},{1},{2})"),
        F::Clamp => Lowered("$clamp({0},{1},{2})"),
    }
}

#[path = "expr_helpers.rs"]
mod helpers;
pub(crate) use helpers::{checked_concat, concat_fits, function_helper, Helper, Helpers};

/// The names the rows and arms around an expression bind, outermost first,
/// one frame a row or arm, as the runner pushes them (LoadItem, LoadIndex and
/// LoadBound count frames from the innermost).
type Frame = (Option<String>, Option<String>, bool, Option<u32>);

#[derive(Clone, Default)]
pub(crate) struct Scope {
    pub turns: bool,
    pub(crate) gesture: bool,
    pub(crate) ordered: bool,
    pub(crate) timer_clock: bool,
    pub(crate) root_background: bool,
    pub(crate) flat: bool,
    pub(crate) instances: bool,
    pub(crate) qualified_keys: bool,
    pub alternatives: bool,
    pub(crate) dimension_strings: bool,
    pub(crate) finite_items: bool,
    credential_alternatives: Option<fn(&str) -> bool>,
    pub(crate) command_site: Option<crate::commands::HandlerSite>,
    prove_id_text: bool,
    command_args: Option<exact_plan::ArgsRange>,
    authored_data: dataset::Scope,
    pub(crate) guarded_resource: bool,
    frames: Vec<Frame>,
    // The innermost frames still exist where an owner's expression runs.
    shift: u32,
}

impl Scope {
    pub(crate) fn with_command_args(&self, args: exact_plan::ArgsRange) -> Self {
        Self {
            command_args: Some(args),
            ..self.clone()
        }
    }
    /// The name the next frame binds its item or match value to.
    pub fn next(&self, joined: bool) -> String {
        match self.visible_frames().len() {
            n if n == 0 || joined => "v".into(),
            n => format!("v{n}"),
        }
    }
    /// The scope inside a row or arm binding `value` and `index`, by name;
    /// `failure` when the value is a resource's failure record.
    pub fn with(&self, value: Option<String>, index: Option<String>, failure: bool) -> Scope {
        debug_assert_eq!(self.shift, 0);
        let mut inner = self.clone();
        inner.frames.push((value, index, failure, None));
        inner
    }
    pub fn in_region(mut self, region: u32) -> Self {
        self.frames.last_mut().expect("a region adds a frame").3 = Some(region);
        self
    }
    pub fn at_arm(plan: &Plan, arm: exact_plan::ArmsId) -> Self {
        fn ancestry(plan: &Plan, arm: exact_plan::ArmsId, out: &mut Vec<exact_plan::ArmsId>) {
            let rid = plan.arm(arm).region;
            let mut parent = plan.region_parent(rid);
            let mut enclosing = plan.region_arm(rid);
            while let Some(id) = parent {
                parent = plan.node_parent(id);
                enclosing = plan.node_arm(id);
            }
            if let Some(outer) = enclosing {
                ancestry(plan, outer, out);
            }
            out.push(arm);
        }
        let mut arms = vec![];
        ancestry(plan, arm, &mut arms);
        arms.into_iter().fold(Self::default(), |scope, arm| {
            let rid = plan.arm(arm).region;
            let region = plan.region(rid);
            let value = scope.next(crate::routes::joined(plan));
            let bound = region.kind == exact_plan::RegionKind::Each
                || region.kind == exact_plan::RegionKind::Match
                    && plan.region_arms(rid).first() == Some(&arm);
            let index = (region.kind == exact_plan::RegionKind::Each && indexed(plan))
                .then(|| format!("x{}", value.trim_start_matches('v')));
            let failure =
                lower(plan, region.subject, &scope).is_ok_and(|v| v.ends_with(".failure"));
            scope
                .with(bound.then_some(value), index, failure)
                .in_region(rid.0)
        })
    }
    pub(crate) fn owner(&self, plan: &Plan, owner: Option<exact_plan::ArmsId>) -> Checked<Self> {
        let frames = plan
            .owner_frames(self.visible_frames(), owner, |f| f.3)
            .ok_or("derive owner is outside its lexical scope")?;
        Ok(Self {
            shift: (self.frames.len() - frames.len()) as u32,
            timer_clock: false,
            ..self.clone()
        })
    }
    pub(crate) fn slot(&self, plan: &Plan, id: u32, index: usize) -> String {
        if self.instances && plan.slots[id as usize].owner.is_some() {
            format!("(routeLocal({index},k).value)")
        } else {
            format!("s{index}")
        }
    }
    pub(crate) fn shift(&self) -> u32 {
        self.shift
    }
    pub(crate) fn values(&self, plan: &Plan) -> Vec<String> {
        self.visible_frames()
            .iter()
            .enumerate()
            .flat_map(|(i, (value, index, ..))| {
                if crate::routes::joined(plan) {
                    let at = self.frames.len() - 1 - i;
                    let mut values = vec![format!("items[{at}]")];
                    if crate::expr::indexed(plan) {
                        values.push(format!("indices[{at}]"));
                    }
                    values
                } else {
                    value.iter().chain(index.iter()).cloned().collect()
                }
            })
            .collect()
    }
    fn visible_frames(&self) -> &[Frame] {
        &self.frames[..self.frames.len() - self.shift as usize]
    }
    fn frame(&self, depth: u64) -> Option<&Frame> {
        self.visible_frames().iter().rev().nth(depth as usize)
    }
    pub(crate) fn frame_region(&self, depth: u64) -> Option<exact_plan::RegionsId> {
        self.frame(depth)?.3.map(exact_plan::RegionsId)
    }
    pub(crate) fn only_item_frame(&self, region: exact_plan::RegionsId) -> bool {
        self.shift == 0
            && self
                .frames
                .iter()
                .filter(|frame| frame.0.is_some())
                .map(|frame| frame.3)
                .eq([Some(region.0)])
    }
    pub(crate) fn in_region_scope(&self, region: exact_plan::RegionsId) -> bool {
        self.visible_frames()
            .iter()
            .any(|frame| frame.3 == Some(region.0))
    }
    fn record_outer_item_read(&self, plan: &Plan, depth: u64) {
        if !plan.facts.flat_view.get() {
            return;
        }
        let Some(frame) = self.frame_region(depth) else {
            return;
        };
        plan.facts.outer_item_reads.borrow_mut().extend(
            self.frames
                .iter()
                .rev()
                .take(depth as usize + self.shift as usize)
                .filter_map(|child| Some((frame, exact_plan::RegionsId(child.3?)))),
        );
    }
    pub(crate) fn row_item(&self, plan: &Plan, depth: u64) -> Option<String> {
        self.record_outer_item_read(plan, depth);
        self.item(depth, crate::routes::joined(plan))
    }
    pub(crate) fn item(&self, depth: u64, joined: bool) -> Option<String> {
        if joined {
            Some(format!("items[{}]", depth + u64::from(self.shift)))
        } else {
            self.frame(depth)?.0.clone()
        }
    }
}

/// A printed value: its script, whether it is a number, string or bool,
/// whether it is an option, a failure record, and its value when the build
/// knows it.
#[derive(Clone, Default)]
struct Entry {
    js: String,
    condition_key: Option<String>,
    condition_taken: Option<bool>,
    scalar: bool,
    option: bool,
    option_tag: Option<bool>,
    failure: bool,
    value: Option<Value>,
    fragments: Option<std::rc::Rc<Vec<String>>>,
    credential: alternatives::Evidence,
    id_text: Option<Box<IdText>>,
    choice: Option<Box<(Condition, Entry, Entry)>>,
    negates: Option<Condition>,
    binding: Option<(String, usize)>,
    projection: Option<(String, u32)>,
    slot: Option<u32>,
    carried: bool,
    forwards: bool,
    data_key: Option<(usize, usize)>,
    data_words: Vec<dataset::Word>,
}

#[derive(Clone)]
struct Condition {
    js: String,
    key: Option<String>,
    taken: Option<bool>,
}

impl Condition {
    fn key(&self) -> &str {
        self.key.as_deref().unwrap_or(&self.js)
    }

    fn select(js: &str, taken: Option<bool>, yes: &str, no: &str) -> String {
        match taken {
            Some(taken) => format!("({js},{})", if taken { yes } else { no }),
            None => conditional(js, yes, no),
        }
    }
}

impl Entry {
    fn condition_identity(&self) -> &str {
        self.condition_key.as_deref().unwrap_or(&self.js)
    }

    fn condition(&self) -> Condition {
        Condition {
            js: self.js.clone(),
            key: self.condition_key.clone(),
            taken: self.condition_taken,
        }
    }

    fn id_text(&mut self) -> Option<IdText> {
        self.id_text
            .take()
            .map(|proof| *proof)
            .or_else(|| Some(IdText::Constant(self.value.as_ref()?.as_str()?.into())))
    }
}

fn entry(js: String, scalar: bool) -> Entry {
    Entry {
        js,
        scalar,
        ..Entry::default()
    }
}

/// A value the build knows, printed as its literal.
fn known(v: Value) -> Option<Entry> {
    let (scalar, option) = (
        !matches!(v, Value::Option(_)),
        matches!(v, Value::Option(_)),
    );
    Some(Entry {
        js: literal(&v)?,
        scalar,
        option,
        option_tag: match &v {
            Value::Option(payload) => Some(payload.is_some()),
            _ => None,
        },
        failure: false,
        value: Some(v),
        ..Entry::default()
    })
}

impl AsRef<str> for Entry {
    fn as_ref(&self) -> &str {
        &self.js
    }
}

fn concat_dimension(left: &Entry, right: &Entry) -> Option<Entry> {
    fn join<'a>(
        left: &'a Entry,
        right: &'a Entry,
        path: &mut BTreeMap<&'a str, bool>,
    ) -> Option<Entry> {
        let selected = |mut entry: &'a Entry| {
            while let Some((condition, yes, no)) = entry.choice.as_deref() {
                entry = match path.get(condition.key()) {
                    Some(true) => yes,
                    Some(false) => no,
                    None => break,
                };
            }
            entry
        };
        let (left, right) = (selected(left), selected(right));
        let choice = left.choice.as_deref().or(right.choice.as_deref());
        if let Some((condition, ..)) = choice {
            let mut branch = |taken| {
                if condition.taken.is_some_and(|known| known != taken) {
                    return Some(Entry::default());
                }
                path.insert(condition.key(), taken);
                let joined = join(left, right, path);
                path.remove(condition.key());
                joined
            };
            let (yes, no) = (branch(true)?, branch(false)?);
            let mut result = entry(
                Condition::select(&condition.js, condition.taken, &yes.js, &no.js),
                true,
            );
            result.choice = Some(Box::new((condition.clone(), yes, no)));
            Some(result)
        } else {
            let left = left.value.as_ref()?.as_str()?;
            let right = right.value.as_ref()?.as_str()?;
            known(Value::str(&format!("{left}{right}")))
        }
    }
    join(left, right, &mut BTreeMap::new())
}

type Checked<T> = Result<T, String>;

/// Code `code` as a script expression, or the statements of an action.
pub(crate) fn expr(plan: &Plan, code: Code) -> Checked<String> {
    lower(plan, code, &Scope::default())
}

/// Code `code` as script inside `scope`.
pub(crate) fn lower(plan: &Plan, code: Code, scope: &Scope) -> Checked<String> {
    lower_checked(plan, code, scope, None, &mut false, None).map(|v| v.js)
}

pub(crate) fn capture_thunk(plan: &Plan, derive: &exact_plan::DerivesRow) -> bool {
    derive.kind == exact_plan::DeriveKind::SharingThunk
        || (derive.unsettled
            && crate::active::numeric(plan, derive.ty)
            && plan.str(derive.name).starts_with("@argument:"))
}

/// Continue past refused values while retaining the compiled result shape.
#[derive(Debug)]
pub(crate) struct CollectedError {
    pub message: String,
    pub dialog: Option<usize>,
}

pub(crate) fn collect(plan: &Plan, code: Code, scope: &Scope) -> (String, Vec<String>) {
    let (value, errors) = collect_with_sites(plan, code, scope);
    (
        value,
        errors.into_iter().map(|error| error.message).collect(),
    )
}

pub(crate) fn collect_with_sites(
    plan: &Plan,
    code: Code,
    scope: &Scope,
) -> (String, Vec<CollectedError>) {
    let mut errors = vec![];
    let value = match lower_checked(plan, code, scope, Some(&mut errors), &mut false, None) {
        Ok(value) => value.js,
        Err(why) => {
            errors.push(CollectedError {
                message: why,
                dialog: None,
            });
            "undefined".into()
        }
    };
    (value, errors)
}

pub(crate) fn constant(plan: &Plan, code: Code, scope: &Scope) -> Option<Value> {
    let mut scope = scope.clone();
    scope.alternatives = true;
    scope.finite_items = true;
    let lowered = lower_checked(plan, code, &scope, None, &mut false, None).ok()?;
    lowered.value
}

pub(crate) fn id_text(plan: &Plan, code: Code, scope: &Scope) -> Option<IdText> {
    let mut scope = scope.clone();
    scope.alternatives = true;
    scope.prove_id_text = true;
    scope.dimension_strings = false;
    scope.finite_items = false;
    lower_checked(plan, code, &scope, None, &mut false, None)
        .ok()?
        .id_text()
}

/// Map only the result's finite leaves, leaving its conditions in their original scopes.
/// The flag records whether lowering emitted a potentially throwing helper.
pub(crate) fn finite(
    plan: &Plan,
    code: Code,
    scope: &Scope,
    map: &mut impl FnMut(&Value) -> Checked<String>,
) -> Checked<(String, bool)> {
    if scope.dimension_strings {
        if let Some(value) = crate::bindings::fixed_value(plan, code) {
            return Ok((map(&value)?, false));
        }
    }
    fn visit<'a>(
        value: &'a Entry,
        dimension: bool,
        path: &mut BTreeMap<&'a str, bool>,
        map: &mut impl FnMut(&Value) -> Checked<String>,
    ) -> Checked<String> {
        if let Some((condition, yes, no)) = value.choice.as_deref() {
            if let Some(taken) = condition.taken {
                let chosen = visit(if taken { yes } else { no }, dimension, path, map)?;
                return Ok(format!("({},{chosen})", condition.js));
            }
            if dimension {
                if let Some(&test) = path.get(condition.key()) {
                    return visit(if test { yes } else { no }, dimension, path, map);
                }
                path.insert(condition.key(), true);
            }
            let yes = visit(yes, dimension, path, map)?;
            if dimension {
                path.insert(condition.key(), false);
            }
            let no = visit(no, dimension, path, map)?;
            path.remove(condition.key());
            Ok(format!("({}?{yes}:{no})", condition.js))
        } else if let Some(value) = &value.value {
            map(value)
        } else {
            Err("value needs finite constant alternatives; replace the unbounded result with literal arms".into())
        }
    }
    let mut scope = scope.clone();
    scope.alternatives = true;
    let mut traps = false;
    let value = lower_checked(plan, code, &scope, None, &mut traps, None)?;
    if scope.dimension_strings {
        let mut checked = BTreeMap::<String, String>::new();
        let js = visit(&value, true, &mut BTreeMap::new(), &mut |value| {
            let Some(text) = value.as_str() else {
                return map(value);
            };
            if let Some(css) = checked.get(text) {
                return Ok(css.clone());
            }
            let css = map(value)?;
            checked.insert(text.into(), css.clone());
            Ok(css)
        })?;
        Ok((js, traps))
    } else {
        Ok((visit(&value, false, &mut BTreeMap::new(), map)?, traps))
    }
}

pub(crate) use alternatives::matches as any_finite_alternative;

fn lower_checked(
    plan: &Plan,
    code: Code,
    scope: &Scope,
    errors: Option<&mut Vec<CollectedError>>,
    traps: &mut bool,
    navigation: Option<&mut Navigation<'_>>,
) -> Checked<Entry> {
    let folded = exact_plan::cfg_fold::fold(plan, code)
        .map_err(|e| format!("non-SCNF bytecode refused by single-path web lowerer: {e:?}"))?;
    cfg::lower_cfg_body(plan, &folded, code, scope, errors, traps, navigation)
}
