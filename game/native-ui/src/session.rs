//! Host-neutral Exact Contract UI session over `exactSurface(<surface>)` and
//! `postMessage(text, <surface>)` backed by Exact 3's `exact-layout` solvers
//! (LLP 1210.006 D1).
//!
//! Shipping builds link zero `exact-kernel`, zero `exact-runner`, zero `taffy`,
//! zero `oxc`, and zero `contract/cli`. Optional TypeScript data-source
//! hot-reload (`boot_with_js`) is gated strictly behind `feature = "dev-hot-reload"`.
#![forbid(unsafe_code)]

use crate::eval::{default_for_type, json_to_string, json_truthy, EvalEnv};
use crate::layout_tree::{collect_fragments, resolve_element, HandlerBinding, NodeMeta};
use contract_syntax::{Action, Attr, Component, Expr, File, Node, ShapeDecl, Stmt, TypeExpr};
use exact_layout::{
    Available, Budget, ConstraintSpace, Definite, Display, LayoutReleases, LayoutTree, LayoutUnit,
    LeafFailure, LeafMetrics, MeasureLeaf, MinMaxSizes, NodeKey, Poll, Rounding, SimpleTree,
    Solver, SolverRegistry,
};
use serde_json::Value as JsonValue;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// Stable identifier of one laid-out Contract UI node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewId(pub u32);

/// Width/height constraint passed to [`TextMeasurer::measure`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AxisOffer {
    Definite(f32),
    Indefinite,
}

/// Text typography attributes passed to [`TextMeasurer`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub font_size: f32,
    pub font_weight: u16,
    pub font_variant_numeric: u8,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            font_weight: 400,
            font_variant_numeric: 0,
        }
    }
}

/// One styled text run in a [`TextMeasureRequest`].
#[derive(Clone, Copy, Debug)]
pub struct TextRun<'a> {
    pub text: &'a str,
    pub style: TextStyle,
}

/// Platform text measurement request.
#[derive(Clone, Copy, Debug)]
pub struct TextMeasureRequest<'a> {
    pub runs: &'a [TextRun<'a>],
    pub width: AxisOffer,
    pub height: AxisOffer,
}

/// Measured text box dimensions in logical viewport points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub width: f32,
    pub height: f32,
    pub first_baseline: Option<f32>,
    pub pending: bool,
}

/// Host-supplied text measurer (hostless [`MonospaceMeasurer`] or platform font metrics).
pub trait TextMeasurer {
    fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics;
}

/// Deterministic hostless monospace measurer (`0.6 em` per glyph, `1.25 em` line height).
#[derive(Clone, Copy, Debug, Default)]
pub struct MonospaceMeasurer;

impl TextMeasurer for MonospaceMeasurer {
    fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
        let mut combined = String::new();
        for run in request.runs {
            combined.push_str(run.text);
        }
        let style = request.runs.first().map(|r| r.style).unwrap_or_default();
        let font_size = style.font_size.max(8.0);
        let line_h = (font_size * 1.25).ceil();
        if combined.is_empty() {
            return TextMetrics {
                width: 0.0,
                height: line_h,
                first_baseline: Some(font_size),
                pending: false,
            };
        }
        let glyph_w = font_size * 0.6;
        let single_w = (combined.chars().count() as f32) * glyph_w;
        let (width, height) = match request.width {
            AxisOffer::Definite(max_w) if max_w.is_finite() && max_w > 0.0 && single_w > max_w => {
                let per_line = (max_w / glyph_w).floor().max(1.0);
                let lines = ((combined.chars().count() as f32) / per_line)
                    .ceil()
                    .max(1.0);
                (max_w.min(single_w), lines * line_h)
            }
            _ => (single_w, line_h),
        };
        TextMetrics {
            width,
            height,
            first_baseline: Some(font_size),
            pending: false,
        }
    }
}

/// Maps portable Exact symbol roles (`symbol:<name>` / `symbol:sf/<name>`) to Apple SF Symbol names.
pub fn apple_symbol_name(role: &str) -> &str {
    if let Some(sf) = role.strip_prefix("sf/") {
        return sf;
    }
    match role {
        "search" => "magnifyingglass",
        "bag-fill" => "bag.fill",
        "sparkles" => "sparkles",
        "close" => "xmark",
        "check" => "checkmark",
        "plus" => "plus",
        "minus" => "minus",
        "settings" => "gearshape",
        "play" => "play.fill",
        "pause" => "pause.fill",
        other => other,
    }
}

