//! Build-time static data file resolution and loading (`LLP 1234` D1/D2).
//!
//! Resolves relative `.json`, `.md`, and `.txt` paths strictly within the
//! declaring file's root (`Origin::App` or `Origin::Package`), reads via owned
//! directory handles with a hard 16 MiB cap, and registers every data file in
//! `Sources` so `SourceGraph` watchers and static web `inputs_sha256` track them.

use super::{home, name_error, Loader};
use crate::resolve::{lexical, Origin};
use crate::CompileError;
use contract_syntax::ast::vnext::{LoadedDataFile, StaticDataFormat};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Refuse `data ... from "..."` declarations when compiling raw source text without a file path.
pub(crate) fn check_text_data_decls(file: &contract_syntax::File) -> Result<(), CompileError> {
    if let Some(d) = file.data_decls().first() {
        return Err(CompileError {
            pass: "use",
            id: "data-unresolved-path".into(),
            message: format!(
                "`data {} from \"{}\"` needs this file's own path to resolve: compile it with `contract build <file>` (`compile_path`)",
                d.name, d.path
            ),
            span: d.path_span,
            file: None,
            related: Box::new([]),
        });
    }
    Ok(())
}

/// Maximum admitted byte size of a single build-time static data file (`16 MiB`, `LLP 1234` D2).
pub(crate) const MAX_STATIC_DATA_BYTES: usize = 16 * 1024 * 1024;

