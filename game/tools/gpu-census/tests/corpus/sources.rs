use super::{Census, Module};
use std::collections::{BTreeMap, BTreeSet};

/// A model catalogue allocates payloads before effects register the atmosphere.
/// For source attribution, match the sweep's WGSL with only that index omitted.
fn atmosphere_recipe(text: &str) -> Option<(&str, &str)> {
    let (before, declaration) = text.split_once("\nconst LIT_ATMO: u32 = ")?;
    let (index, after) = declaration.split_once("u;\n")?;
    index.parse::<u32>().ok()?;
    Some((before, after))
}

#[test]
fn atmosphere_attribution_ignores_only_its_index() {
    let sweep = "\nconst LIT_ATMO: u32 = 2u;\nfn effects() {}";
    let catalogue = "\nconst LIT_ATMO: u32 = 123u;\nfn effects() {}";
    let changed = "\nconst LIT_ATMO: u32 = 123u;\nfn other_effects() {}";
    assert!(atmosphere_recipe(sweep).is_some());
    assert_eq!(atmosphere_recipe(sweep), atmosphere_recipe(catalogue));
    assert_ne!(atmosphere_recipe(sweep), atmosphere_recipe(changed));
}

pub fn effects_recipes(census: &Census) -> BTreeMap<(&str, &str), &str> {
    census
        .0
        .values()
        .filter_map(|m| {
            let case = m.cases.iter().find_map(|s| {
                s.strip_prefix("solids-")
                    .filter(|s| s.ends_with("-effects"))
            })?;
            Some((
                atmosphere_recipe(&m.text).expect("effects atmosphere index"),
                case,
            ))
        })
        .collect()
}

/// Paths below game/ that supply the WGSL or assemble the selected pieces.
pub fn paths(m: &Module, effects: &BTreeMap<(&str, &str), &str>) -> String {
    let mut paths = BTreeSet::new();
    if m.renderers.contains("pixel-clear") {
        return "render-core/src/pixel.rs".into();
    }
    paths.extend(["render-core/src/shader.rs", "math/src/mix.rs"]);
    for name in &m.renderers {
        match name.as_str() {
            "meshes" => {
                paths.insert("mesh/src/lib.rs");
            }
            "post" => {
                paths.extend(["post/src/lib.rs", "render-core/src/snippet.rs"]);
                if m.variants
                    .values()
                    .any(|v| v.entry(v.desc.vertex_entry) == "bloom_vertex")
                {
                    paths.extend([
                        "post/src/bloom.rs",
                        "post/src/bloom.wgsl",
                        "post/src/steps.rs",
                    ]);
                }
                if m.text
                    .lines()
                    .any(|line| line.starts_with("fn post_") && line.contains("_ao_world("))
                {
                    paths.extend(["post/src/ao.rs", "post/src/ao.wgsl"]);
                }
            }
            "particles3d" => {
                paths.extend([
                    "3d/src/particles.rs",
                    "3d/src/particles.wgsl",
                    "3d/src/text.rs",
                    "render-core/src/time.rs",
                ]);
            }
            "sprites" | "tiles" => {
                paths.extend(["2d/src/lib.rs", "2d/src/shader.rs"]);
                if name == "tiles" {
                    paths.insert("tiles/src/picture.rs");
                }
                for case in &m.cases {
                    // Kept glyph dimensions come from Easel's catalogue alongside its text stage.
                    let flags = if case == "easel" {
                        4
                    } else if let Some(bits) = case.strip_prefix("sprites-") {
                        u8::from_str_radix(bits.split('-').next().unwrap(), 16).unwrap()
                    } else {
                        continue;
                    };
                    for (bit, path) in [
                        (1, "2d/src/shapes.rs"),
                        (2, "2d/src/numbers.rs"),
                        (4, "2d/src/text.rs"),
                        (8, "2d/src/pixel.rs"),
                    ] {
                        if flags & bit != 0 {
                            paths.insert(path);
                        }
                    }
                }
                let entries = m.variants.values().map(|v| v.entry(v.desc.vertex_entry));
                if entries.clone().any(|e| e == "particle_vertex") {
                    paths.extend([
                        "2d/src/particles.rs",
                        "fx/src/lib.rs",
                        "fx/src/definition.rs",
                        "fx/src/minify.rs",
                        "core/src/sampling.rs",
                        "render-core/src/time.rs",
                    ]);
                }
                let arrays = m.variants.values().any(|v| {
                    v.layouts
                        .values()
                        .flat_map(|l| l.groups.iter())
                        .flatten()
                        .any(|b| b.kind == exact_gpu_device::BindingKind::TextureArray)
                });
                if arrays
                    || m.cases
                        .iter()
                        .any(|c| c.starts_with("sprites-") && c.split('-').nth(2) == Some("4"))
                {
                    paths.extend(["2d/src/layers.rs", "2d/src/pictures.rs"]);
                }
            }
            "solids" => {
                paths.extend(["3d/src/producer.rs", "3d/src/lit.wgsl", "3d/src/text.rs"]);
                let c = m
                    .cases
                    .iter()
                    .find_map(|s| s.strip_prefix("solids-"))
                    .or_else(|| {
                        atmosphere_recipe(&m.text).and_then(|key| effects.get(&key).copied())
                    })
                    .unwrap_or_else(|| panic!("unclassified solids recipe in {:?}", m.cases));
                let recipe = c.strip_suffix("-effects");
                if recipe.is_some() {
                    paths.extend([
                        "3d/src/effects.rs",
                        "3d/src/effects.wgsl",
                        "render-core/src/time.rs",
                    ]);
                }
                let c = recipe.unwrap_or(c);
                let c = if let Some(base) = c.strip_suffix("-socketed") {
                    paths.extend(["3d/src/socket_draw.rs", "3d/src/sockets.wgsl"]);
                    base
                } else {
                    c
                };
                let c = c.strip_suffix("-animated").unwrap_or(c);
                if m.variants
                    .values()
                    .any(|v| v.entry(v.desc.vertex_entry) == "animated_vertex")
                {
                    paths.extend(["3d/src/animate_draw.rs", "3d/src/animate.wgsl"]);
                }
                let v = c
                    .split('-')
                    .map(|n| n.parse::<u8>().unwrap())
                    .collect::<Vec<_>>();
                if v[0] > 0 {
                    paths.extend(["3d/src/cascade.rs", "3d/src/shadow.wgsl"]);
                }
                if v[1] > 0 {
                    paths.extend(["3d/src/lamps.rs", "3d/src/clusters.wgsl"]);
                }
                if matches!(v[2], 1 | 2) {
                    paths.extend(["3d/src/panes.rs", "3d/src/pane.wgsl"]);
                }
                if v[2] == 2 {
                    paths.extend([
                        "3d/src/model_draw.rs",
                        "3d/src/model.wgsl",
                        "3d/src/model_sampling.wgsl",
                    ]);
                }
                if v.get(3) == Some(&1) {
                    paths.extend(["3d/src/glow.rs", "core/src/sampling.rs"]);
                }
            }
            other => panic!("identify shader sources for {other}"),
        }
    }
    paths.into_iter().collect::<Vec<_>>().join("+")
}
