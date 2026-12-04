//! Host-neutral Exact Contract UI session over `exactSurface(<surface>)` and
//! `postMessage(text, <surface>)`: compiles and bakes a `.contract` file, boots
//! [`exact_runner::Runner`] with [`exact_kernel::Kernel`], lays out the UI tree,
//! projects paintable nodes for the platform view host, and supports in-place
//! `.contract` hot-reload while preserving the latest world surface record.
#![forbid(unsafe_code)]

use exact_js_api::EngineConfig;
use exact_js_ibex::{signatures_from_plan, IbexRuntime};
use exact_js_ibex_compile::compile_module;
use exact_kernel::{
    Color, Dimension, Kernel, NodeType, Offer, PointerEvents, PropId, TextMeasurer, ViewId,
};
use exact_plan::{EventKind, Value};
use exact_runner::{ControlValue, DataError, DataSource, Event, Runner};

enum SessionData {
    None,
    Ibex(Box<IbexRuntime>),
}

impl DataSource for SessionData {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        match self {
            SessionData::None => Err(DataError::UnknownSource(source.to_string())),
            SessionData::Ibex(rt) => rt
                .call(source, args)
                .map_err(|err| DataError::Unavailable(err.to_string())),
        }
    }
    fn ready(&self) -> bool {
        matches!(self, SessionData::Ibex(_))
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

fn color_rgba(c: Color) -> [f32; 4] {
    let v = c.0;
    let r = ((v >> 24) & 0xff) as f32 / 255.0;
    let g = ((v >> 16) & 0xff) as f32 / 255.0;
    let b = ((v >> 8) & 0xff) as f32 / 255.0;
    let a = (v & 0xff) as f32 / 255.0;
    [r, g, b, a]
}

fn dimension_points(dim: &Dimension) -> f32 {
    match dim {
        Dimension::Points(v) => *v,
        _ => 0.0,
    }
}

fn compile_runner(
    source: &str,
    js_source: Option<&str>,
    measurer: Box<dyn TextMeasurer>,
) -> Result<Runner<SessionData>, String> {
    let compiled = contract::compile(source).map_err(|e| format!("contract compile: {e}"))?;
    let (bake_data, live_data) = match js_source {
        Some(js) => {
            let sigs =
                signatures_from_plan(&compiled).map_err(|e| format!("ibex signatures: {e}"))?;
            let module = compile_module("app.ts", js).map_err(|e| format!("ibex compile: {e}"))?;
            let bake = IbexRuntime::from_bytecode(
                "app.ts",
                module.bytes.clone(),
                sigs.clone(),
                EngineConfig::default(),
            )
            .map_err(|e| format!("ibex bake runtime: {e}"))?;
            let live =
                IbexRuntime::from_bytecode("app.ts", module.bytes, sigs, EngineConfig::default())
                    .map_err(|e| format!("ibex runtime: {e}"))?;
            (
                SessionData::Ibex(Box::new(bake)),
                SessionData::Ibex(Box::new(live)),
            )
        }
        None => (SessionData::None, SessionData::None),
    };
    let baked = contract::bake(compiled, bake_data).map_err(|e| format!("contract bake: {e}"))?;
    let kernel = Kernel::new(measurer);
    let mut runner = Runner::boot(baked, live_data, kernel, Default::default(), "/")
        .map_err(|e| format!("contract boot: {e:?}"))?;
    let _ = runner.take_commands();
    Ok(runner)
}

/// Live Exact Contract session bound to one named game surface (e.g. `"world"`),
/// optionally backed by pure-Rust `ibex3` TypeScript/JS data sources (zero Hermes).
pub struct ContractSession {
    surface_name: String,
    runner: Runner<SessionData>,
    viewport: [f32; 2],
    last_record: Option<String>,
    js_source: Option<String>,
}

impl ContractSession {
    /// Compiles and bakes `source` and boots the Contract runner bound to `surface_name`.
    pub fn boot(
        surface_name: impl Into<String>,
        source: &str,
        measurer: Box<dyn TextMeasurer>,
        viewport: [f32; 2],
    ) -> Result<Self, String> {
        let runner = compile_runner(source, None, measurer)?;
        Ok(Self {
            surface_name: surface_name.into(),
            runner,
            viewport,
            last_record: None,
            js_source: None,
        })
    }

    /// Compiles `source` alongside TypeScript/ES data module `js_source` executed
    /// natively on Exact's pure-Rust `ibex3` VM (replaces Hermes on iOS/macOS).
    pub fn boot_with_js(
        surface_name: impl Into<String>,
        source: &str,
        js_source: &str,
        measurer: Box<dyn TextMeasurer>,
        viewport: [f32; 2],
    ) -> Result<Self, String> {
        let runner = compile_runner(source, Some(js_source), measurer)?;
        Ok(Self {
            surface_name: surface_name.into(),
            runner,
            viewport,
            last_record: None,
            js_source: Some(js_source.to_string()),
        })
    }

    /// Hot-reloads `source` in place without restarting the underlying game world.
    /// If compilation or baking fails, the previous live UI remains untouched.
    pub fn reload(&mut self, source: &str, measurer: Box<dyn TextMeasurer>) -> Result<(), String> {
        let mut next = compile_runner(source, self.js_source.as_deref(), measurer)?;
        if let Some(json) = self.last_record.as_deref() {
            let _ = next.set_surface_record(&self.surface_name, Some(json));
            let _ = next.take_commands();
        }
        self.runner = next;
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
    /// Returns `true` if a Contract commit changed UI state.
    pub fn set_world_record(&mut self, json: &str) -> Result<bool, String> {
        self.last_record = Some(json.to_string());
        self.runner
            .set_surface_record(&self.surface_name, Some(json))
            .map(|receipt| receipt.is_some())
            .map_err(|e| format!("surface record refused: {e:?}"))
    }

    fn drain_posts(&mut self) -> Vec<String> {
        let mut posts = Vec::new();
        for cmd in self.runner.take_commands() {
            if cmd.name == "postMessage" && cmd.args.len() == 2 {
                let target = cmd.args[1].as_str();
                if target == Some(self.surface_name.as_str()) {
                    if let Some(text) = cmd.args[0].as_str() {
                        posts.push(text.to_string());
                    }
                }
            }
        }
        posts
    }

    /// Dispatches a press on `view_id` and returns every `postMessage(text, surface)`
    /// command emitted by the accepted Contract turn, in order.
    pub fn press(&mut self, view_id: ViewId) -> Result<Vec<String>, String> {
        self.runner
            .dispatch(view_id, Event::Press)
            .map_err(|e| format!("press dispatch refused: {e:?}"))?;
        Ok(self.drain_posts())
    }

    /// Dispatches live text input (`Event::Input`) on a `TextInput` node.
    pub fn input_text(&mut self, view_id: ViewId, text: String) -> Result<Vec<String>, String> {
        self.runner
            .dispatch(view_id, Event::Input(ControlValue::Text(text)))
            .map_err(|e| format!("input dispatch refused: {e:?}"))?;
        Ok(self.drain_posts())
    }

    /// Dispatches committed text change (`Event::Change`) on a `TextInput` node.
    pub fn change_text(&mut self, view_id: ViewId, text: String) -> Result<Vec<String>, String> {
        self.runner
            .dispatch(view_id, Event::Change(ControlValue::Text(text)))
            .map_err(|e| format!("change dispatch refused: {e:?}"))?;
        Ok(self.drain_posts())
    }

    /// Lays out the current Contract view tree for the viewport and returns
    /// every visible paint node in front-to-back paint order (bottom first).
    pub fn layout(&mut self) -> Result<Vec<PaintNode>, String> {
        let [w, h] = self.viewport;
        let offer = Offer::definite(w, h);
        let roots = self.runner.roots();
        for &root in &roots {
            self.runner
                .kernel_mut()
                .compute_layout(root, offer)
                .map_err(|e| format!("layout failed: {e:?}"))?;
        }
        let mut out = Vec::new();
        for root in roots {
            self.collect_node(root, false, None, out.as_mut());
        }
        Ok(out)
    }

    fn collect_node(
        &self,
        id: ViewId,
        ancestor_pe_none: bool,
        scroll_ctx: Option<(ViewId, [f32; 2])>,
        out: &mut Vec<PaintNode>,
    ) {
        let kernel = self.runner.kernel();
        let Some(node) = kernel.node(id) else {
            return;
        };
        let handlers = self.runner.handlers_of(id);
        let has_press = handlers.contains(&EventKind::Press);
        let kind = match node.node_type {
            NodeType::Canvas => PaintKind::Canvas,
            NodeType::Text => PaintKind::Text,
            NodeType::ScrollView => PaintKind::ScrollView,
            NodeType::TextInput => PaintKind::TextInput,
            NodeType::Image => PaintKind::Image,
            NodeType::Pressable | NodeType::Control => PaintKind::Button,
            _ if has_press => PaintKind::Button,
            _ => PaintKind::Box,
        };
        let pe_none = match node.style.pointer_events {
            PointerEvents::None => true,
            PointerEvents::Auto => {
                kind == PaintKind::Canvas
                    || (ancestor_pe_none
                        && node.style.background_color.is_none()
                        && !has_press
                        && !matches!(kind, PaintKind::ScrollView | PaintKind::TextInput))
            }
            _ => false,
        };

        let bg = node
            .style
            .background_color
            .map(|c| color_rgba(c.resolve(true)))
            .filter(|c| c[3] > 0.001);

        let border_width = node
            .style
            .border_width_top
            .max(node.style.border_width_left)
            .max(node.style.border_width_right)
            .max(node.style.border_width_bottom);
        let border_color = if border_width > 0.0 {
            node.style
                .border_color_top
                .or(node.style.border_color_left)
                .map(|c| color_rgba(c.resolve(true)))
                .filter(|c| c[3] > 0.001)
        } else {
            None
        };
        let radius = dimension_points(&node.style.border_radius_top_left);
        let opacity = if node.style.opacity.is_finite() {
            node.style.opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };

        let text_style = node.text_style();
        let text_color = color_rgba(node.text_color().resolve(true));
        let text = if kind == PaintKind::Text {
            let runs = node.text_runs();
            let mut s = String::new();
            for run in runs {
                s.push_str(&run.text);
            }
            if s.is_empty() {
                node.props.str(PropId::Text).map(str::to_string)
            } else {
                Some(s)
            }
        } else {
            None
        };
        let value = if kind == PaintKind::TextInput {
            Some(node.props.str(PropId::Value).unwrap_or("").to_string())
        } else {
            None
        };
        let placeholder = if kind == PaintKind::TextInput {
            node.props.str(PropId::Placeholder).map(str::to_string)
        } else {
            None
        };
        let image_source = if kind == PaintKind::Image {
            node.props.str(PropId::ImageSource).map(str::to_string)
        } else {
            None
        };
        let test_id = node.props.str(PropId::TestId).map(str::to_string);

        let frame = [
            node.frame.x,
            node.frame.y,
            node.frame.width,
            node.frame.height,
        ];
        let (scroll_parent, local_frame) = match scroll_ctx {
            Some((pid, [ox, oy])) => (
                Some(pid),
                [frame[0] - ox, frame[1] - oy, frame[2], frame[3]],
            ),
            None => (None, frame),
        };
        let content_size = [node.content.0, node.content.1];
        let tabular_nums = text_style.font_variant_numeric != 0;

        out.push(PaintNode {
            id,
            kind,
            frame,
            local_frame,
            scroll_parent,
            content_size,
            bg,
            border_color,
            border_width,
            radius,
            opacity,
            pointer_events_none: pe_none,
            test_id,
            text,
            value,
            placeholder,
            image_source,
            text_color,
            font_size: text_style.font_size.max(8.0),
            font_weight: text_style.font_weight,
            tabular_nums,
        });

        let next_scroll = if kind == PaintKind::ScrollView {
            Some((id, [frame[0], frame[1]]))
        } else {
            scroll_ctx
        };
        let children = node.children();
        for child in children {
            self.collect_node(child, pe_none, next_scroll, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_kernel::MonospaceMeasurer;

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
        let mut ui = ContractSession::boot(
            "arena",
            V1,
            Box::new(MonospaceMeasurer::default()),
            [800.0, 600.0],
        )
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
                Box::new(MonospaceMeasurer::default())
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
        ui.reload(V2, Box::new(MonospaceMeasurer::default()))
            .unwrap();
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
            Box::new(MonospaceMeasurer::default()),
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
