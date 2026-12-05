//! What the walk reads of a state, and the key it merges states by.
//!
//! The session's checkpoint digests its journal: the inputs from launch, with node ids. That
//! names a path, not a state: two paths to one state have two checkpoints. The walk's key is
//! drawn from the state instead, and is independent of node ids, generations, visit ids,
//! tickets and the order of writes: the URL; the router's entries by order and URL; each
//! state path's last written value but the router's; the outstanding requests as a set; and
//! the shown tree in reading order, each node by depth, kind, flags, role, label and text.
//! It is not shown to determine the engine's state (a resource's kept answer is not in it),
//! so merging by it is not sound (LLP 1172.024 V2).
use exact_core_engine::{CoreEngine, DataPath};
use exact_plan::Plan;
use exact_scene as core;
use exact_scene_images as images;
use std::collections::BTreeMap;

/// Outstanding HTTP work by ticket: method, URL, target and body.
pub type Work = BTreeMap<u64, (String, String, String, Vec<u8>)>;

/// A control in reading order: its node, its role, and its accessible name.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub node: u32,
    pub role: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observed {
    pub key: u64,
    pub url: String,
    /// The route the scene's entry at the state's URL names, the router's top: its position in
    /// the plan's routes table plus one.
    pub route: Option<u32>,
    pub controls: Vec<Control>,
    /// The controls a press reaches: pressable, enabled and not covered.
    pub presses: Vec<u32>,
    /// The lists and scroll views a scroll reaches: not covered.
    pub scrolls: Vec<u32>,
    /// A refusal leaves the URL, with neither a scene route nor offered controls.
    pub unread: Option<String>,
}

/// The plan selects the reader once for every fork of the walk.
#[derive(Clone, Copy)]
pub enum Schema {
    Core,
    Images,
}

impl Schema {
    pub fn of(plan: &Plan) -> Self {
        if plan.nodes.iter().any(|node| node.node_type == exact_scene_schema::NodeType::Image as u8)
        {
            Self::Images
        } else {
            Self::Core
        }
    }

    pub fn read<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>(
        self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    ) -> Result<Snapshot, String>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let tables = engine.walk()?.ok_or("the app has no root")?;
        let revision = core::Producer::new(1, 1)?.next(tables)?;
        let revision = revision.ok_or("the scene published nothing")?;
        match self {
            Self::Core => {
                let mut shown = core::Snapshot::default();
                shown.apply(&revision)?;
                Ok(Snapshot::Core(shown))
            }
            Self::Images => {
                let mut value = serde_json::to_value(&revision).map_err(|e| e.to_string())?;
                if let Some(obj) = value.as_object_mut() {
                    if let Some(hdr) = obj.get_mut("header").and_then(|v| v.as_object_mut()) {
                        hdr.insert("schema".into(), serde_json::json!(images::SCHEMA));
                    }
                    for key in ["images", "imagery", "vectors", "vector_paint"] {
                        obj.entry(key).or_insert_with(|| serde_json::Value::Array(Vec::new()));
                    }
                }
                let mut image_rev: images::Revision =
                    serde_json::from_value(value).map_err(|e| e.to_string())?;
                let plan = engine.plan();
                for n in &mut image_rev.nodes {
                    if let Some(site) = engine.site_of(n.node) {
                        if plan.node(exact_plan::NodesId(site)).node_type
                            == exact_scene_schema::NodeType::Image as u8
                        {
                            n.kind = images::Kind::Image as u32;
                        }
                    }
                }
                let mut shown = images::Snapshot::default();
                shown.apply(&image_rev)?;
                Ok(Snapshot::Images(shown))
            }
        }
    }
}

pub enum Snapshot {
    Core(core::Snapshot),
    Images(images::Snapshot),
}

#[derive(Default)]
struct Surface {
    route: Option<u32>,
    controls: Vec<Control>,
    presses: Vec<u32>,
    scrolls: Vec<u32>,
    #[cfg(test)]
    reads: Reads,
}

#[cfg(test)]
#[derive(Debug, Default, PartialEq, Eq)]
struct Reads {
    entries: usize,
    nodes: usize,
    image_boxes: usize,
}

impl Snapshot {
    pub fn visible(&self) -> Vec<u32> {
        match self {
            Self::Core(shown) => {
                shown.reading_order().into_iter().filter(|&n| !shown.inert(n)).collect()
            }
            Self::Images(shown) => {
                shown.reading_order().into_iter().filter(|&n| !shown.inert(n)).collect()
            }
        }
    }

