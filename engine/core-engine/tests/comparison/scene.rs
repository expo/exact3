use exact_scene::{Rows, Side, Snapshot};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Identities(BTreeMap<u32, u32>);

impl Identities {
    fn see(&mut self, id: u32) {
        let next = self.0.len() as u32 + 1;
        self.0.entry(id).or_insert(next);
    }

    pub fn get(&self, id: u32) -> u32 {
        self.0.get(&id).copied().unwrap_or(0)
    }

    pub fn map(&self) -> BTreeMap<u32, u32> {
        self.0.clone()
    }
}

type Fields = BTreeMap<(u32, String), Value>;

#[derive(PartialEq)]
pub struct Scene {
    pub count: usize,
    pub geometry: Fields,
    pub properties: Fields,
}

impl Scene {
    pub fn read(snapshot: &Snapshot, identities: &mut Identities) -> Self {
        let tables = snapshot.tables();
        let mut pending: Vec<_> = tables.roots.iter().rev().copied().collect();
        while let Some(id) = pending.pop() {
            identities.see(id);
            pending.extend(
                snapshot
                    .item(id)
                    .expect("applied live node")
                    .children
                    .iter()
                    .rev()
                    .copied(),
            );
        }
        let mut scene = Self {
            count: tables.items.len(),
            geometry: Fields::new(),
            properties: Fields::new(),
        };
        let ids = |ids: Vec<u32>| {
            ids.into_iter()
                .map(|id| identities.get(id))
                .collect::<Vec<_>>()
        };
        scene
            .properties
            .insert((0, "roots".into()), serde_json::json!(ids(tables.roots)));
        for item in tables.items {
            let exact_scene::Node {
                node,
                generation,
                kind,
                flags,
                x,
                y,
                width,
                height,
                // Snapshot::tables gives the decoded children separately.
                children_count: _,
                children_offset: _,
            } = item.node;
            let node = identities.get(node);
            for (name, value) in [("generation", generation), ("kind", kind), ("flags", flags)] {
                scene.properties.insert((node, name.into()), value.into());
            }
            scene.properties.insert(
                (node, "children".into()),
                serde_json::json!(ids(item.children)),
            );
            for (name, value) in [("x", x), ("y", y), ("width", width), ("height", height)] {
                scene.geometry.insert((node, name.into()), value.into());
            }
        }
        let sides = tables.sides;
        let scene_ref = &mut scene;
        {
            let scene = &mut *scene_ref;
            include!(concat!(env!("OUT_DIR"), "/sides_visit.rs"));
        }
        scene
    }

    /// The nodes that are not containers: each text and field, whose size the host
    /// measured.
    pub fn measured(&self) -> usize {
        let leaf = |((_, name), kind): &(&(u32, String), &Value)| name == "kind" && **kind != 0;
        self.properties.iter().filter(leaf).count()
    }

    /// The first property that differs; the failure tests that include this file ask for
    /// none.
    #[allow(dead_code)]
    pub fn first_difference(&self, reference: &Self) -> Option<String> {
        self.differences(reference).into_iter().next()
    }

    /// Every property that differs, in key order.
    pub fn differences(&self, reference: &Self) -> Vec<String> {
        fields(&self.properties, &reference.properties)
    }
}

fn add<R: Side + Serialize>(scene: &mut Scene, identities: &Identities, rows: Rows<R>) {
    for (key, (row, text)) in rows {
        let (node, name) = if R::BY_NODE {
            let node = identities.get(key as u32);
            assert_ne!(node, 0, "{} row has no retained node", R::TABLE.name());
            (node, R::TABLE.name().to_owned())
        } else {
            (0, format!("{}[{key}]", R::TABLE.name()))
        };
        let mut record = serde_json::to_value(row).unwrap();
        let dimensions: &[&str] = match R::TABLE.name() {
            "TextStyle" => &["baseline"],
            "ClipRect" => &["x", "y", "width", "height"],
            _ => &[],
        };
        for &field in dimensions {
            // Typography adds baseline to the extended record only.
            let Some(measurement) = record.as_object_mut().unwrap().remove(field) else {
                continue;
            };
            let label = if field == "baseline" {
                "text baseline".into()
            } else {
                format!("clip {field}")
            };
            scene.geometry.insert((node, label), measurement);
        }
        let references: &[&str] = match R::TABLE.name() {
            "Chrome" => &["node", "header", "scroll"],
            _ => &["node", "outlet"],
        };
        for &field in references {
            if let Some(value) = record.get_mut(field) {
                let id = u32::try_from(value.as_u64().unwrap()).unwrap();
                let normalized = identities.get(id);
                assert!(
                    id == 0 || normalized != 0,
                    "{}.{field} has no retained node",
                    R::TABLE.name()
                );
                *value = normalized.into();
            }
        }
        scene
            .properties
            .insert((node, name), serde_json::json!([record, text]));
    }
}

fn fields(core: &Fields, reference: &Fields) -> Vec<String> {
    // Compare the keys as well as the values so added and missing fields both count.
    let keys: std::collections::BTreeSet<_> = core
        .keys()
        .chain(reference.keys())
        .filter(|key| core.get(*key) != reference.get(*key))
        .collect();
    keys.into_iter()
        .map(|key @ (node, property)| {
            if matches!(property.as_str(), "Paint" | "TextColour") {
                // Keep exact side-row equality and name the first differing component.
                let record = |v: &Value| v.get(0)?.as_object().cloned();
                if let Some((a, b)) = core
                    .get(key)
                    .and_then(record)
                    .zip(reference.get(key).and_then(record))
                {
                    if let Some(k) = a.keys().find(|k| a.get(*k) != b.get(*k)) {
                        return format!(
                            "node {node} {property}.{k}: core {}, interim {}",
                            shown(a.get(k)),
                            shown(b.get(k))
                        );
                    }
                }
            }
            format!(
                "node {node} {property}: core {}, interim {}",
                shown(core.get(key)),
                shown(reference.get(key)),
            )
        })
        .collect()
}

fn shown(value: Option<&Value>) -> String {
    value.map_or_else(|| "<absent>".into(), ToString::to_string)
}
