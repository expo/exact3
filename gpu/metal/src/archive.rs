use super::*;
use objc2_foundation::{NSArray, NSError, NSURL};
use std::{
    cell::RefCell,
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
    descriptors: BTreeMap<Seal, BTreeMap<PipelineKey, Retained<MTLRenderPipelineDescriptor>>>,
    export: RefCell<Option<Export>>,
}

type Seal = [u8; 32];
pub(super) type Entry = (Seal, PipelineKey, Retained<MTLRenderPipelineDescriptor>);

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PipelineKey {
    vertex: String,
    fragment: Option<String>,
    samples: usize,
    depth: Option<usize>,
    targets: Vec<TargetKey>,
}

type TargetKey = (usize, u32, Option<([usize; 3], [usize; 3])>);

impl PipelineKey {
    pub fn new(stages: &[MetalStageSlots], d: &PipelineDesc) -> Self {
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
    key: [u8; 32],
}

impl Saved {
    fn matches(&self, path: &Path, key: [u8; 32]) -> bool {
        self.key == key
            && self.path == path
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

impl Archive {
    pub fn registration_changed(&mut self, replaced: Option<Seal>) {
        match self {
            Self::Loaded(..) => *self = Self::Collect(Collection::default()),
            Self::Collect(collection) => {
                if let Some(seal) = replaced {
                    collection.descriptors.remove(&seal);
                }
                *collection.export.get_mut() = None;
            }
        }
    }
}

impl Collection {
    pub fn extend(&mut self, entries: Vec<Entry>) {
        for (seal, key, descriptor) in entries {
            self.descriptors
                .entry(seal)
                .or_default()
                .entry(key)
                .or_insert(descriptor);
        }
    }
    fn descriptor_count(&self) -> usize {
        self.descriptors.values().map(BTreeMap::len).sum()
    }

    fn save(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        key: [u8; 32],
        path: &Path,
    ) -> Result<(), String> {
        let mut cached = self.export.borrow_mut();
        let count = self.descriptor_count();
        if let Some(export) = cached.as_mut().filter(|export| {
            export.descriptors == count && export.saved.matches(&export.saved.path, key)
        }) {
            if export.saved.path != path {
                export.saved = save(&export.raw, key, path)?;
            }
            return Ok(());
        }
        // Metal archives are exported at one descriptor revision. Extending an
        // already serialized native object is not reliable across SDKs.
        let raw = open(device, None)?;
        for desc in self.descriptors.values().flat_map(BTreeMap::values) {
            raw.addRenderPipelineFunctionsWithDescriptor_error(desc)
                .map_err(|e| ffi::error_text(Some(&e)))?;
        }
        let saved = save(&raw, key, path)?;
        *cached = Some(Export {
            raw,
            descriptors: count,
            saved,
        });
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"EXMTLAR2";

fn key_for(
    build: &[u8],
    gpu: &str,
    families: u16,
    artifacts: impl Iterator<Item = [u8; 32]>,
) -> [u8; 32] {
    let mut record = MAGIC.to_vec();
    record.extend(sha256(build));
    record.extend(sha256(gpu.as_bytes()));
    record.extend(families.to_le_bytes());
    for seal in artifacts {
        record.extend(seal);
    }
    sha256(&record)
}

struct Scratch(PathBuf);

impl Scratch {
    fn create(parent: &Path) -> std::io::Result<Self> {
        for suffix in 0.. {
            let dir = parent.join(format!(".metal-archive-{}-{suffix}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn envelope(key: [u8; 32], data: Vec<u8>) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend(key);
    bytes.extend(data);
    bytes.extend(sha256(&bytes));
    bytes
}

fn payload(bytes: &[u8], key: [u8; 32]) -> Option<&[u8]> {
    let (record, seal) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
    let data = record.strip_prefix(MAGIC)?.strip_prefix(&key)?;
    (seal == sha256(record)).then_some(data)
}

fn load(
    path: &Path,
    key: [u8; 32],
    open_cached: impl FnOnce(&Path) -> Result<Obj<dyn MTLBinaryArchive>, String>,
) -> Result<Option<Obj<dyn MTLBinaryArchive>>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read Metal archive: {e}")),
    };
    let Some(data) = payload(&bytes, key) else {
        return Ok(None);
    };
    let scratch =
        Scratch::create(&std::env::temp_dir()).map_err(|e| format!("stage Metal archive: {e}"))?;
    let file = scratch.0.join("payload");
    fs::write(&file, data).map_err(|e| format!("write staged Metal archive: {e}"))?;
    Ok(ffi::native("open cached archive", || open_cached(&file))
        .ok()
        .and_then(Result::ok))
}

fn save(
    raw: &ProtocolObject<dyn MTLBinaryArchive>,
    key: [u8; 32],
    path: &Path,
) -> Result<Saved, String> {
    if path.is_dir() {
        return Err("publish Metal archive: destination is a directory; fix: name a file".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let scratch = Scratch::create(parent).map_err(|e| format!("stage Metal archive: {e}"))?;
    let payload = scratch.0.join("payload");
    let url = NSURL::from_file_path(&payload).ok_or("invalid Metal archive path")?;
    raw.serializeToURL_error(&url)
        .map_err(|e| ffi::error_text(Some(&e)))?;
    let data = fs::read(payload).map_err(|e| format!("read native Metal archive: {e}"))?;
    let bytes = envelope(key, data);
    let envelope = scratch.0.join("archive");
    fs::write(&envelope, bytes).map_err(|e| format!("seal Metal archive: {e}"))?;
    let file = fs::metadata(&envelope).map_err(|e| format!("read sealed Metal archive: {e}"))?;
    fs::rename(envelope, path).map_err(|e| format!("publish Metal archive: {e}"))?;
    // Rename can update ctime; remember the published file's metadata.
    let file = fs::metadata(path).unwrap_or(file);
    Ok(Saved {
        path: path.into(),
        file,
        key,
    })
}

impl MetalDevice {
    fn archive_key(&self) -> Result<[u8; 32], String> {
        let build = ffi::os_build()?;
        let families = (1001..=1010)
            .map(MTLGPUFamily)
            .chain([
                MTLGPUFamily::Mac2,
                MTLGPUFamily::Metal3,
                MTLGPUFamily::Metal4,
            ])
            .enumerate()
            .fold(0, |bits, (i, family)| {
                bits | (u16::from(self.raw.supportsFamily(family)) << i)
            });
        Ok(key_for(
            &build,
            &ffi::device_name(&self.raw)?,
            families,
            self.shaders
                .values()
                .map(|(variant, _)| variant.manifest_sha256),
        ))
    }

    /// Returns true for a compatible loaded archive, false when collecting new descriptors.
    pub fn install_binary_archive(&mut self, path: Option<&Path>) -> Result<bool, String> {
        self.install_archive(path, |raw, file| open(raw, Some(file)))
    }

    fn install_archive(
        &mut self,
        path: Option<&Path>,
        open_cached: impl FnOnce(
            &ProtocolObject<dyn MTLDevice>,
            &Path,
        ) -> Result<Obj<dyn MTLBinaryArchive>, String>,
    ) -> Result<bool, String> {
        let archive = ffi::native("install binary archive", || -> Result<Archive, String> {
            if cfg!(target_env = "sim") || !self.raw.supportsFamily(MTLGPUFamily::Metal3) {
                return Err("binary archives require a Metal 3 device".into());
            }
            if let Some(path) = path {
                if self.shaders.is_empty() {
                    return Err(
                        "Metal archive has no registered libraries; fix: register shaders first"
                            .into(),
                    );
                }
                if let Some(raw) = load(path, self.archive_key()?, |file| {
                    open_cached(&self.raw, file)
                })? {
                    return Ok(Archive::Loaded(raw, RefCell::default()));
                }
            }
            Ok(Archive::Collect(Collection::default()))
        })??;
        let loaded = matches!(archive, Archive::Loaded(..));
        self.archive = Some(archive);
        Ok(loaded)
    }

    pub fn save_binary_archive(&self, path: &Path) -> Result<(), String> {
        ffi::native("save binary archive", || {
            let key = self.archive_key()?;
            match self.archive.as_ref().ok_or("no binary archive installed")? {
                Archive::Loaded(raw, saved) => {
                    let mut saved = saved.borrow_mut();
                    if saved.as_ref().is_none_or(|saved| !saved.matches(path, key)) {
                        *saved = Some(save(raw, key, path)?);
                    }
                    Ok(())
                }
                Archive::Collect(collection) => collection.save(&self.raw, key, path),
            }
        })?
    }
}

fn open(
    device: &ProtocolObject<dyn MTLDevice>,
    path: Option<&Path>,
) -> Result<Obj<dyn MTLBinaryArchive>, String> {
    let desc = ffi::archive_descriptor()?;
    if let Some(path) = path {
        let url = NSURL::from_file_path(path).ok_or("invalid archive path")?;
        desc.setUrl(Some(&url));
    }
    device
        .newBinaryArchiveWithDescriptor_error(&desc)
        .map_err(|e| ffi::error_text(Some(&e)))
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
