use crate::diagnostic::{refusal, IO};
use crate::projection::{escape, Page};
use exact_diag::Diagnostic;
use exact_op::{Artifact, Outcome};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::Write,
    path::Path,
};

pub(crate) const COVERING_CSS: &str = "[data-route-pane][inert]{visibility:hidden}";
pub(crate) const DOCUMENT_END: &str = "</body></html>";

pub(crate) fn covering_script_if(needed: bool) -> String {
    if !needed {
        return String::new();
    }
    format!("document.head.insertAdjacentHTML('beforeend','<style>{COVERING_CSS}</style>');")
}

pub(crate) fn append_scheme(css: &mut String, scheme: &str) {
    use std::fmt::Write;
    write!(css, "html{{color-scheme:{scheme}}}").expect("writing CSS into a string");
}

const DOCUMENT_BASE_CSS: &str = "body{margin:0;font:1rem system-ui,sans-serif}";

pub(crate) fn document_sheet(css: &str) -> String {
    format!("{css}{DOCUMENT_BASE_CSS}")
}

pub(crate) fn open_document(
    title: &str,
    lang: &str,
    page: &Page,
    styles: (&str, &str),
    viewport: &str,
    editable_sheet: bool,
) -> String {
    let (order, css) = styles;
    let editable = if editable_sheet {
        " data-exact-edit-sheet"
    } else {
        ""
    };
    let mode = crate::window_mode::attribute(&page.root_mode);
    let title = page.head.title.as_deref().unwrap_or(title);
    let description = if let Some(text) = &page.head.description {
        let text = escape(text);
        format!(r#"<meta name="description" content="{text}">"#)
    } else {
        String::new()
    };
    let launch = &page.request_head.html;
    let (markup, scripts) = if launch.is_empty() {
        (page.html.as_str(), "")
    } else {
        // Projection appends these two fields after the rendered markup.
        page.html
            .split_at(page.html.len() - page.shape_data.len() - page.activation.len())
    };
    let css = crate::sanitize::escape_inline_style(css);
    let preconnect = &page.request_head.preconnect;
    format!("<!doctype html><html lang=\"{}\"><head><meta charset=\"utf-8\"><title>{}</title><meta name=\"viewport\" content=\"width=device-width,initial-scale=1{viewport}\"><link rel=\"icon\" href=\"data:,\">{preconnect}{order}<style{editable}>{css}{DOCUMENT_BASE_CSS}</style>{description}{}</head><body{mode}>{markup}{launch}{scripts}", escape(lang), escape(title), page.scheme_head)
}

#[cfg(test)]
pub(crate) fn publish(
    out: &Path,
    files: BTreeMap<String, Vec<u8>>,
) -> Result<Outcome, Box<Diagnostic>> {
    publish_recorded(out, files, None, &mut Default::default())
}

/// The name a case-insensitive filesystem that ignores canonical Unicode equivalence
/// compares: the canonical caseless key, NFD(case fold(NFD(name))).
pub(crate) fn folded(name: &str) -> String {
    let nfd = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd();
    let fold = icu_casemap::CaseMapper::new();
    nfd.normalize(&fold.fold_string(&nfd.normalize(name)))
        .into_owned()
}

/// Check before generated documents enter the file map or reach staging.
pub(crate) fn check_document_assets(
    documents: &[(String, String)],
    assets: &crate::assets::Cache,
) -> Result<(), Box<Diagnostic>> {
    let keys: BTreeMap<_, _> = assets.keys().map(|file| (folded(file), file)).collect();
    if let Some(file) = documents
        .iter()
        .find_map(|(_, file)| keys.get(&folded(file)))
    {
        return Err(refusal(
            crate::diagnostic::INPUT,
            format!("Generated document overlaps referenced asset {file}"),
            "Move the asset or choose a route with a different output path",
        )
        .into());
    }
    Ok(())
}

pub(crate) fn publish_recorded(
    out: &Path,
    files: BTreeMap<String, Vec<u8>>,
    receipt: Option<crate::build_record::Receipt>,
    assets: &mut crate::assets::Cache,
) -> Result<Outcome, Box<Diagnostic>> {
    let names: BTreeSet<_> = files.keys().chain(assets.keys()).cloned().collect();
    let mut keys = BTreeMap::new();
    let overlap = |previous, name| {
        Box::new(refusal(
            crate::diagnostic::INPUT,
            format!("Publication paths overlap: {previous} and {name}"),
            "Choose output paths that differ on a case-insensitive filesystem",
        ))
    };
    for name in &names {
        if let Some(previous) = keys.insert(folded(name), name) {
            return Err(overlap(previous, name));
        }
    }
    for (path, name) in &keys {
        for (end, _) in path.match_indices('/') {
            if let Some(previous) = keys.get(&path[..end]) {
                return Err(overlap(previous, name));
            }
        }
    }
    if out.exists() {
        return Err(refusal(
            IO,
            "Output already exists; a build cannot erase unrelated files",
            "Choose a new output destination",
        )
        .into());
    }
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| {
        refusal(
            IO,
            format!("Cannot create output parent: {e}"),
            "Choose a writable output parent directory",
        )
    })?;
    let mut stage = tempfile::Builder::new()
        .prefix(".exact-site-")
        .tempdir_in(parent)
        .map_err(|e| {
            refusal(
                IO,
                format!("Cannot create staging directory: {e}"),
                "Choose a writable output parent",
            )
        })?;
    let mut artifacts = Vec::new();
    let mut measured = Vec::new();
    let mut compressed = BTreeMap::new();
    #[cfg(test)]
    let mut compression_bytes = 0;
    for name in &names {
        let path = stage.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| {
            refusal(
                IO,
                format!("Cannot create artifact directory: {e}"),
                "Restore write access to the output parent and retry",
            )
        })?;
        let write_refusal = |e| {
            refusal(
                IO,
                format!("Cannot write artifact {name}: {e}"),
                "Restore output write access and free disk space, then retry",
            )
        };
        let published = out.join(name);
        let asset = assets.get_mut(name);
        let (raw, brotli, revision) = if let Some(bytes) = files.get(name) {
            let revision = asset.as_ref().map_or_else(
                || format!("{:x}", Sha256::digest(bytes)),
                |asset| asset.digest.clone(),
            );
            let brotli = match compressed.entry(revision.clone()) {
                std::collections::btree_map::Entry::Occupied(size) => *size.get(),
                std::collections::btree_map::Entry::Vacant(size) => {
                    #[cfg(test)]
                    {
                        compression_bytes += bytes.len();
                    }
                    *size.insert(brotli_bytes(bytes)?)
                }
            };
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .and_then(|mut file| file.write_all(bytes))
                .map_err(write_refusal)?;
            (bytes.len() as u64, brotli, revision)
        } else {
            let asset = asset
                .as_ref()
                .expect("only a retained asset can lack file bytes");
            let (raw, brotli) = asset.reuse(&path).map_err(write_refusal)?;
            (raw, brotli, asset.digest.clone())
        };
        if let Some(asset) = asset {
            asset
                .installed(&path, published.clone(), brotli)
                .map_err(write_refusal)?;
        }
        artifacts.push(Artifact {
            path: published.to_string_lossy().into_owned(),
            revision,
            bytes: raw,
        });
        measured.push(json!({"file":name, "raw":raw, "brotli":brotli}));
    }
    let mut receipt = receipt.map(|r| r.stage(out, stage.path())).transpose()?;
    std::fs::rename(stage.path(), out).map_err(|e| {
        refusal(
            IO,
            format!("Cannot publish staging directory: {e}"),
            "Choose a new output destination in a writable parent and retry",
        )
    })?;
    stage.disable_cleanup(true);
    if let Some(receipt) = &mut receipt {
        receipt.disable_cleanup(true);
    }
    let mut outcome = Outcome::new(
        json!({"files":measured}),
        format!("Built {} files", names.len()),
    );
    outcome.artifacts = artifacts;
    #[cfg(test)]
    {
        outcome.result["compression_work"] = json!({
            "artifacts": compressed.len(), "bytes": compression_bytes
        });
    }
    Ok(outcome)
}

