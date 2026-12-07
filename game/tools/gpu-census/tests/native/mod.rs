use crate::corpus::{Census, Module, hex, short};
use exact_gpu_bake::{SpirvValidator, bake_vulkan, translate_metal};
use exact_gpu_device::VertexLayout;
use exact_gpu_manifest::vertex_layouts_digest;
use std::{collections::BTreeMap, fs, path::PathBuf};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod depth_probe;

pub fn validator() -> SpirvValidator {
    SpirvValidator::open(std::env::var_os("EXACT_SPIRV_VAL").unwrap_or_else(|| "spirv-val".into()))
        .unwrap()
}
pub fn layouts(m: &Module) -> BTreeMap<[u8; 32], &[VertexLayout]> {
    m.variants
        .values()
        .map(|v| {
            (
                vertex_layouts_digest(&v.desc.vertices),
                v.desc.vertices.as_slice(),
            )
        })
        .collect()
}

pub fn interface(t: &exact_gpu_bake::MetalTranslation) -> String {
    format!("{:#?}\n{:#?}", t.reflection, t.stages)
}

pub fn bake(c: &Census) -> BTreeMap<String, String> {
    let mut rows = BTreeMap::new();
    let validator = validator();
    let output = std::env::var_os("EXACT_SHADER_OUTPUT").map(PathBuf::from);
    for (k, m) in &c.0 {
        let key = hex(k);
        let dir = output.as_ref().map(|p| p.join(&key));
        if let Some(d) = &dir {
            fs::create_dir_all(d).unwrap();
        }
        let layouts = layouts(m);
        let v = bake_vulkan(
            &m.text,
            &layouts.values().copied().collect::<Vec<_>>(),
            &validator,
        );
        let vk = match v {
            Ok(shader) => {
                if let Some(d) = &dir {
                    for (entry, words) in shader.reflection.entries.iter().zip(&shader.modules) {
                        let bytes = words
                            .iter()
                            .flat_map(|w| w.to_le_bytes())
                            .collect::<Vec<_>>();
                        fs::write(d.join(format!("{}.spv", entry.name)), bytes).unwrap();
                    }
                }
                format!("validated:{}", shader.modules.len())
            }
            Err(e) => failure(&e),
        };
        let (mut translated, mut refused) = (0, Vec::new());
        for (digest, layout) in layouts {
            match translate_metal(&m.text, layout) {
                Ok(t) => {
                    if let Some(d) = &dir {
                        let layout = hex(&digest);
                        for (stage, source) in t.stages.iter().zip(&t.sources) {
                            let name = format!("{layout}.{}.metal", stage.entry_wgsl);
                            fs::write(d.join(name), source).unwrap();
                        }
                        fs::write(d.join(format!("{}.interface", hex(&digest))), interface(&t))
                            .unwrap();
                    }
                    translated += 1;
                }
                Err(e) => refused.push(format!("{}={}", short(&digest), failure(&e))),
            }
        }
        let metal = std::iter::once(format!("translated:{translated}"))
            .chain(refused)
            .collect::<Vec<_>>();
        rows.insert(key, format!("{vk}\t{}", metal.join("|")));
        if let Some(d) = &dir {
            fs::write(d.join("module.wgsl"), &m.text).unwrap();
        }
    }
    rows
}
fn failure(e: &str) -> String {
    let class = if e.contains("spirv-val rejected") {
        "validation failed"
    } else {
        "refused"
    };
    format!(
        "{class}:{}",
        e.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

#[path = "../../fixtures/vulkan-validation.rs"]
mod vulkan_validation;
use vulkan_validation::is_unused_output_warning;

#[test]
fn seeded_command_pool_warning_is_refused() {
    let reset = "[ UNASSIGNED-BestPractices-vkCreateCommandPool-command-buffer-reset ]";
    let unused = "[ WARNING-Shader-OutputNotConsumed ]";
    let warning = |id| format!("WARNING: Validation Performance Warning: {id}");
    assert!(!is_unused_output_warning(&warning(reset)));
    assert!(is_unused_output_warning(&warning(unused)));
    assert!(!is_unused_output_warning(&format!(
        "ERROR: Validation Error: {unused}"
    )));
}

pub mod bundles;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod draw;
#[cfg(target_os = "macos")]
pub mod metal;
#[cfg(target_os = "macos")]
pub mod metal_parity;
#[cfg(target_os = "linux")]
pub mod parity;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod reading;
