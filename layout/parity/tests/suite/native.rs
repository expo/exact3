//! The native inputs retained by the kernel browser-test ports.
use super::super::{style::unit, Node};
use exact_layout::*;
use exact_scene_schema::{controls::ControlKind, NodeType, PropId};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug)]
pub(crate) enum PropValue {
    Str(String),
    Int(i64),
}

impl From<String> for PropValue {
    fn from(s: String) -> Self {
        Self::Str(s)
    }
}

impl PropValue {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
    fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct PropList(BTreeMap<PropId, PropValue>);

impl PropList {
    pub(crate) fn set(&mut self, id: PropId, value: PropValue) {
        self.0.insert(id, value);
    }
    pub(crate) fn get(&self, id: PropId) -> Option<&PropValue> {
        self.0.get(&id)
    }
    pub(crate) fn str(&self, id: PropId) -> Option<&str> {
        self.0.get(&id).and_then(PropValue::as_str)
    }
}

fn control_default_size(kind: ControlKind, em: f32) -> (f32, f32) {
    use exact_style_api::metric;
    let look = |index| exact_style_api::css::metrics::length(index, em, em).unwrap_or(0.0);
    match kind {
        ControlKind::Checkbox | ControlKind::Radio => {
            (look(metric::MARK_SIZE), look(metric::MARK_SIZE))
        }
        ControlKind::Switch => (look(metric::SWITCH_WIDTH), look(metric::SWITCH_HEIGHT)),
        ControlKind::File => (347.0, 25.0),
        ControlKind::Select => (46.0, 36.0),
        ControlKind::Range => (129.0, look(metric::RANGE_HEIGHT)),
        ControlKind::Date => (164.0, 36.0),
        ControlKind::Time => (131.796_88, 36.0),
        ControlKind::DateTimeLocal => (247.0, 36.0),
        ControlKind::Button => (64.0, 34.0),
        ControlKind::Progress => (20.0, 20.0),
        ControlKind::ProgressBar => (160.0, 16.0),
    }
}

#[derive(Default, serde::Deserialize)]
pub struct Native {
    pub host_block: Option<String>,
    pub intrinsic: Option<[f32; 2]>,
    #[serde(default)]
    props: Vec<String>,
}

impl Native {
    pub fn is_link(&self) -> bool {
        self.properties().str(PropId::Href).is_some()
    }

    pub(crate) fn properties(&self) -> PropList {
        let mut list = PropList::default();
        for field in &self.props {
            let (key, value) = field.split_once('=').unwrap();
            let prop = PropId::from_name(key).expect("recorded control property");
            let value =
                if let Some(s) = value.strip_prefix("Str(").and_then(|s| s.strip_suffix(')')) {
                    PropValue::from(serde_json::from_str::<String>(s).unwrap())
                } else {
                    PropValue::Int(
                        value
                            .strip_prefix("Int(")
                            .and_then(|s| s.strip_suffix(')'))
                            .unwrap()
                            .parse()
                            .unwrap(),
                    )
                };
            list.set(prop, value);
        }
        list
    }
}

/// The source admits zoom on an embedded viewport (LLP 1020.002 D6).
/// Absolute lengths live in its local CSS pixels, percentages in the offer.
pub fn embedded_zoom(node: &Node) -> Result<Option<f32>, &'static str> {
    if node.kind != "WebView" {
        return Ok(None);
    }
    let mut zoom = 1.;
    for value in node
        .css
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .filter_map(|(name, v)| (name.trim() == "zoom").then_some(v.trim()))
    {
        let factor = match value {
            "normal" => 1.,
            _ if value.ends_with('%') => {
                value
                    .trim_end_matches('%')
                    .parse::<f32>()
                    .map_err(|_| "zoom")?
                    / 100.
            }
            _ => value.parse::<f32>().map_err(|_| "zoom")?,
        };
        if !factor.is_finite() || factor < 0. {
            return Err("zoom");
        }
        zoom = if factor == 0. { 1. } else { factor };
    }
    Ok(Some(zoom))
}

#[derive(Default)]
pub struct Host {
    marks: HashMap<(u8, u32), [f32; 2]>,
}