// Count the encoded stream without retaining a second copy of the artifact.
fn brotli_bytes(bytes: &[u8]) -> Result<usize, Box<Diagnostic>> {
    let encoder = brotlic::BrotliEncoderOptions::new()
        .quality(brotlic::Quality::best())
        .window_size(brotlic::WindowSize::new(22).expect("22 is a valid Brotli window"))
        .build()
        .map_err(|e| {
            refusal(
                IO,
                format!("Cannot configure Brotli: {e}"),
                "Use Brotli quality 11 and window 22",
            )
        })?;
    let mut encoder = brotlic::CompressorReader::with_encoder(encoder, bytes);
    std::io::copy(&mut encoder, &mut std::io::sink())
        .map(|count| count as usize)
        .map_err(|e| {
            refusal(
                IO,
                format!("Cannot measure Brotli output: {e}"),
                "Retry the build with readable artifact bytes",
            )
            .into()
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn identical_artifacts_share_brotli_measurement() {
        use super::{brotli_bytes, publish};
        let output = tempfile::tempdir().unwrap();
        let out = output.path().join("site");
        let one = b"home and the other route render the same HTML".to_vec();
        let two = b"different route bytes".to_vec();
        let files = [
            ("a.html".into(), one.clone()),
            ("b.html".into(), one.clone()),
            ("c.html".into(), two.clone()),
        ];
        let result = publish(&out, files.clone().into()).unwrap();
        assert_eq!(result.result["compression_work"]["artifacts"], 2);
        assert_eq!(
            result.result["compression_work"]["bytes"],
            one.len() + two.len()
        );
        for ((file, bytes), measured) in
            files.iter().zip(result.result["files"].as_array().unwrap())
        {
            assert_eq!(std::fs::read(out.join(file)).unwrap(), *bytes);
            assert_eq!(measured["brotli"], brotli_bytes(bytes).unwrap());
        }
        assert_eq!(result.artifacts[0].revision, result.artifacts[1].revision);
        assert_ne!(result.artifacts[0].revision, result.artifacts[2].revision);
    }

    #[test]
    fn hello_and_notes_build_without_a_runtime_on_path() {
        const CHILD: &str = "EXACT_BROTLI_NO_RUNTIME_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let empty = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "output::tests::hello_and_notes_build_without_a_runtime_on_path",
                    "--nocapture",
                ])
                .env("PATH", empty.path())
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        assert_eq!(
            std::process::Command::new("bun")
                .status()
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        for app in ["hello", "notes"] {
            let temp = tempfile::tempdir().unwrap();
            let result = crate::build(&crate::Build {
                app: root.join("apps").join(app),
                out: temp.path().join("site"),
                development: false,
                fragment: None,
            });
            assert_eq!(result.exit_code, 0, "{app}: {:?}", result.findings);
            let files = result.result["files"].as_array().unwrap();
            // Notes publishes three documents, its route table and four shared modules.
            assert_eq!(files.len(), if app == "hello" { 2 } else { 8 });
            for file in files {
                assert!(file["brotli"].as_u64().unwrap() > 0, "{app}: {file}");
            }
        }
    }
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod list_maximum_tests;