    fn project<const REVISIT: bool>(
        &self,
        url: &str,
        text: &mut String,
        scrollable: Vec<u32>,
        append_state: impl FnOnce(&mut String),
    ) -> Result<Surface, String> {
        let mut surface = Surface::default();
        let at = url.split('#').next().unwrap_or_default();
        // Both generated schemas expose the same readers over their own typed rows.
        macro_rules! read {
            ($shown:ident, $scene:ident, $image_kind:expr) => {{
                use $scene::{flag, Label, Text};
                for (entry, shown_url) in $shown.entries() {
                    #[cfg(test)]
                    {
                        surface.reads.entries += 1;
                    }
                    let (order, presentation) = (entry.order, entry.presentation);
                    *text += &format!("entry {order} {presentation} {shown_url} {}\n", entry.route);
                    if shown_url == at && entry.route != 0 {
                        surface.route = Some(entry.route);
                    }
                }
                append_state(text);
                surface.scrolls = scrollable.into_iter().filter(|&n| !$shown.inert(n)).collect();
                let order = $shown.all_reading_order();
                #[cfg(test)]
                let repeat = order.first().copied().filter(|_| REVISIT);
                let nodes = order.into_iter();
                #[cfg(test)]
                let nodes = nodes.chain(repeat);
                for node in nodes {
                    #[cfg(test)]
                    {
                        surface.reads.nodes += 1;
                    }
                    let n = $shown.item(node).ok_or("a node in reading order has no record")?.node;
                    let mut depth = 0;
                    let mut at = node;
                    while let Some(p) = $shown.parent(at) {
                        (depth, at) = (depth + 1, p);
                    }
                    let role = $shown.role(node).map(|r| format!("{r:?}").to_lowercase());
                    let role = role.unwrap_or_else(|| "absent".into());
                    let label = $shown.row::<Label>(node).map(|(_, l)| l.as_str());
                    let shows = $shown.row::<Text>(node).map(|(_, t)| t.as_str());
                    let inert = $shown.inert(node);
                    *text += &format!(
                        "node {depth} {} {} {role} {label:?} {shows:?} {inert}\n",
                        n.kind, n.flags
                    );
                    if Some(n.kind) == $image_kind {
                        #[cfg(test)]
                        {
                            surface.reads.image_boxes += 1;
                        }
                        // Its role and label above give the name or decorative mark.
                        let (x, y, w, h) = (n.x, n.y, n.width, n.height);
                        *text += &format!("image box {x} {y} {w} {h}\n");
                    }
                    if n.flags & (flag::PRESSABLE | flag::EDITABLE) == 0 || inert {
                        continue;
                    }
                    let name = $shown.name(node).unwrap_or_default();
                    surface.controls.push(Control { node, role, name });
                    if n.flags & flag::PRESSABLE != 0 && $shown.takes_input(node) {
                        surface.presses.push(node);
                    }
                }
            }};
        }
        match self {
            Self::Core(shown) => read!(shown, core, None),
            Self::Images(shown) => read!(shown, images, Some(images::Kind::Image as u32)),
        }
        Ok(surface)
    }
}

/// FNV-1a.
pub(crate) fn digest(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

pub fn observe(
    url: String,
    shown: Result<Snapshot, String>,
    writes: impl Iterator<Item = (String, String)>,
    work: Work,
    router: &str,
    scrollable: Vec<u32>,
) -> Result<Observed, String> {
    observe_with_provider(url, shown, writes, work, None, router, scrollable)
}

pub fn observe_with_provider(
    url: String,
    shown: Result<Snapshot, String>,
    writes: impl Iterator<Item = (String, String)>,
    work: Work,
    provider: Option<&[u8]>,
    router: &str,
    scrollable: Vec<u32>,
) -> Result<Observed, String> {
    let mut text = format!("url {url}\n");
    let append_state = |text: &mut String| {
        // The router's value names visits by id, which the key does not depend on: the entries
        // above stand for it.
        let mut state = BTreeMap::new();
        state.extend(writes);
        state.remove(router);
        for (slot, value) in &state {
            *text += &format!("write {slot} = {value}\n");
        }
        let mut work: Vec<_> = work.into_values().collect();
        work.sort();
        for (method, url, target, body) in work {
            *text += &format!("work {method} {url} for {target} {body:?}\n");
        }
        if let Some(provider) = provider {
            *text += &format!("provider {provider:?}\n");
        }
    };
    let (surface, unread) = match shown {
        Ok(shown) => {
            text += "unread false\n";
            (shown.project::<false>(&url, &mut text, scrollable, append_state)?, None)
        }
        Err(why) => {
            text += "unread true\n";
            append_state(&mut text);
            (Surface { scrolls: scrollable, ..Default::default() }, Some(why))
        }
    };
    let Surface { route, controls, presses, scrolls, .. } = surface;
    let key = digest(text.as_bytes());
    Ok(Observed { key, url, route, controls, presses, scrolls, unread })
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod tests;
