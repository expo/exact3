use super::*;
use objc2_foundation::{NSArray, NSError, NSURL};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs::{self, Metadata},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(super) enum Archive {
    Collect(Collection),
    Loaded(Obj<dyn MTLBinaryArchive>, RefCell<Option<Saved>>),
}

#[derive(Default)]
pub(super) struct Collection {
    keys: BTreeSet<PipelineKey>,
    descriptors: Vec<Retained<MTLRenderPipelineDescriptor>>,
    export: RefCell<Option<Export>>,
}

pub(super) type Entry = (PipelineKey, Retained<MTLRenderPipelineDescriptor>);

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PipelineKey {
    artifact: [u8; 32],
    vertex: String,
    fragment: Option<String>,
    samples: usize,
    depth: Option<usize>,
    targets: Vec<TargetKey>,
}

type TargetKey = (usize, u32, Option<([usize; 3], [usize; 3])>);

impl PipelineKey {
    pub fn new(variant: &BakedMetalVariant, stages: &[MetalStageSlots], d: &PipelineDesc) -> Self {
        let blend =
            |b: &BlendComponent| [factor(b.src).0, factor(b.dst).0, blend_op(b.operation).0];
        let entry = |stage| {
            stages
                .iter()
                .find(|s| s.stage == stage)
                .map(|s| s.entry_msl.clone())
        };
        // Only the native descriptor's inputs are used. Shader and layout handles,
        // arena offsets, and encoder-only state do not enter the archive.
        Self {
            artifact: variant.manifest_sha256,
            vertex: entry(Stages::Vertex).expect("prepared vertex function"),
            fragment: entry(Stages::Fragment),
            samples: samples(d.samples),
            depth: d.depth.as_ref().map(|s| pixel_format(s.format).0),
            targets: d
                .targets
                .iter()
                .map(|t| {
                    (
                        pixel_format(t.format).0,
                        t.write_mask & 15,
                        t.blend.as_ref().map(|b| (blend(&b.color), blend(&b.alpha))),
                    )
                })
                .collect(),
        }
    }
}

struct Export {
    raw: Obj<dyn MTLBinaryArchive>,
    descriptors: usize,
    saved: Saved,
}

pub(super) struct Saved {
    path: PathBuf,
    file: Metadata,
}

impl Saved {
    fn matches(&self, path: &Path) -> bool {
        self.path == path
            && fs::metadata(path).is_ok_and(|current| {
                let previous = &self.file;
                current.dev() == previous.dev()
                    && current.ino() == previous.ino()
                    && current.len() == previous.len()
                    && current.modified().ok() == previous.modified().ok()
                    && current.ctime() == previous.ctime()
                    && current.ctime_nsec() == previous.ctime_nsec()
            })
    }
}

impl Collection {
    pub fn extend(&mut self, entries: Vec<Entry>) {
        for (key, descriptor) in entries {
            if self.keys.insert(key) {
                self.descriptors.push(descriptor);
            }
        }
    }

    fn save(&self, device: &ProtocolObject<dyn MTLDevice>, path: &Path) -> Result<(), String> {
        let mut cached = self.export.borrow_mut();
        let count = self.descriptors.len();
        if let Some(export) = cached.as_mut().filter(|export| {
            export.descriptors == count && export.saved.matches(&export.saved.path)
        }) {
            if export.saved.path != path {
                export.saved = save(&export.raw, path)?;
            }
            return Ok(());
        }
        // Metal archives are exported at one descriptor revision. Extending an
        // already serialized native object is not reliable across SDKs.
        let raw = open(device, None)?;
        for desc in &self.descriptors {
            raw.addRenderPipelineFunctionsWithDescriptor_error(desc)
                .map_err(|e| e.to_string())?;
        }
        let saved = save(&raw, path)?;
        *cached = Some(Export {
            raw,
            descriptors: count,
            saved,
        });
        Ok(())
    }
}

fn save(raw: &ProtocolObject<dyn MTLBinaryArchive>, path: &Path) -> Result<Saved, String> {
    let url = NSURL::from_file_path(path).ok_or("invalid archive path")?;
    raw.serializeToURL_error(&url).map_err(|e| e.to_string())?;
    let file = fs::metadata(path).map_err(|e| format!("read saved Metal archive: {e}"))?;
    Ok(Saved {
        path: path.into(),
        file,
    })
}

impl MetalDevice {
    /// Record committed pipelines for export, or require hits in a loaded archive.
    pub fn install_binary_archive(&mut self, path: Option<&Path>) -> Result<(), String> {
        autoreleasepool(|_| {
            if cfg!(target_env = "sim") || !self.raw.supportsFamily(MTLGPUFamily::Metal3) {
                return Err("binary archives require a Metal 3 device".into());
            }
            self.archive = Some(match path {
                Some(path) => Archive::Loaded(open(&self.raw, Some(path))?, RefCell::default()),
                None => Archive::Collect(Collection::default()),
            });
            Ok(())
        })
    }
    pub fn save_binary_archive(&self, path: &Path) -> Result<(), String> {
        autoreleasepool(
            |_| match self.archive.as_ref().ok_or("no binary archive installed")? {
                Archive::Loaded(raw, saved) => {
                    let mut saved = saved.borrow_mut();
                    if saved.as_ref().is_none_or(|saved| !saved.matches(path)) {
                        *saved = Some(save(raw, path)?);
                    }
                    Ok(())
                }
                Archive::Collect(collection) => collection.save(&self.raw, path),
            },
        )
    }
}

fn open(
    device: &ProtocolObject<dyn MTLDevice>,
    path: Option<&Path>,
) -> Result<Obj<dyn MTLBinaryArchive>, String> {
    let desc = MTLBinaryArchiveDescriptor::new();
    if let Some(path) = path {
        let url = NSURL::from_file_path(path).ok_or("invalid archive path")?;
        desc.setUrl(Some(&url));
    }
    device
        .newBinaryArchiveWithDescriptor_error(&desc)
        .map_err(|e| e.to_string())
}

pub(super) fn pipeline(
    archive: Option<&Archive>,
    device: &ProtocolObject<dyn MTLDevice>,
    desc: &MTLRenderPipelineDescriptor,
) -> Result<Obj<dyn MTLRenderPipelineState>, Retained<NSError>> {
    if let Some(Archive::Loaded(raw, _)) = archive {
        desc.setBinaryArchives(Some(&NSArray::from_slice(&[&**raw])));
        device.newRenderPipelineStateWithDescriptor_options_reflection_error(
            desc,
            MTLPipelineOption::FailOnBinaryArchiveMiss,
            None,
        )
    } else {
        device.newRenderPipelineStateWithDescriptor_error(desc)
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "archive_tests.rs"]
mod tests;
