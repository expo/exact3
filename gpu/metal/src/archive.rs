use super::*;
use objc2_foundation::{NSArray, NSError, NSURL};
use std::path::Path;

pub(super) struct Archive {
    raw: Obj<dyn MTLBinaryArchive>,
    require_hit: bool,
}

impl MetalDevice {
    /// Collect pipelines in a new archive, or require hits in an existing archive.
    pub fn install_binary_archive(&mut self, path: Option<&Path>) -> Result<(), String> {
        autoreleasepool(|_| {
            if cfg!(target_env = "sim") || !self.raw.supportsFamily(MTLGPUFamily::Metal3) {
                return Err("binary archives require a Metal 3 device".into());
            }
            let desc = MTLBinaryArchiveDescriptor::new();
            if let Some(path) = path {
                let url = NSURL::from_file_path(path).ok_or("invalid archive path")?;
                desc.setUrl(Some(&url));
            }
            let raw = self
                .raw
                .newBinaryArchiveWithDescriptor_error(&desc)
                .map_err(|e| e.to_string())?;
            self.archive = Some(Archive {
                raw,
                require_hit: path.is_some(),
            });
            Ok(())
        })
    }
    pub fn save_binary_archive(&self, path: &Path) -> Result<(), String> {
        autoreleasepool(|_| {
            let url = NSURL::from_file_path(path).ok_or("invalid archive path")?;
            self.archive
                .as_ref()
                .ok_or("no binary archive installed")?
                .raw
                .serializeToURL_error(&url)
                .map_err(|e| e.to_string())
        })
    }
}

impl Archive {
    pub(super) fn pipeline(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        desc: &MTLRenderPipelineDescriptor,
    ) -> Result<Obj<dyn MTLRenderPipelineState>, Retained<NSError>> {
        desc.setBinaryArchives(Some(&NSArray::from_slice(&[&*self.raw])));
        if !self.require_hit {
            self.raw
                .addRenderPipelineFunctionsWithDescriptor_error(desc)?;
        }
        device.newRenderPipelineStateWithDescriptor_options_reflection_error(
            desc,
            MTLPipelineOption::FailOnBinaryArchiveMiss,
            None,
        )
    }
}