/// Visual role of one laid-out Contract UI node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintKind {
    Canvas,
    Box,
    Button,
    Text,
    ScrollView,
    TextInput,
    Image,
}

/// Resolved paint & layout properties of one live Contract node.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintNode {
    pub id: ViewId,
    pub kind: PaintKind,
    /// Absolute frame in root viewport points `[x, y, width, height]`.
    pub frame: [f32; 4],
    /// Frame relative to `scroll_parent`'s origin, or equal to `frame` when on root.
    pub local_frame: [f32; 4],
    /// Enclosing `ScrollView` id when mounted inside a scroll container's document view.
    pub scroll_parent: Option<ViewId>,
    /// Scrollable content extent `[width, height]` for `PaintKind::ScrollView`.
    pub content_size: [f32; 2],
    pub bg: Option<[f32; 4]>,
    pub border_color: Option<[f32; 4]>,
    pub border_width: f32,
    pub radius: f32,
    pub opacity: f32,
    pub pointer_events_none: bool,
    pub test_id: Option<String>,
    pub text: Option<String>,
    pub value: Option<String>,
    pub placeholder: Option<String>,
    pub image_source: Option<String>,
    pub text_color: [f32; 4],
    pub font_size: f32,
    pub font_weight: u16,
    pub tabular_nums: bool,
}

struct SharedTextLeaf {
    measurer: Rc<RefCell<Box<dyn TextMeasurer>>>,
    text: String,
    style: TextStyle,
}

impl MeasureLeaf for SharedTextLeaf {
    fn natural_block_is_final(&self) -> bool {
        true
    }

    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        let mut measurer = self.measurer.borrow_mut();
        let run = TextRun {
            text: &self.text,
            style: self.style,
        };
        let offer_w = match known[0] {
            Some(w) => AxisOffer::Definite(w.to_f64() as f32),
            None => AxisOffer::Indefinite,
        };
        let offer_h = match known[1] {
            Some(h) => AxisOffer::Definite(h.to_f64() as f32),
            None => AxisOffer::Indefinite,
        };
        let unconstrained = measurer.measure(&TextMeasureRequest {
            runs: &[run],
            width: AxisOffer::Indefinite,
            height: AxisOffer::Indefinite,
        });
        let constrained = measurer.measure(&TextMeasureRequest {
            runs: &[run],
            width: offer_w,
            height: offer_h,
        });
        let to_u = |v: f32| {
            LayoutUnit::saturating_from_f64(f64::from(v.max(0.0)), Rounding::Ceil)
                .unwrap_or(LayoutUnit::ZERO)
        };
        let max_w = to_u(unconstrained.width);
        let min_w = known[0].unwrap_or(max_w);
        let w = known[0].unwrap_or_else(|| to_u(constrained.width));
        let h = known[1].unwrap_or_else(|| to_u(constrained.height));
        let baseline = constrained.first_baseline.map(to_u);
        Ok(LeafMetrics {
            size: [w, h],
            has_natural_size: true,
            contributions: [
                MinMaxSizes {
                    min_content: min_w.min(max_w),
                    max_content: max_w.max(min_w),
                },
                MinMaxSizes {
                    min_content: h,
                    max_content: h,
                },
            ],
            ratio: None,
            baseline,
        })
    }
}

struct ParsedHud {
    shapes: BTreeMap<String, ShapeDecl>,
    component: Component,
    surface_resources: Vec<(String, String, TypeExpr)>,
    #[cfg(feature = "dev-hot-reload")]
    js_resources: Vec<(String, String, Vec<Expr>)>,
}

fn parse_hud(source: &str, surface_name: &str) -> Result<ParsedHud, String> {
    let file: File =
        contract_syntax::parse(source).map_err(|e| format!("contract parse: {e:?}"))?;
    let component = file
        .components
        .into_iter()
        .next()
        .ok_or_else(|| "contract source declares no component".to_string())?;
    let mut shapes = BTreeMap::new();
    for s in file.shapes {
        shapes.insert(s.name.clone(), s);
    }
    let mut surface_resources = Vec::new();
    #[cfg(feature = "dev-hot-reload")]
    let mut js_resources = Vec::new();
    for res in &component.resources {
        if res.source == "exactSurface" {
            if let Some(Expr::Str(name, _)) = res.args.first() {
                if name == surface_name {
                    surface_resources.push((res.name.clone(), name.clone(), res.shape.clone()));
                }
            }
        } else {
            #[cfg(feature = "dev-hot-reload")]
            js_resources.push((res.name.clone(), res.source.clone(), res.args.clone()));
        }
    }
    Ok(ParsedHud {
        shapes,
        component,
        surface_resources,
        #[cfg(feature = "dev-hot-reload")]
        js_resources,
    })
}

