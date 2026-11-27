use crate::{bake_metal, reflect_wgsl};
use exact_gpu_device::*;
use exact_gpu_manifest::*;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::Path,
};

pub struct RewrittenRecording {
    pub frames: Vec<Frame>,
    pub sources: Vec<SourceShaderEntry>,
    pub metal_variants: Vec<BakedMetalVariant>,
}

impl RewrittenRecording {
    /// Writes the native shader table and its sealed libraries. Source stays in the build.
    pub fn write_metal_manifest(&self, path: &Path) -> Result<(), String> {
        let bytes = encode_metal_manifest(&self.metal_variants)?;
        write_manifest(path, |file| file.write_all(&bytes))
            .map_err(|e| format!("write Metal manifest: {e}"))
    }
}

fn write_manifest(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    for suffix in 0.. {
        let temporary =
            path.with_file_name(format!(".metal-manifest-{}-{suffix}", std::process::id()));
        if temporary == path {
            continue;
        }
        let mut file = match fs::File::create_new(&temporary) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let written = write(&mut file).and_then(|()| file.sync_all());
        drop(file);
        let result = written.and_then(|()| fs::rename(&temporary, path));
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        return result;
    }
    unreachable!("unbounded temporary file sequence")
}

#[cfg(test)]
#[path = "rewrite_tests.rs"]
mod tests;

pub fn rewrite_frames_source_only(
    frames: &[Frame],
) -> Result<(Vec<Frame>, Vec<SourceShaderEntry>), String> {
    let mut sources = BTreeMap::new();
    let mut rewritten = frames.to_vec();
    for (source, frame) in frames.iter().zip(&mut rewritten) {
        let mut changed = false;
        for cmd in &mut frame.commands {
            if let Command::CreateShaderModule(handle, range, requires) = cmd {
                let wgsl =
                    std::str::from_utf8(arena(source, *range)?).map_err(|e| e.to_string())?;
                let (key, reflection) = reflect_wgsl(wgsl)?;
                sources.entry(key).or_insert_with(|| SourceShaderEntry {
                    key,
                    wgsl: wgsl.into(),
                    reflection,
                });
                *cmd = Command::CreateBakedShaderModule(*handle, key, *requires);
                changed = true;
            }
        }
        if changed {
            compact_arena(source, frame)?;
        }
    }
    Ok((rewritten, sources.into_values().collect()))
}

/// Copy the union of live arena ranges once. Uploads and entry names may alias
/// each other or the original shader text.
fn compact_arena(source: &Frame, frame: &mut Frame) -> Result<(), String> {
    let mut ranges = Vec::new();
    for cmd in &mut frame.commands {
        match cmd {
            Command::WriteBuffer { bytes, .. }
            | Command::WriteTexture(_, _, bytes, ..)
            | Command::WriteTextureMip(_, _, bytes, ..) => ranges.push(bytes),
            Command::CreateRenderPipeline(_, desc) => {
                ranges.push(&mut desc.vertex_entry);
                ranges.extend(desc.fragment_entry.iter_mut());
            }
            _ => {}
        }
    }
    ranges.sort_by_key(|r| r.offset);
    frame.bytes.clear();
    let mut copied_end = 0usize;
    for r in ranges {
        arena(source, *r)?;
        let start = r.offset as usize;
        let end = start + r.length as usize;
        let overlap = copied_end.saturating_sub(start);
        r.offset = (frame.bytes.len() - overlap)
            .try_into()
            .map_err(|_| "rewritten arena offset overflow")?;
        if end > copied_end {
            frame
                .bytes
                .extend_from_slice(&source.bytes[start.max(copied_end)..end]);
            copied_end = end;
        }
    }
    Ok(())
}

pub fn rewrite_frames(
    frames: &[Frame],
    target: MetalTarget,
    math_mode: MetalMathMode,
) -> Result<RewrittenRecording, String> {
    let (frames, sources) = rewrite_frames_source_only(frames)?;
    let mut handles = BTreeMap::new();
    let mut layouts_by_shader = BTreeMap::new();
    for frame in &frames {
        for cmd in &frame.commands {
            match cmd {
                Command::CreateBakedShaderModule(h, key, _) => {
                    handles.insert(*h, *key);
                }
                Command::Destroy(Kind::ShaderModule, h) => {
                    handles.remove(&Handle::new(h.index, h.generation));
                }
                Command::CreateRenderPipeline(_, desc) => {
                    let key = *handles
                        .get(&desc.shader)
                        .ok_or("pipeline shader missing from recording")?;
                    let layouts = layouts_by_shader.entry(key).or_insert_with(BTreeMap::new);
                    layouts.insert(
                        vertex_layouts_digest(&desc.vertices),
                        desc.vertices.as_slice(),
                    );
                }
                _ => {}
            }
        }
    }
    let mut metal_variants = Vec::new();
    for source in &sources {
        let mut layouts = layouts_by_shader.remove(&source.key).unwrap_or_default();
        if layouts.is_empty() {
            layouts.insert(vertex_layouts_digest(&[]), &[]);
        }
        for vertices in layouts.into_values() {
            metal_variants.push(bake_metal(&source.wgsl, vertices, target, math_mode)?);
        }
    }
    if !layouts_by_shader.is_empty() {
        return Err("pipeline references a baked shader with no source in this recording".into());
    }
    Ok(RewrittenRecording {
        frames,
        sources,
        metal_variants,
    })
}
