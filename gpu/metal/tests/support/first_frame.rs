use exact_gpu_device::*;
use exact_gpu_manifest::*;
use std::{fs, path::Path};

pub const MANIFEST: &str = "shaders.exm";

pub fn prepare(frame: &Frame, dir: &Path) {
    let rec = exact_gpu_bake::rewrite_frames(
        std::slice::from_ref(frame),
        MetalTarget::MacOs,
        MetalMathMode::DefaultFast,
    )
    .unwrap();
    assert_eq!(rec.metal_variants.len(), 24);
    let path = dir.join(MANIFEST);
    rec.write_metal_manifest(&path).unwrap();
    fs::write(dir.join("native.frame"), encode(&rec.frames[0])).unwrap();
    fs::write(dir.join("source.frame"), encode(frame)).unwrap();
    let (frame, restored) = load(dir).unwrap();
    assert_eq!(restored, rec.metal_variants);
    assert_eq!(frame, rec.frames[0]);
    let libraries = restored.iter().map(|v| v.metallib.len()).sum::<usize>();
    println!(
        "Metal manifest {} bytes, {} library bytes",
        fs::metadata(path).unwrap().len(),
        libraries
    );
}

pub fn load(dir: &Path) -> Result<(Frame, Vec<BakedMetalVariant>), String> {
    let read = |name| fs::read(dir.join(name)).map_err(|e| format!("read {name}: {e}"));
    let frame = decode(&read("native.frame")?).map_err(|e| format!("{e:?}"))?;
    let entries = decode_metal_manifest(&read(MANIFEST)?)?;
    Ok((frame, entries))
}