#[cfg(feature = "dev-hot-reload")]
struct JsBridge {
    runtime: exact_js_ibex::IbexRuntime,
    js_source: String,
}

#[cfg(feature = "dev-hot-reload")]
fn json_to_plan_value(v: &JsonValue) -> exact_plan::Value {
    match v {
        JsonValue::Null => exact_plan::Value::None,
        JsonValue::Bool(b) => exact_plan::Value::Bool(*b),
        JsonValue::Number(n) => exact_plan::Value::Number(n.as_f64().unwrap_or(0.0)),
        JsonValue::String(s) => exact_plan::Value::Str(s.clone().into()),
        JsonValue::Array(items) => {
            let v: Vec<exact_plan::Value> = items.iter().map(json_to_plan_value).collect();
            exact_plan::Value::List(exact_plan::Items::from_vec(v))
        }
        JsonValue::Object(map) => {
            let fields: Vec<(exact_plan::Str, exact_plan::Value)> = map
                .iter()
                .map(|(k, v)| (exact_plan::Str::from(k.as_str()), json_to_plan_value(v)))
                .collect();
            exact_plan::Value::Record(exact_plan::Items::from_vec(fields))
        }
    }
}

#[cfg(feature = "dev-hot-reload")]
fn plan_to_json_value(v: &exact_plan::Value) -> JsonValue {
    match v {
        exact_plan::Value::None => JsonValue::Null,
        exact_plan::Value::Bool(b) => JsonValue::Bool(*b),
        exact_plan::Value::Number(n) => crate::eval::num_json(*n),
        exact_plan::Value::Str(s) => JsonValue::String(s.as_str().to_string()),
        exact_plan::Value::Some(inner) => plan_to_json_value(inner),
        exact_plan::Value::List(items) => {
            JsonValue::Array(items.iter().map(plan_to_json_value).collect())
        }
        exact_plan::Value::Record(fields) => {
            let mut map = serde_json::Map::new();
            for (k, val) in fields.iter() {
                map.insert(k.as_str().to_string(), plan_to_json_value(val));
            }
            JsonValue::Object(map)
        }
        _ => JsonValue::Null,
    }
}

/// Live Exact Contract session bound to one named game surface (e.g. `"world"`),
/// backed by Exact 3's `exact-layout` solvers with zero `exact-kernel` or `taffy`.
pub struct ContractSession {
    surface_name: String,
    hud: ParsedHud,
    measurer: Rc<RefCell<Box<dyn TextMeasurer>>>,
    viewport: [f32; 2],
    last_record: Option<String>,
    states: BTreeMap<String, JsonValue>,
    resources: BTreeMap<String, JsonValue>,
    press_handlers: HashMap<ViewId, HandlerBinding>,
    input_handlers: HashMap<ViewId, HandlerBinding>,
    change_handlers: HashMap<ViewId, HandlerBinding>,
    #[cfg(feature = "dev-hot-reload")]
    js: Option<JsBridge>,
}

impl ContractSession {
    /// Parses `source` and boots a Contract HUD session bound to `surface_name`.
    pub fn boot(
        surface_name: impl Into<String>,
        source: &str,
        measurer: Box<dyn TextMeasurer>,
        viewport: [f32; 2],
    ) -> Result<Self, String> {
        let surface_name = surface_name.into();
        let hud = parse_hud(source, &surface_name)?;
        let mut session = Self {
            surface_name,
            hud,
            measurer: Rc::new(RefCell::new(measurer)),
            viewport: [viewport[0].max(1.0), viewport[1].max(1.0)],
            last_record: None,
            states: BTreeMap::new(),
            resources: BTreeMap::new(),
            press_handlers: HashMap::new(),
            input_handlers: HashMap::new(),
            change_handlers: HashMap::new(),
            #[cfg(feature = "dev-hot-reload")]
            js: None,
        };
        session.init_state_and_resources()?;
        Ok(session)
    }

