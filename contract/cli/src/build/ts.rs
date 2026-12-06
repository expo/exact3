use super::{error, parent, Options};
use contract::CompileError;
use serde_json::{json, Value};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BUNDLE: &str = "app.bundle.mjs";
const MANIFEST: &str = "app.bundle.json";
const BYTECODE: &str = "app.ibc";

pub(super) struct BuiltTs {
    bundle: String,
    manifest: String,
    bytecode: Option<Vec<u8>>,
}

fn decode_hex(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err("odd-length hex bytecode payload".into());
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| "invalid hex digit in bytecode payload".to_string())?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| "invalid hex digit in bytecode payload".to_string())?;
        out.push(((hi << 4) | lo) as u8);
    }
    Ok(out)
}

fn driver() -> Option<PathBuf> {
    let directory = std::env::var_os("EXACT_TS_TOOLS_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let cache = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .or_else(|| std::env::var_os("USERPROFILE"))
                        .map(|home| PathBuf::from(home).join(".cache"))
                })?;
            Some(cache.join("exact/ts-tools"))
        })?;
    directory
        .join("bin/exact-ts-build")
        .with_extension(std::env::consts::EXE_EXTENSION)
        .canonicalize()
        .ok()
        .filter(|path| path.is_file())
}

pub(super) fn build(
    options: &Options<'_>,
    plan: &exact_plan::Plan,
    module: &Path,
    types: &str,
) -> Result<BuiltTs, CompileError> {
    let driver = driver().ok_or_else(|| {
        error(
            "contract-ts-tools-missing",
            "TypeScript native driver unavailable; run `exact toolchain install ts-tools` or set `EXACT_TS_TOOLS_DIR`".into(),
            module.to_str(),
        )
    })?;
    let request = json!({
        "app_dir": parent(module),
        "contract_dts": types,
        "sources": plan.sources.iter().map(|row| plan.str(row.name)).filter(|name|
            !exact_plan::host_owned_source(name)
            && plan.module_named(name).is_none() && plan.fetch_named(name).is_none()
        ).collect::<Vec<_>>(),
        "dep_root": options.dep_root,
        "dev": options.dev,
        "skip_typecheck": options.skip_typecheck,
    });
    let io_error = |message| error("contract-ts-driver", message, module.to_str());
    let request = serde_json::to_vec(&request).map_err(|e| io_error(e.to_string()))?;
    let mut child = Command::new(driver)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| io_error(e.to_string()))?;
    let written = child.stdin.take().unwrap().write_all(&request);
    let response = child
        .wait_with_output()
        .map_err(|e| io_error(e.to_string()))?;
    if !response.status.success() {
        return Err(io_error(String::from_utf8_lossy(&response.stderr).into()));
    }
    written.map_err(|e| io_error(e.to_string()))?;
    let response: Result<Vec<String>, Value> = serde_json::from_slice(&response.stdout)
        .map_err(|e| io_error(format!("invalid TypeScript driver result: {e}")))?;
    let parts = response.map_err(|refusal| {
        let mut diagnostic = error(
            refusal["code"].as_str().unwrap_or("contract-ts-driver"),
            refusal["message"]
                .as_str()
                .unwrap_or("invalid TypeScript driver refusal")
                .into(),
            module.to_str(),
        );
        let location = &refusal["location"];
        if let (Some(file), Some(line), Some(col)) = (
            location["file"].as_str(),
            location["line"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok()),
            location["col"].as_u64().and_then(|n| u32::try_from(n).ok()),
        ) {
            diagnostic.file = Some(Path::new(file).into());
            diagnostic.span = contract_syntax::Span::point(line, col);
        }
        diagnostic
    })?;
    let mut parts = parts.into_iter();
    let (Some(bundle), Some(manifest)) = (parts.next(), parts.next()) else {
        return Err(io_error(
            "invalid TypeScript driver result: expected bundle and manifest".into(),
        ));
    };
    let bytecode = match (parts.next(), parts.next()) {
        (None, _) => None,
        (Some(hex), None) => Some(decode_hex(&hex).map_err(io_error)?),
        (Some(_), Some(_)) => {
            return Err(io_error(
                "invalid TypeScript driver result: unexpected extra payload".into(),
            ));
        }
    };
    Ok(BuiltTs {
        bundle,
        manifest,
        bytecode,
    })
}

pub(super) fn publish(
    output: &Path,
    plan: &[u8],
    map: Option<(&Path, &[u8])>,
    built: &BuiltTs,
    declaration: Option<(&Path, &[u8])>,
) -> Result<(), CompileError> {
    let dir = parent(output);
    let publication = [
        Some((dir.join(BUNDLE), built.bundle.as_bytes())),
        Some((dir.join(MANIFEST), built.manifest.as_bytes())),
        built
            .bytecode
            .as_deref()
            .map(|bytes| (dir.join(BYTECODE), bytes)),
        map.map(|(path, bytes)| (path.to_owned(), bytes)),
        declaration.map(|(path, bytes)| (path.to_owned(), bytes)),
        Some((output.to_owned(), plan)),
    ];
    let mut staged = Vec::new();
    for (path, bytes) in publication.into_iter().flatten() {
        staged.push(Artifact::prepare(path, bytes)?);
    }
    for index in 0..staged.len() {
        let artifact = &staged[index];
        if let Err(cause) = fs::rename(artifact.stage.join("new"), &artifact.path) {
            let path = artifact.path.clone();
            let mut message = cause.to_string();
            for previous in staged[..index].iter_mut().rev() {
                if let Err(cause) = previous.restore() {
                    previous.keep_backup = true;
                    message.push_str(&format!(
                        "; rollback failed, see {}: {cause}",
                        previous.stage.display()
                    ));
                }
            }
            return Err(output_error(&path, message));
        }
    }
    Ok(())
}

fn output_error(path: &Path, cause: impl std::fmt::Display) -> CompileError {
    error("contract-output-write", cause.to_string(), path.to_str())
}

struct Artifact {
    path: PathBuf,
    stage: PathBuf,
    had_file: bool,
    keep_backup: bool,
}

impl Artifact {
    fn prepare(path: PathBuf, bytes: &[u8]) -> Result<Self, CompileError> {
        let name = path
            .file_name()
            .ok_or_else(|| output_error(&path, "output must name a file"))?;
        let stage = parent(&path).join(format!(".{}.exact-publication", name.to_string_lossy()));
        fs::create_dir(&stage).map_err(|e| output_error(&path, e))?;
        let mut artifact = Self {
            path,
            stage,
            had_file: false,
            keep_backup: false,
        };
        let refusal = |e| output_error(&artifact.path, e);
        match fs::symlink_metadata(&artifact.path) {
            Ok(meta) if meta.is_file() => {
                fs::hard_link(&artifact.path, artifact.stage.join("old")).map_err(refusal)?;
                artifact.had_file = true;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(refusal(e)),
            Ok(_) => {
                return Err(output_error(
                    &artifact.path,
                    "output destination must be a regular file",
                ))
            }
        }
        fs::write(artifact.stage.join("new"), bytes).map_err(refusal)?;
        Ok(artifact)
    }

    fn restore(&self) -> io::Result<()> {
        if self.had_file {
            fs::rename(self.stage.join("old"), &self.path)
        } else {
            fs::remove_file(&self.path)
        }
    }
}

impl Drop for Artifact {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.stage.join("new"));
        if !self.keep_backup {
            let _ = fs::remove_file(self.stage.join("old"));
            let _ = fs::remove_dir(&self.stage);
        }
    }
}