impl Loader<'_> {
    /// Resolve, read, and attach all `data <name>: <Type> from "<path>"` files
    /// across every loaded unit, appending each distinct data file to `self.sources`
    /// after unit loading so `units[i]` indices stay aligned with `.contract` source IDs.
    pub(super) fn load_static_data(&mut self) -> Result<(), Vec<CompileError>> {
        let mut errors = Vec::new();
        let unit_count = self.units.len();
        // Record canonical paths we already appended to `sources` so shared files
        // are read and hashed once while every `DataDecl` receives the same `Arc<str>`.
        let mut loaded_cache: std::collections::HashMap<PathBuf, LoadedDataFile> =
            std::collections::HashMap::new();

        for index in 0..unit_count {
            let has_data = !self.units[index].file.data_decls().is_empty();
            if !has_data {
                continue;
            }
            let unit_path = self.sources.paths[index].clone();
            let dir = unit_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.app_root.to_path_buf());
            let from = self.sources.origins[index].clone();

            let decls = self.units[index].file.names.vnext_mut().data_decls.clone();
            let mut results: Vec<Option<LoadedDataFile>> = Vec::with_capacity(decls.len());

            for decl in &decls {
                match self.resolve_and_read_data(
                    &decl.name,
                    &decl.path,
                    decl.path_span,
                    &dir,
                    &from,
                    &mut loaded_cache,
                ) {
                    Ok(loaded) => results.push(Some(loaded)),
                    Err(err) => {
                        errors.push(err);
                        results.push(None);
                    }
                }
            }
            let dst = &mut self.units[index].file.names.vnext_mut().data_decls;
            for (decl, loaded) in dst.iter_mut().zip(results) {
                decl.loaded = loaded;
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn resolve_and_read_data(
        &mut self,
        name: &str,
        spec: &str,
        span: contract_syntax::Span,
        dir: &Path,
        from: &Origin,
        cache: &mut std::collections::HashMap<PathBuf, LoadedDataFile>,
    ) -> Result<LoadedDataFile, CompileError> {
        let Some(root) = from.root(self.app_root) else {
            return Err(name_error(
                "data-path-outside-root",
                format!("`data {name} from \"{spec}\"` is not permitted in a built-in module"),
                span,
            ));
        };
        if !(spec.starts_with("./") || spec.starts_with("../"))
            || spec.contains('\\')
            || spec.contains('\0')
            || spec.contains(['?', '#'])
            || spec
                .split('/')
                .enumerate()
                .any(|(i, part)| part.is_empty() || (part == "." && i > 0))
        {
            return Err(name_error(
                "data-path-invalid",
                format!(
                    "`data {name} from \"{spec}\"` requires a relative path beginning with `./` or `../` using `/` separators"
                ),
                span,
            ));
        }

        let format = match Path::new(spec).extension().and_then(|ext| ext.to_str()) {
            Some("json") => StaticDataFormat::Json,
            Some("md" | "txt") => StaticDataFormat::Text,
            _ => {
                return Err(name_error(
                    "data-unsupported-format",
                    format!(
                        "`data {name} from \"{spec}\"` has an unsupported file extension; only `.json`, `.md`, and `.txt` are supported"
                    ),
                    span,
                ));
            }
        };

        let target = dir.join(spec);
        let folded = lexical(&target);
        if folded.starts_with(root) {
            self.sources.consulted.push(folded.clone());
        }
        self.sources.consulted.push(
            target
                .components()
                .filter(|c| !matches!(c, std::path::Component::CurDir))
                .collect(),
        );

        let key = target.canonicalize().map_err(|e| {
            name_error(
                "data-unreadable",
                format!("`data {name} from \"{spec}\"`: {e}"),
                span,
            )
        })?;
        if !key.starts_with(root) {
            let what = match from {
                Origin::Package { name: pkg, .. } => format!("the package `{pkg}`"),
                _ => "the app directory".to_owned(),
            };
            return Err(name_error(
                "data-path-outside-root",
                format!("`data {name} from \"{spec}\"` leaves {what}"),
                span,
            ));
        }

        if let Some(existing) = cache.get(&key) {
            return Ok(existing.clone());
        }

        // Verify the resolved canonical target's extension also matches (protects against
        // symlinks inside the root pointing to a file with a different extension).
        let canonical_format = match key.extension().and_then(|ext| ext.to_str()) {
            Some("json") => StaticDataFormat::Json,
            Some("md" | "txt") => StaticDataFormat::Text,
            _ => {
                return Err(name_error(
                    "data-unsupported-format",
                    format!(
                        "`data {name} from \"{spec}\"` resolves to an unsupported file extension; only `.json`, `.md`, and `.txt` are supported"
                    ),
                    span,
                ));
            }
        };
        debug_assert_eq!(format, canonical_format);

        let bytes = read_under_capped(root, &key, MAX_STATIC_DATA_BYTES).map_err(|err| match err {
            CappedReadError::TooLarge => name_error(
                "data-file-too-large",
                format!(
                    "`data {name} from \"{spec}\"` exceeds the 16 MiB ({MAX_STATIC_DATA_BYTES} bytes) static data file limit"
                ),
                span,
            ),
            CappedReadError::Io(e) => name_error(
                "data-unreadable",
                format!("`data {name} from \"{spec}\"`: {e}"),
                span,
            ),
        })?;

        let text = String::from_utf8(bytes).map_err(|e| {
            name_error(
                "data-invalid-utf8",
                format!("`data {name} from \"{spec}\"` is not valid UTF-8: {e}"),
                span,
            )
        })?;

        let display_path = home(&key, from, self.app_root)
            .filter(|p| crate::map::public_path(p))
            .unwrap_or_else(|| spec.to_owned());

        let arc: Arc<str> = Arc::from(text);
        let digest = super::load::digest(&arc);
        if !self.sources.paths.iter().any(|p| p == &key) {
            self.sources.paths.push(key.clone());
            self.sources.origins.push(from.clone());
            self.sources.digests.push(digest);
            self.sources.texts.push(arc.clone());
            self.sources.homes.resize(self.sources.paths.len(), None);
            *self
                .sources
                .homes
                .last_mut()
                .expect("data file appended to sources") = Some(display_path.clone());
        }

        let loaded = LoadedDataFile {
            format: canonical_format,
            display_path,
            text: arc,
        };
        cache.insert(key, loaded.clone());
        Ok(loaded)
    }
}

enum CappedReadError {
    TooLarge,
    Io(io::Error),
}

/// Read `key` (already verified inside `root`) through owned directory handles
/// (`exact_filesystem::Directory`), refusing symlinks/special files and capping
/// reads at `limit` bytes without buffering unbounded files.
fn read_under_capped(root: &Path, key: &Path, limit: usize) -> Result<Vec<u8>, CappedReadError> {
    let root_name = root.to_str().ok_or_else(|| {
        CappedReadError::Io(exact_filesystem::refuse("source root must be UTF-8"))
    })?;
    let relative = key.strip_prefix(root).map_err(|_| {
        CappedReadError::Io(exact_filesystem::refuse(
            "source leaves its authorized root",
        ))
    })?;
    let mut directory =
        exact_filesystem::Directory::root(root_name, false).map_err(CappedReadError::Io)?;
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let std::path::Component::Normal(part) = part else {
            return Err(CappedReadError::Io(exact_filesystem::refuse(
                "source path must be relative to its root",
            )));
        };
        let leaf = Path::new(part)
            .to_str()
            .ok_or_else(|| CappedReadError::Io(exact_filesystem::refuse("path must be UTF-8")))?;
        if parts.peek().is_none() {
            return match directory
                .read_capped(leaf, limit)
                .map_err(CappedReadError::Io)?
            {
                Some(bytes) => Ok(bytes),
                None => Err(CappedReadError::TooLarge),
            };
        }
        directory = directory.child(leaf, false).map_err(CappedReadError::Io)?;
    }
    Err(CappedReadError::Io(exact_filesystem::refuse(
        "data path must name a regular file",
    )))
}