    /// Dev-only: compiles `source` alongside TypeScript/ES data module `js_source`
    /// executed natively on Exact's pure-Rust `ibex3` VM (`feature = "dev-hot-reload"`).
    #[cfg(feature = "dev-hot-reload")]
    pub fn boot_with_js(
        surface_name: impl Into<String>,
        source: &str,
        js_source: &str,
        measurer: Box<dyn TextMeasurer>,
        viewport: [f32; 2],
    ) -> Result<Self, String> {
        let compiled = contract::compile(source).map_err(|e| format!("contract compile: {e}"))?;
        let sigs = exact_js_ibex::signatures_from_plan(&compiled)
            .map_err(|e| format!("ibex signatures: {e}"))?;
        let module = exact_js_ibex_compile::compile_module("app.ts", js_source)
            .map_err(|e| format!("ibex compile: {e}"))?;
        let runtime = exact_js_ibex::IbexRuntime::from_bytecode(
            "app.ts",
            module.bytes,
            sigs,
            exact_js_api::EngineConfig::default(),
        )
        .map_err(|e| format!("ibex runtime: {e}"))?;
        let mut session = Self::boot(surface_name, source, measurer, viewport)?;
        session.js = Some(JsBridge {
            runtime,
            js_source: js_source.to_string(),
        });
        session.refresh_js_resources()?;
        Ok(session)
    }

    fn init_state_and_resources(&mut self) -> Result<(), String> {
        self.resources.clear();
        for (res_name, _surf, ty) in &self.hud.surface_resources {
            self.resources
                .insert(res_name.clone(), default_for_type(ty, &self.hud.shapes, 0));
        }
        self.states.clear();
        for st in &self.hud.component.states {
            let env = EvalEnv {
                states: &self.states,
                resources: &self.resources,
                locals: BTreeMap::new(),
            };
            self.states.insert(st.name.clone(), env.eval(&st.expr));
        }
        self.recompute_derives();
        Ok(())
    }

    fn recompute_derives(&mut self) {
        for drv in &self.hud.component.derives {
            let env = EvalEnv {
                states: &self.states,
                resources: &self.resources,
                locals: BTreeMap::new(),
            };
            self.states.insert(drv.name.clone(), env.eval(&drv.expr));
        }
    }

    #[cfg(feature = "dev-hot-reload")]
    fn refresh_js_resources(&mut self) -> Result<(), String> {
        let Some(js) = &mut self.js else {
            return Ok(());
        };
        let specs = self.hud.js_resources.clone();
        for (res_name, source_fn, arg_exprs) in specs {
            let env = EvalEnv {
                states: &self.states,
                resources: &self.resources,
                locals: BTreeMap::new(),
            };
            let args: Vec<exact_plan::Value> = arg_exprs
                .iter()
                .map(|e| json_to_plan_value(&env.eval(e)))
                .collect();
            let reply = js
                .runtime
                .call(&source_fn, &args)
                .map_err(|e| format!("ibex call {source_fn}: {e}"))?;
            self.resources.insert(res_name, plan_to_json_value(&reply));
        }
        self.recompute_derives();
        Ok(())
    }

    /// Hot-reloads `source` in place without restarting the underlying game world.
    /// If parsing fails, the previous live UI remains untouched.
    pub fn reload(&mut self, source: &str, measurer: Box<dyn TextMeasurer>) -> Result<(), String> {
        let next_hud = parse_hud(source, &self.surface_name)?;
        self.hud = next_hud;
        self.measurer = Rc::new(RefCell::new(measurer));
        self.init_state_and_resources()?;
        if let Some(json) = self.last_record.clone() {
            let parsed: JsonValue =
                serde_json::from_str(&json).map_err(|e| format!("surface record JSON: {e}"))?;
            for (res_name, _, _) in &self.hud.surface_resources {
                self.resources.insert(res_name.clone(), parsed.clone());
            }
            self.recompute_derives();
        }
        #[cfg(feature = "dev-hot-reload")]
        if let Some(prev_js) = self.js.take() {
            let compiled =
                contract::compile(source).map_err(|e| format!("contract compile: {e}"))?;
            let sigs = exact_js_ibex::signatures_from_plan(&compiled)
                .map_err(|e| format!("ibex signatures: {e}"))?;
            let module = exact_js_ibex_compile::compile_module("app.ts", &prev_js.js_source)
                .map_err(|e| format!("ibex compile: {e}"))?;
            let runtime = exact_js_ibex::IbexRuntime::from_bytecode(
                "app.ts",
                module.bytes,
                sigs,
                exact_js_api::EngineConfig::default(),
            )
            .map_err(|e| format!("ibex runtime: {e}"))?;
            self.js = Some(JsBridge {
                runtime,
                js_source: prev_js.js_source,
            });
            self.refresh_js_resources()?;
        }
        Ok(())
    }

