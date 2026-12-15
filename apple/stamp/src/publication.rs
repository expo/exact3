//! Publishes the bundle and its receipts together on the two supported stamping hosts.
use crate::{stamp::StampedProduct, StampError};
use std::fs;
use std::path::Path;

pub(crate) struct Staged(tempfile::TempDir);

fn io(err: impl std::fmt::Display) -> StampError {
    StampError::new("stamp.publication", err.to_string())
}

impl Staged {
    pub(crate) fn new(out: &Path) -> Result<Self, StampError> {
        let parent = out
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent).map_err(io)?;
        tempfile::Builder::new()
            .prefix(".exact-ios-stage-")
            .tempdir_in(parent)
            .map(Self)
            .map_err(io)
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    pub(crate) fn publish(self, out: &Path) -> Result<(), StampError> {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        let parent = self.path().parent().expect("stage is in the output parent");
        let writer = fs::File::open(parent).map_err(io)?;
        writer.lock().map_err(io)?;
        let flags = match fs::symlink_metadata(out) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => RenameFlags::NOREPLACE,
            Err(e) => return Err(io(e)),
            Ok(meta) if meta.is_dir() => {
                // The directory exchange displaces all entries. Only replace an empty output
                // or the files owned by a previous complete stamping publication.
                let mut entries = fs::read_dir(out).map_err(io)?;
                if entries.next().transpose().map_err(io)?.is_some() {
                    let previous: StampedProduct = serde_json::from_slice(
                        &crate::fs_confined::read_no_follow(&out.join("product.json"))?,
                    )
                    .map_err(io)?;
                    let bundle = previous
                        .bundle
                        .file_name()
                        .ok_or_else(|| io("missing prior bundle name"))?;
                    if previous.bundle.extension() != Some(std::ffi::OsStr::new("app"))
                        || !out.join(bundle).join("exact-cohort.json").is_file()
                    {
                        return Err(io(
                            "choose an empty output directory or a previous iOS stamp",
                        ));
                    }
                    for entry in fs::read_dir(out).map_err(io)? {
                        let entry = entry.map_err(io)?;
                        let name = entry.file_name();
                        let ipa = previous.ipa.as_ref().is_some_and(|path| {
                            path == &previous.bundle.with_extension("ipa")
                                && path.file_name() == Some(name.as_os_str())
                                && entry.path().is_file()
                        });
                        if name != bundle
                            && !ipa
                            && ![
                                "product.json",
                                "entitlements.plist",
                                "exact-cohort.json",
                                "build-record.json",
                            ]
                            .iter()
                            .any(|allowed| name == *allowed)
                        {
                            return Err(io(format!("output contains an unrelated entry {name:?}; choose a dedicated output directory")));
                        }
                    }
                }
                fs::set_permissions(self.path(), meta.permissions()).map_err(io)?;
                RenameFlags::EXCHANGE
            }
            Ok(_) => return Err(io("output must be a directory")),
        };
        renameat_with(CWD, self.path(), CWD, out, flags).map_err(io)
    }

    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    pub(crate) fn publish(self, _: &Path) -> Result<(), StampError> {
        Err(io("iOS stamping requires a Linux or Apple host"))
    }
}