impl Host {
    pub fn leaf(
        &mut self,
        n: &Node,
        data: &Native,
        style: &mut BoxStyle,
        em: f32,
        zoom: f32,
    ) -> Result<Option<Box<dyn MeasureLeaf>>, &'static str> {
        let ty = NodeType::from_name(&n.kind).unwrap();
        let declared = |key: &str| {
            n.css
                .split(';')
                .filter_map(|d| d.split_once(':'))
                .find_map(|(name, v)| (name == key).then_some(v))
        };
        let props = data.properties();
        let fixed = |size: [f32; 2]| LeafMetrics::fixed(size.map(unit));
        let leaf = match ty {
            NodeType::Control => {
                let has_value_or_start =
                    props.get(PropId::Value).is_some() || props.get(PropId::Start).is_some();
                let kind = ControlKind::of_fields(
                    ty,
                    props.str(PropId::Type),
                    props.str(PropId::AccessibilityRole),
                    has_value_or_start,
                )
                .unwrap();
                let native = declared("appearance") != Some("none");
                let mark = native
                    && matches!(
                        kind,
                        ControlKind::Checkbox | ControlKind::Radio | ControlKind::Switch
                    );
                let mark_key = (kind as u8, em.to_bits());
                if let Some(size) = data.intrinsic.filter(|_| mark) {
                    self.marks.insert(mark_key, size);
                }
                let size = data
                    .intrinsic
                    .or_else(|| mark.then(|| self.marks.get(&mark_key).copied()).flatten())
                    .unwrap_or_else(|| {
                        let (w, h) = control_default_size(kind, em);
                        [w, h]
                    });
                match kind {
                    ControlKind::Checkbox | ControlKind::Switch => {
                        style.box_sizing = BoxSizing::BorderBox;
                        if native {
                            style.padding = [LengthValue::Px(0.); 4];
                        }
                    }
                    ControlKind::Select
                    | ControlKind::Time
                    | ControlKind::Date
                    | ControlKind::DateTimeLocal
                        if native && declared("box-sizing").is_none() =>
                    {
                        style.box_sizing = BoxSizing::BorderBox
                    }
                    ControlKind::ProgressBar => {
                        style.leaf_sizing = LeafSizing::Block { em: [10, 1] };
                        for (a, key, v) in [(0, "width", 10. * em), (1, "height", em)] {
                            if declared(key).is_none() {
                                style.size[a] = LengthValue::Px(v);
                            }
                        }
                        if declared("box-sizing").is_none() {
                            style.box_sizing = BoxSizing::BorderBox;
                        }
                        if style.min_size[0] == LengthValue::Auto {
                            style.min_size[0] = LengthValue::Px(0.);
                        }
                    }
                    ControlKind::Range
                        if style.size[0].is_percentage()
                            && style.min_size[0] == LengthValue::Auto =>
                    {
                        style.min_size[0] = LengthValue::Px(0.)
                    }
                    _ => {}
                }
                fixed(size)
            }
            NodeType::TextInput => {
                let rows = (props.str(PropId::SemanticTag) == Some("textarea")).then(|| {
                    props
                        .get(PropId::Rows)
                        .and_then(PropValue::as_int)
                        .filter(|n| *n > 0)
                        .unwrap_or(2)
                });
                let centred = rows.is_none() && declared("appearance") != Some("none");
                return Ok(Some(Box::new(Field { rows, centred })));
            }
            NodeType::Pressable if props.str(PropId::Href).is_some() => return Ok(None),
            NodeType::Pressable => {
                exact_layout_block::configure_button_content(style)?;
                return Ok(None);
            }
            _ if ty.is_replaced() => {
                let default = ty.default_object_size();
                let (w, h) = default.map_or((0., 0.), |(s, _)| s);
                let size = data.intrinsic.unwrap_or([w, h]);
                let mut leaf = fixed(size.map(|v| v * zoom));
                let has_natural =
                    data.intrinsic.is_some() || default.is_some_and(|(_, natural)| natural);
                let view_box = props.str(PropId::ViewBox).map(|v| {
                    let dims: Vec<f64> = v.split_whitespace().map(|v| v.parse().unwrap()).collect();
                    (dims[2], dims[3])
                });
                let natural = view_box.or_else(|| {
                    (has_natural && size.iter().all(|&v| v > 0.))
                        .then(|| (f64::from(size[0]), f64::from(size[1])))
                });
                leaf.ratio = natural.map(|(w, h)| w / h);
                leaf.has_natural_size = has_natural;
                let ratio_from_host = leaf.ratio.is_some()
                    && declared("aspect-ratio").is_none_or(|v| {
                        v.split_whitespace().any(|word| word == "auto")
                            || style.aspect_ratio.is_none()
                    });
                // The computed ratio relates the sizing box in f32 components. Leave a
                // content-box ratio to the leaf where projecting it would change it.
                if ratio_from_host {
                    let exact = |v: f64| f64::from(v as f32) == v;
                    style.aspect_ratio = natural
                        .filter(|&(w, h)| {
                            style.box_sizing == BoxSizing::ContentBox && exact(w) && exact(h)
                        })
                        .map(|(w, h)| AspectRatio::new(w as f32, h as f32));
                }
                style.leaf_sizing = LeafSizing::Replaced { ratio_from_host };
                leaf
            }
            _ => return Ok(None),
        };
        Ok(Some(Box::new(leaf)))
    }
}

/// The kernel test's field measurer (`ChromeFieldMeasurer`): 200 by 19 for a
/// field, 178 by 38 for two rows of a textarea, its first baseline at 0.8 of
/// that height. A textarea's height scales with its rows as the kernel scales
/// the measurer's answer; a native single-line field draws its line centred in
/// its content box, so its baseline follows the height it is given.
struct Field {
    rows: Option<i64>,
    centred: bool,
}

impl MeasureLeaf for Field {
    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        let (line, natural) = match self.rows {
            Some(rows) => (38., [178., 38. * rows as f32 / 2.]),
            None => (19., [200., 19.]),
        };
        let mut reply = LeafMetrics::fixed(natural.map(unit));
        for (size, known) in reply.size.iter_mut().zip(known) {
            *size = known.unwrap_or(*size);
        }
        let offset = if self.centred {
            (reply.size[1].to_f64() as f32 - line) / 2.
        } else {
            0.
        };
        reply.baseline = Some(unit(line * 0.8 + offset));
        Ok(reply)
    }
}
