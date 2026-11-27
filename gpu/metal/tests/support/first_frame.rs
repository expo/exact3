// The 24 pipelines have the same two binding-free entry points. Write only the
// varying fields and compare every reconstructed registration to the bake.
use exact_gpu_device::*;
use exact_gpu_manifest::*;
use std::{fs, path::Path};

fn variant(
    reflection: ShaderReflection,
    metallib: Vec<u8>,
    abi: MetalAbi,
    manifest_sha256: [u8; 32],
) -> BakedMetalVariant {
    let stages = reflection
        .entries
        .iter()
        .map(|e| MetalStageSlots {
            stage: e.stage,
            entry_wgsl: e.name.clone(),
            entry_msl: e.name.clone(),
            bindings: vec![],
            vertex_buffer_slots: vec![],
            sizes_buffer_slot: None,
            sizes_buffer_fields: vec![],
            needs_sizes_buffer: false,
            has_vertex_pulling: false,
            max_buffer_slot: 0,
            max_texture_slot: 0,
            max_sampler_slot: 0,
        })
        .collect();
    BakedMetalVariant {
        key: reflection.key,
        vertex_layouts_hash: vertex_layouts_digest(&[]),
        abi,
        reflection,
        stages,
        metallib,
        manifest_sha256,
    }
}

pub fn prepare(frame: &Frame, dir: &Path) {
    let rec = exact_gpu_bake::rewrite_frames(
        std::slice::from_ref(frame),
        MetalTarget::MacOs,
        MetalMathMode::DefaultFast,
    )
    .unwrap();
    assert_eq!(rec.metal_variants.len(), 24);
    let abi = &rec.metal_variants[0].abi;
    fs::write(
        dir.join("abi"),
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            abi.manifest_version,
            abi.min_os,
            abi.msl_version.0,
            abi.msl_version.1,
            abi.bounds_check_policy,
            abi.translator_version,
            abi.compiler_version
        ),
    )
    .unwrap();
    fs::write(dir.join("native.frame"), encode(&rec.frames[0])).unwrap();
    fs::write(dir.join("source.frame"), encode(frame)).unwrap();
    for v in &rec.metal_variants {
        let name = stem(v.key);
        fs::write(dir.join(format!("{name}.metallib")), &v.metallib).unwrap();
        fs::write(
            dir.join(format!("{name}.manifest-sha256")),
            v.manifest_sha256,
        )
        .unwrap();
    }
    let (_, mut restored) = load(dir);
    restored.sort_by_key(|v| v.key);
    assert_eq!(restored, rec.metal_variants);
}

fn stem(key: ShaderKey) -> String {
    key.0.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn library(dir: &Path, key: ShaderKey) -> std::path::PathBuf {
    dir.join(format!("{}.metallib", stem(key)))
}

pub fn load(dir: &Path) -> (Frame, Vec<BakedMetalVariant>) {
    let header = fs::read_to_string(dir.join("abi")).unwrap();
    let fields: Vec<_> = header.lines().collect();
    let [version, min_os, major, minor, bounds, translator, compiler] = fields[..] else {
        panic!("invalid fixture ABI");
    };
    let abi = MetalAbi {
        manifest_version: version.parse().unwrap(),
        target: MetalTarget::MacOs,
        min_os: min_os.into(),
        msl_version: (major.parse().unwrap(), minor.parse().unwrap()),
        math_mode: MetalMathMode::DefaultFast,
        preserve_invariance: true,
        bounds_check_policy: bounds.into(),
        translator_version: translator.into(),
        compiler_version: compiler.into(),
    };
    let frame = decode(&fs::read(dir.join("native.frame")).unwrap()).unwrap();
    let mut variants = vec![];
    for c in &frame.commands {
        if let Command::CreateBakedShaderModule(_, key, _) = c {
            let entries = [("vs", Stages::Vertex), ("fs", Stages::Fragment)]
                .map(|(name, stage)| ShaderEntryReflection {
                    name: name.into(),
                    stage,
                    bindings: vec![],
                    vertex_inputs: vec![],
                })
                .to_vec();
            variants.push(variant(
                ShaderReflection { key: *key, entries },
                fs::read(library(dir, *key)).unwrap(),
                abi.clone(),
                fs::read(dir.join(format!("{}.manifest-sha256", stem(*key))))
                    .expect("load the digest written by the bake")
                    .try_into()
                    .expect("manifest SHA-256 is 32 bytes"),
            ));
        }
    }
    (frame, variants)
}
