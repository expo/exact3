use super::Module;
use std::collections::BTreeSet;

/// Paths below game/ that supply the WGSL or assemble the selected pieces.
pub fn paths(m: &Module) -> String {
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
                // Each built-in solids text is also observed in the exhaustive public-constructor sweep.
                let c = m
                    .cases
                    .iter()
                    .find_map(|s| s.strip_prefix("solids-"))
                    .expect("unclassified solids recipe");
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
                if v[2] > 0 {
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