    /// Surface name bound to `exactSurface(<name>)` and `postMessage(cmd, <name>)`.
    pub fn surface_name(&self) -> &str {
        &self.surface_name
    }

    /// Updates the viewport logical size in points.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = [width.max(1.0), height.max(1.0)];
    }

    /// Updates `exactSurface(<surface_name>)` with a new plain JSON record from the game.
    /// Returns `true` if the surface record changed UI state (`false` on unchanged record).
    pub fn set_world_record(&mut self, json: &str) -> Result<bool, String> {
        if self.last_record.as_deref() == Some(json) {
            return Ok(false);
        }
        let parsed: JsonValue =
            serde_json::from_str(json).map_err(|e| format!("surface record refused: {e}"))?;
        if !parsed.is_object() {
            return Err("surface record refused: expected JSON object".into());
        }
        self.last_record = Some(json.to_string());
        for (res_name, _, _) in &self.hud.surface_resources {
            self.resources.insert(res_name.clone(), parsed.clone());
        }
        self.recompute_derives();
        #[cfg(feature = "dev-hot-reload")]
        self.refresh_js_resources()?;
        Ok(true)
    }

    fn run_action(
        &mut self,
        binding: &HandlerBinding,
        extra_arg: Option<JsonValue>,
    ) -> Result<Vec<String>, String> {
        let action: Action = self
            .hud
            .component
            .actions
            .iter()
            .find(|a| a.name == binding.action)
            .cloned()
            .ok_or_else(|| format!("unknown action `{}`", binding.action))?;
        let mut locals = BTreeMap::new();
        let mut supplied = binding.args.clone();
        if let Some(arg) = extra_arg {
            supplied.push(arg);
        }
        for (idx, param) in action.params.iter().enumerate() {
            let val = supplied.get(idx).cloned().unwrap_or(JsonValue::Null);
            locals.insert(param.name.clone(), val);
        }
        let mut posts = Vec::new();
        self.exec_stmts(&action.body, &mut locals, &mut posts);
        self.recompute_derives();
        #[cfg(feature = "dev-hot-reload")]
        self.refresh_js_resources()?;
        Ok(posts)
    }

    fn exec_stmts(
        &mut self,
        stmts: &[Stmt],
        locals: &mut BTreeMap<String, JsonValue>,
        posts: &mut Vec<String>,
    ) {
        for stmt in stmts {
            match stmt {
                Stmt::Let { name, expr, .. } => {
                    let env = EvalEnv {
                        states: &self.states,
                        resources: &self.resources,
                        locals: locals.clone(),
                    };
                    locals.insert(name.clone(), env.eval(expr));
                }
                Stmt::Assign { target, expr, .. } => {
                    let env = EvalEnv {
                        states: &self.states,
                        resources: &self.resources,
                        locals: locals.clone(),
                    };
                    self.states.insert(target.clone(), env.eval(expr));
                }
                Stmt::Command { name, args, .. } => {
                    if name == "postMessage" && args.len() == 2 {
                        let env = EvalEnv {
                            states: &self.states,
                            resources: &self.resources,
                            locals: locals.clone(),
                        };
                        let msg = json_to_string(&env.eval(&args[0]));
                        let target = json_to_string(&env.eval(&args[1]));
                        if target == self.surface_name {
                            posts.push(msg);
                        }
                    }
                }
                Stmt::If {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    let env = EvalEnv {
                        states: &self.states,
                        resources: &self.resources,
                        locals: locals.clone(),
                    };
                    if json_truthy(&env.eval(cond)) {
                        self.exec_stmts(then, locals, posts);
                    } else {
                        self.exec_stmts(otherwise, locals, posts);
                    }
                }
                Stmt::Match {
                    subject,
                    some,
                    none,
                    ..
                } => {
                    let env = EvalEnv {
                        states: &self.states,
                        resources: &self.resources,
                        locals: locals.clone(),
                    };
                    let val = env.eval(subject);
                    if val.is_null() {
                        self.exec_stmts(none, locals, posts);
                    } else {
                        let mut inner = locals.clone();
                        inner.insert(some.0.clone(), val);
                        self.exec_stmts(&some.1, &mut inner, posts);
                    }
                }
                Stmt::Call { body, .. } => {
                    let mut inner = locals.clone();
                    self.exec_stmts(body, &mut inner, posts);
                }
                Stmt::Send { .. } | Stmt::Refresh { .. } => {}
            }
        }
    }

    /// Dispatches a press on `view_id` and returns every `postMessage(text, surface)`
    /// command emitted by the accepted Contract turn, in order.
    pub fn press(&mut self, view_id: ViewId) -> Result<Vec<String>, String> {
        let Some(binding) = self.press_handlers.get(&view_id).cloned() else {
            return Ok(Vec::new());
        };
        self.run_action(&binding, None)
    }

    /// Dispatches live text input (`Event::Input`) on a `TextInput` node.
    pub fn input_text(&mut self, view_id: ViewId, text: String) -> Result<Vec<String>, String> {
        let Some(binding) = self.input_handlers.get(&view_id).cloned() else {
            return Ok(Vec::new());
        };
        self.run_action(&binding, Some(JsonValue::String(text)))
    }

    /// Dispatches committed text change (`Event::Change`) on a `TextInput` node.
    pub fn change_text(&mut self, view_id: ViewId, text: String) -> Result<Vec<String>, String> {
        let Some(binding) = self.change_handlers.get(&view_id).cloned() else {
            return Ok(Vec::new());
        };
        self.run_action(&binding, Some(JsonValue::String(text)))
    }

    /// Lays out the current Contract view tree for the viewport using Exact 3's
    /// `exact-layout` solvers and returns every visible paint node in paint order.
    pub fn layout(&mut self) -> Result<Vec<PaintNode>, String> {
        let [w, h] = self.viewport;
        let mut tree = SimpleTree::default();
        let mut metas: HashMap<NodeKey, NodeMeta> = HashMap::new();
        let mut next_id: u32 = 1;
        let mut root_keys = Vec::new();
        let locals = BTreeMap::new();

        let view = self.hud.component.view.clone();
        for node in &view {
            self.build_node(
                node,
                None,
                &locals,
                false,
                &mut tree,
                &mut metas,
                &mut next_id,
                &mut root_keys,
            );
        }

        self.press_handlers.clear();
        self.input_handlers.clear();
        self.change_handlers.clear();
        for meta in metas.values() {
            if let Some(h) = &meta.press_handler {
                self.press_handlers.insert(meta.id, h.clone());
            }
            if let Some(h) = &meta.input_handler {
                self.input_handlers.insert(meta.id, h.clone());
            }
            if let Some(h) = &meta.change_handler {
                self.change_handlers.insert(meta.id, h.clone());
            }
        }

        let mut reg = SolverRegistry::new(exact_layout_block::block_factory_without_inline);
        exact_layout_flex::register_flex(&mut reg);
        exact_layout_grid::register_grid(&mut reg);
        reg.register_measured_leaves();

        let mut job = LayoutReleases::default().into_job(1, 1, tree, reg);
        let vw = LayoutUnit::saturating_from_f64(f64::from(w), Rounding::Trunc)
            .unwrap_or(LayoutUnit::ZERO);
        let vh = LayoutUnit::saturating_from_f64(f64::from(h), Rounding::Trunc)
            .unwrap_or(LayoutUnit::ZERO);

        let mut out = Vec::new();
        for root_key in root_keys {
            let root_solver = match job.tree().style(root_key).display {
                Display::Flex | Display::InlineFlex => Solver::Flex,
                Display::Grid | Display::InlineGrid => Solver::Grid,
                _ => Solver::Block,
            };
            let space = ConstraintSpace {
                available: [Available::Definite(vw), Available::Definite(vh)],
                fixed: [Some((vw, Definite(true))), Some((vh, Definite(true)))],
                percent_basis: [Some(vw), Some(vh)],
                layout_root: true,
                new_formatting_context: true,
                ..ConstraintSpace::default()
            };
            job.start(root_key, space, root_solver)
                .map_err(|e| format!("layout start failed: {e:?}"))?;
            let accepted = loop {
                match job.step(&mut Budget::new(100_000)) {
                    Poll::Done(a) => break a,
                    Poll::Yielded => continue,
                    Poll::Refused(e) => return Err(format!("layout refused: {e:?}")),
                    Poll::NeedsShaping(_) => {
                        return Err("layout unexpectedly requested inline shaping".into());
                    }
                }
            };
            collect_fragments(
                job.arena(),
                accepted.root,
                [0.0, 0.0],
                None,
                &metas,
                &mut out,
            );
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_node(
        &self,
        node: &Node,
        parent: Option<NodeKey>,
        locals: &BTreeMap<String, JsonValue>,
        ancestor_pe_none: bool,
        tree: &mut SimpleTree,
        metas: &mut HashMap<NodeKey, NodeMeta>,
        next_id: &mut u32,
        roots: &mut Vec<NodeKey>,
    ) {
        let env = EvalEnv {
            states: &self.states,
            resources: &self.resources,
            locals: locals.clone(),
        };
        match node {
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                let branch = if json_truthy(&env.eval(cond)) {
                    then
                } else {
                    otherwise
                };
                for child in branch {
                    self.build_node(
                        child,
                        parent,
                        locals,
                        ancestor_pe_none,
                        tree,
                        metas,
                        next_id,
                        roots,
                    );
                }
            }
            Node::Each {
                var,
                index,
                list,
                body,
                ..
            } => {
                if let JsonValue::Array(items) = env.eval(list) {
                    for (idx, item) in items.into_iter().enumerate() {
                        let mut item_locals = locals.clone();
                        item_locals.insert(var.clone(), item);
                        if let Some(idx_name) = index {
                            item_locals.insert(idx_name.clone(), JsonValue::from(idx as u64));
                        }
                        for child in body {
                            self.build_node(
                                child,
                                parent,
                                &item_locals,
                                ancestor_pe_none,
                                tree,
                                metas,
                                next_id,
                                roots,
                            );
                        }
                    }
                }
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                let val = env.eval(subject);
                if val.is_null() {
                    for child in none {
                        self.build_node(
                            child,
                            parent,
                            locals,
                            ancestor_pe_none,
                            tree,
                            metas,
                            next_id,
                            roots,
                        );
                    }
                } else {
                    let mut inner = locals.clone();
                    inner.insert(some.0.clone(), val);
                    for child in &some.1 {
                        self.build_node(
                            child,
                            parent,
                            &inner,
                            ancestor_pe_none,
                            tree,
                            metas,
                            next_id,
                            roots,
                        );
                    }
                }
            }
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                ..
            } => {
                self.build_element(
                    tag,
                    positional,
                    attrs,
                    children,
                    parent,
                    locals,
                    ancestor_pe_none,
                    tree,
                    metas,
                    next_id,
                    roots,
                );
            }
            Node::Use { .. } | Node::Children { .. } => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_element(
        &self,
        tag: &str,
        positional: &[Expr],
        attrs: &[Attr],
        children: &[Node],
        parent: Option<NodeKey>,
        locals: &BTreeMap<String, JsonValue>,
        ancestor_pe_none: bool,
        tree: &mut SimpleTree,
        metas: &mut HashMap<NodeKey, NodeMeta>,
        next_id: &mut u32,
        roots: &mut Vec<NodeKey>,
    ) {
        let env = EvalEnv {
            states: &self.states,
            resources: &self.resources,
            locals: locals.clone(),
        };
        let id = ViewId(*next_id);
        *next_id += 1;
        let resolved = resolve_element(id, tag, positional, attrs, ancestor_pe_none, &env);
        let pe_none = resolved.meta.pointer_events_none;

        let mut crossed = Vec::new();
        let key = tree.insert_local(parent, resolved.style, &mut crossed);

        if resolved.meta.kind == PaintKind::Text {
            let leaf = SharedTextLeaf {
                measurer: self.measurer.clone(),
                text: resolved.meta.text.clone().unwrap_or_default(),
                style: TextStyle {
                    font_size: resolved.meta.font_size,
                    font_weight: resolved.meta.font_weight,
                    font_variant_numeric: u8::from(resolved.meta.tabular_nums),
                },
            };
            let epoch = tree.epoch(key);
            let _ = tree.set_measured_leaf(key, epoch, Some(Rc::new(leaf)));
        } else if resolved.meta.kind == PaintKind::TextInput {
            let sample = resolved
                .meta
                .value
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(resolved.meta.placeholder.as_deref())
                .unwrap_or(" ");
            let leaf = SharedTextLeaf {
                measurer: self.measurer.clone(),
                text: sample.to_string(),
                style: TextStyle {
                    font_size: resolved.meta.font_size,
                    font_weight: resolved.meta.font_weight,
                    font_variant_numeric: 0,
                },
            };
            let epoch = tree.epoch(key);
            let _ = tree.set_measured_leaf(key, epoch, Some(Rc::new(leaf)));
        } else if resolved.meta.kind == PaintKind::Image {
            let epoch = tree.epoch(key);
            let fallback =
                LayoutUnit::saturating_from_f64(16.0, Rounding::Trunc).unwrap_or(LayoutUnit::ZERO);
            let _ = tree.set_measured_leaf(
                key,
                epoch,
                Some(Rc::new(LeafMetrics::fixed([fallback, fallback]))),
            );
        }

        if parent.is_none() {
            roots.push(key);
        }
        metas.insert(key, resolved.meta);

        for child in children {
            self.build_node(
                child,
                Some(key),
                locals,
                pe_none,
                tree,
                metas,
                next_id,
                roots,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: &str = r#"
shape Score
  points: number

component Hud
  resource s = exactSurface("arena") as shape Score
  action ping
    postMessage("ping", "arena")
  view
    canvas surface=arena() width="100%" height="100%"
      button press=ping testId="btn"
        text `Score: ${s.points}` testId="score"
"#;

    const V2: &str = r#"
shape Score
  points: number

component Hud
  resource s = exactSurface("arena") as shape Score
  action ping
    postMessage("pong", "arena")
  view
    canvas surface=arena() width="100%" height="100%"
      button press=ping testId="btn"
        text `V2 Score: ${s.points}` testId="score"
"#;

    #[test]
    fn hot_reload_replays_last_surface_record_and_keeps_live_ui_on_compile_error() {
        let mut ui =
            ContractSession::boot("arena", V1, Box::new(MonospaceMeasurer), [800.0, 600.0])
                .unwrap();
        assert!(ui.set_world_record(r#"{"points":42}"#).unwrap());
        let nodes = ui.layout().unwrap();
        let score = nodes
            .iter()
            .find(|n| n.test_id.as_deref() == Some("score"))
            .unwrap();
        assert_eq!(score.text.as_deref(), Some("Score: 42"));
        let btn = nodes
            .iter()
            .find(|n| n.test_id.as_deref() == Some("btn"))
            .unwrap()
            .id;
        assert_eq!(ui.press(btn).unwrap(), vec!["ping"]);

        // Invalid edit keeps V1 running intact.
        assert!(ui
            .reload(
                "component Broken\n  view\n    ???",
                Box::new(MonospaceMeasurer)
            )
            .is_err());
        let still_v1 = ui.layout().unwrap();
        assert_eq!(
            still_v1
                .iter()
                .find(|n| n.test_id.as_deref() == Some("score"))
                .unwrap()
                .text
                .as_deref(),
            Some("Score: 42")
        );

        // Valid edit hot-reloads V2 and replays {"points":42} immediately!
        ui.reload(V2, Box::new(MonospaceMeasurer)).unwrap();
        let nodes_v2 = ui.layout().unwrap();
        assert_eq!(
            nodes_v2
                .iter()
                .find(|n| n.test_id.as_deref() == Some("score"))
                .unwrap()
                .text
                .as_deref(),
            Some("V2 Score: 42")
        );
        let btn_v2 = nodes_v2
            .iter()
            .find(|n| n.test_id.as_deref() == Some("btn"))
            .unwrap()
            .id;
        assert_eq!(ui.press(btn_v2).unwrap(), vec!["pong"]);
    }

    #[cfg(feature = "dev-hot-reload")]
    #[test]
    fn contract_ui_executes_typescript_data_sources_natively_on_ibex3() {
        const CONTRACT_TS: &str = r#"
shape Score
  points: number

shape Rank
  tier: string
  doubled: number

component Hud
  resource s = exactSurface("arena") as shape Score
  resource rank = computeRank(s.points) as shape Rank
  view
    canvas surface=arena() width="100%" height="100%"
      text `${rank.tier}: ${rank.doubled}` testId="rank"
"#;
        const TS_MODULE: &str = r#"
export function computeRank(points: number) {
    const tier = points >= 50 ? "Gold" : "Bronze";
    return { tier, doubled: points * 2 };
}
"#;
        let mut ui = ContractSession::boot_with_js(
            "arena",
            CONTRACT_TS,
            TS_MODULE,
            Box::new(MonospaceMeasurer),
            [800.0, 600.0],
        )
        .expect("Contract UI + TypeScript data source boots on pure-Rust ibex3");

        let nodes0 = ui.layout().unwrap();
        let rank0 = nodes0
            .iter()
            .find(|n| n.test_id.as_deref() == Some("rank"))
            .unwrap();
        assert_eq!(rank0.text.as_deref(), Some("Bronze: 0"));

        assert!(ui.set_world_record(r#"{"points":75}"#).unwrap());
        let nodes1 = ui.layout().unwrap();
        let rank1 = nodes1
            .iter()
            .find(|n| n.test_id.as_deref() == Some("rank"))
            .unwrap();
        assert_eq!(rank1.text.as_deref(), Some("Gold: 150"));
    }
}
