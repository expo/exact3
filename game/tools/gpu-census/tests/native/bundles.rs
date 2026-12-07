use crate::corpus::Census;
use exact_gpu_bake::{GameShaderLedger, GameTarget, ShaderRequest, bake_game, shader_key};
use exact_gpu_manifest::{decode_vulkan_manifest, vertex_layouts_digest};
use std::collections::BTreeSet;

/// Each game's requests: the module and vertex layouts of every pipeline its producers
/// register on their first frame. A session refuses by name any other registration
/// once its executor takes keys (`game_shader_keys`).
fn requests(c: &Census) -> GameShaderLedger<'_> {
    let mut ledger = GameShaderLedger::new();
    for g in &c.1 {
        ledger.insert(g, Vec::new());
    }
    for (digest, m) in &c.0 {
        for v in m.variants.values() {
            for g in &v.games {
                ledger.entry(g).or_default().push(ShaderRequest {
                    source_sha256: *digest,
                    wgsl: &m.text,
                    vertices: &v.desc.vertices,
                });
            }
        }
    }
    ledger
}

/// A game's module and vertex-layout pairs.
fn pairs(requests: &[ShaderRequest<'_>]) -> BTreeSet<(exact_gpu_device::ShaderKey, [u8; 32])> {
    requests
        .iter()
        .map(|r| {
            (
                shader_key(r.wgsl).unwrap(),
                vertex_layouts_digest(r.vertices),
            )
        })
        .collect()
}

pub fn check(c: &Census) {
    let target = GameTarget::Vulkan(super::validator());
    let ledger = requests(c);
    let mut table = String::new();
    let mut seals = BTreeSet::new();
    for (&game, requests) in &ledger {
        let bundle = bake_game(&ledger, game, &target).unwrap();
        let entries = decode_vulkan_manifest(&bundle).unwrap();
        seals.extend(
            entries
                .iter()
                .map(|e| crate::corpus::hex(&e.manifest_sha256)),
        );
        let expected = pairs(requests);
        let actual = entries
            .iter()
            .flat_map(|e| e.vertex_layouts.iter().map(|v| (e.reflection.key, *v)))
            .collect::<BTreeSet<_>>();
        assert_eq!(actual, expected, "{game}: bundle closure");
        if let Some(entry) = entries.first() {
            let mut empty = entry.clone();
            empty.reflection.entries.clear();
            empty.modules.clear();
            empty.interfaces.clear();
            empty.manifest_sha256 = empty.digest();
            let refusal = exact_gpu_manifest::encode_vulkan_manifest(&[empty]).unwrap_err();
            assert!(refusal.contains("empty Vulkan shader entry"), "{refusal}");

            let mut corrupt = bundle.clone();
            *corrupt.last_mut().unwrap() ^= 1;
            assert!(
                decode_vulkan_manifest(&corrupt).is_err(),
                "{game}: changed SPIR-V was admitted"
            );
        }
        let mut damaged = bundle.clone();
        damaged.pop();
        assert!(decode_vulkan_manifest(&damaged).is_err());
        let extended = [bundle.as_slice(), &[0]].concat();
        assert!(decode_vulkan_manifest(&extended).is_err());
        if let Some(d) = std::env::var_os("EXACT_SHADER_OUTPUT") {
            let d = std::path::PathBuf::from(d);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("{game}.vkmnf")), &bundle).unwrap();
        }
        table += &format!(
            "{game}\t{}\t{}\t{}\n",
            entries.len(),
            expected.len(),
            bundle.len()
        );
    }

    crate::checked_file("bundles.tsv", &table).unwrap();
    let seals = seals.into_iter().collect::<Vec<_>>().join("\n") + "\n";
    crate::checked_file("vulkan-seals.txt", &seals).unwrap();
    crate::checked_file("../../../gpu/vulkan/baked-shaders.txt", &seals).unwrap();
}

/// Compiles and verifies every game's Metal libraries, which needs Xcode's compiler, and
/// records each bundle's bytes: its pairs, libraries, library and manifest bytes, then the
/// translated Metal source and reflected interface bytes.
#[cfg(target_os = "macos")]
pub fn metal(c: &Census) {
    use exact_gpu_bake::translate_metal;
    use exact_gpu_manifest::{MetalMathMode, MetalTarget, decode_metal_manifest};
    let ledger = requests(c);
    let target = GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast);
    let mut table = String::new();
    let mut compiler = None;
    for (&game, requests) in &ledger {
        let start = std::time::Instant::now();
        let bundle = bake_game(&ledger, game, &target).unwrap();
        let elapsed = start.elapsed();
        let entries = decode_metal_manifest(&bundle).unwrap();
        let found = entries
            .iter()
            .map(|e| (e.key, e.vertex_layouts_hash))
            .collect::<BTreeSet<_>>();
        assert_eq!(found, pairs(requests), "{game}: Metal closure");
        let (mut sources, mut interfaces) = (0, 0);
        for e in &entries {
            let r = requests
                .iter()
                .find(|r| {
                    vertex_layouts_digest(r.vertices) == e.vertex_layouts_hash
                        && shader_key(r.wgsl).unwrap() == e.key
                })
                .unwrap();
            let translation = translate_metal(r.wgsl, r.vertices).unwrap();
            sources += translation.sources.iter().map(String::len).sum::<usize>();
            interfaces += super::interface(&translation).len();
            compiler.get_or_insert(e.abi.compiler_version.clone());
        }
        let libraries = entries.iter().map(|e| e.libraries.len()).sum::<usize>();
        let library_bytes = entries
            .iter()
            .flat_map(|e| e.libraries.iter().map(Vec::len))
            .sum::<usize>();
        println!(
            "{game}\t{} pairs\t{libraries} libraries\t{} bytes\tbaked in {} ms",
            entries.len(),
            bundle.len(),
            elapsed.as_millis()
        );
        table += &format!(
            "{game}\t{}\t{libraries}\t{library_bytes}\t{}\t{sources}\t{interfaces}\n",
            entries.len(),
            bundle.len()
        );
    }
    let compiler = compiler.unwrap_or_default();
    crate::checked_file("metal-bundles.tsv", &format!("{compiler}\n{table}")).unwrap();
}
