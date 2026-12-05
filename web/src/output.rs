use crate::diagnostic::{refusal, IO};
use crate::projection::{escape, Page};
use exact_diag::Diagnostic;
use exact_op::{Artifact, Outcome};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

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

pub(crate) fn default_not_found(lang: &str) -> Vec<u8> {
    let mut page = Page::default();
    page.html.push_str("<h1>Not found</h1>");
    (open_document("Not found", lang, &page, ("", ""), "", false) + DOCUMENT_END).into_bytes()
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
    format!("<!doctype html><html lang=\"{}\"><head><meta charset=\"utf-8\"><title>{}</title><meta name=\"viewport\" content=\"width=device-width,initial-scale=1{viewport}\"><link rel=\"icon\" href=\"data:,\">{order}<style{editable}>{css}{DOCUMENT_BASE_CSS}</style>{description}{}</head><body{mode}>{markup}{launch}{scripts}", escape(lang), escape(title), page.scheme_head)
}

#[cfg(test)]
pub(crate) fn publish(
    out: &Path,
    files: BTreeMap<String, Vec<u8>>,
) -> Result<Outcome, Box<Diagnostic>> {
    publish_recorded(out, files, None, &mut Default::default())
}

pub(crate) fn publish_recorded(
    out: &Path,
    files: BTreeMap<String, Vec<u8>>,
    receipt: Option<crate::build_record::Receipt>,
    assets: &mut crate::assets::Cache,
) -> Result<Outcome, Box<Diagnostic>> {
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
    let names: Vec<String> = files
        .keys()
        .chain(assets.keys())
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    // Precompute Brotli measurements and SHA-256 digests in parallel for large builds.
    let mut precomputed: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let uncached: Vec<(&String, &Vec<u8>)> = files
        .iter()
        .filter(|(name, _)| !assets.contains_key(*name))
        .collect();
    if uncached.len() >= 16 {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(uncached.len());
        if workers > 1 {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let uncached_slice = uncached.as_slice();
            let mut results: Vec<Result<Vec<(String, (usize, String))>, Box<Diagnostic>>> =
                Vec::with_capacity(workers);
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(workers);
                for _ in 0..workers {
                    handles.push(scope.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(&(name, bytes)) = uncached_slice.get(i) else {
                                break;
                            };
                            let brotli = brotli_bytes(bytes)?;
                            let digest = format!("{:x}", Sha256::digest(bytes));
                            local.push((name.clone(), (brotli, digest)));
                        }
                        Ok::<_, Box<Diagnostic>>(local)
                    }));
                }
                for handle in handles {
                    results.push(handle.join().expect("brotli worker panicked"));
                }
            });
            for batch in results {
                for (name, entry) in batch? {
                    precomputed.insert(name, entry);
                }
            }
        }
    }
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
            let (brotli, revision) = if let Some((b, rev)) = precomputed.remove(name) {
                (b, rev)
            } else {
                let brotli = brotli_bytes(bytes)?;
                let revision = asset.as_ref().map_or_else(
                    || format!("{:x}", Sha256::digest(bytes)),
                    |asset| asset.digest.clone(),
                );
                (brotli, revision)
            };
            std::fs::write(&path, bytes).map_err(write_refusal)?;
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
            // Static builds include the per-build CSP manifest (csp.json) and portable _headers.
            assert_eq!(files.len(), if app == "hello" { 4 } else { 6 });
            for file in files {
                assert!(file["brotli"].as_u64().unwrap() > 0, "{app}: {file}");
            }
        }
    }
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod list_maximum_tests;
