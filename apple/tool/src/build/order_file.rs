//! Fail-closed `-Xlinker -order_file` validation, invocation-private staging, and
//! link-map ordering verification (LLP 1237.001 D3, LLP 1172.003 step 13).

use crate::{Failure, Result};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum accepted launch order file size (4 MiB).
pub const MAX_ORDER_FILE_BYTES: usize = 4 * 1024 * 1024;

static NEXT_STAGE_NONCE: AtomicU64 = AtomicU64::new(1);

/// Validated launch order file with canonical symbol list and frozen bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedOrderFile {
    bytes: Vec<u8>,
    symbols: Vec<String>,
}

impl ValidatedOrderFile {
    /// Reads and validates an order file fail-closed before linking (`P13`).
    pub fn load(path: &Path) -> Result<Self> {
        let meta = fs::metadata(path).map_err(|e| {
            Failure::Internal(format!(
                "cannot read order file {}: {e}; supply an existing regular order file",
                path.display()
            ))
        })?;
        if !meta.is_file() {
            return Err(Failure::Internal(format!(
                "order file {} is not a regular file; supply a regular UTF-8 order file",
                path.display()
            )));
        }
        if meta.len() as usize > MAX_ORDER_FILE_BYTES {
            return Err(Failure::Internal(format!(
                "order file {} exceeds {MAX_ORDER_FILE_BYTES} bytes; trim duplicate or cold symbols",
                path.display()
            )));
        }
        let bytes = fs::read(path).map_err(|e| {
            Failure::Internal(format!(
                "cannot read order file {}: {e}; check permissions",
                path.display()
            ))
        })?;
        Self::parse_bytes(bytes, &path.display().to_string())
    }

    /// Validates raw order-file bytes (UTF-8, non-empty, no NUL bytes, at least one symbol).
    pub fn parse_bytes(bytes: Vec<u8>, label: &str) -> Result<Self> {
        if bytes.is_empty() {
            return Err(Failure::Internal(format!(
                "order file {label} is empty; record launch symbols before linking"
            )));
        }
        if bytes.len() > MAX_ORDER_FILE_BYTES {
            return Err(Failure::Internal(format!(
                "order file {label} exceeds {MAX_ORDER_FILE_BYTES} bytes"
            )));
        }
        if bytes.contains(&0) {
            return Err(Failure::Internal(format!(
                "order file {label} contains a NUL byte; supply plain UTF-8 symbol names"
            )));
        }
        let text = String::from_utf8(bytes.clone()).map_err(|_| {
            Failure::Internal(format!(
                "order file {label} is not valid UTF-8; supply UTF-8 symbol names"
            ))
        })?;
        let mut symbols = Vec::new();
        for raw_line in text.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            // Strip optional `arch:` or `object.o:` prefixes supported by ld64 `-order_file`.
            let symbol = trimmed.rsplit(':').next().unwrap_or(trimmed).trim();
            if symbol.is_empty() || symbol.chars().any(char::is_whitespace) {
                return Err(Failure::Internal(format!(
                    "order file {label} has malformed symbol line {trimmed:?}; list one symbol per line"
                )));
            }
            symbols.push(symbol.to_owned());
        }
        if symbols.is_empty() {
            return Err(Failure::Internal(format!(
                "order file {label} lists zero symbols; include at least one launch symbol"
            )));
        }
        Ok(Self { bytes, symbols })
    }

    pub fn symbols(&self) -> &[String] {
        &self.symbols
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Stages the validated bytes into an invocation-private file inside `dir` that is
    /// automatically removed on drop (closing TOCTOU and concurrent-build overwrite races).
    pub fn stage_private(&self, dir: &Path) -> Result<StagedOrderFile> {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let pid = std::process::id();
        for _ in 0..64 {
            let nonce = NEXT_STAGE_NONCE.fetch_add(1, Ordering::Relaxed);
            let candidate = dir.join(format!(".exact-order-{pid}-{nonce}.order"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(mut file) => {
                    if let Err(e) = file.write_all(&self.bytes).and_then(|()| file.flush()) {
                        let _ = fs::remove_file(&candidate);
                        return Err(Failure::Internal(format!(
                            "cannot write staged order file {}: {e}",
                            candidate.display()
                        )));
                    }
                    return Ok(StagedOrderFile {
                        path: candidate,
                        symbols: self.symbols.clone(),
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(Failure::Internal(format!(
                        "cannot create staged order file {}: {e}",
                        candidate.display()
                    )));
                }
            }
        }
        Err(Failure::Internal(
            "could not allocate unique staged order file name".into(),
        ))
    }
}

/// Environment variable enabling an opt-in ld64 launch order file (`LLP 1237.001` D3).
pub const ORDER_FILE_ENV: &str = "EXACT_APPLE_ORDER_FILE";

/// Invocation-private staged order file cleaned up automatically on drop.
pub struct StagedOrderFile {
    path: PathBuf,
    symbols: Vec<String>,
}

impl StagedOrderFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the exact `swiftc` linker arguments to apply this order file.
    pub fn linker_args(&self) -> [String; 4] {
        [
            "-Xlinker".into(),
            "-order_file".into(),
            "-Xlinker".into(),
            self.path.display().to_string(),
        ]
    }

    /// Verifies the linked binary's ld64 `-map` output against this staged order file.
    pub fn verify_link_map(&self, link_map: &Path) -> Result<()> {
        let bytes = fs::read(link_map).map_err(|e| {
            Failure::Internal(format!(
                "cannot read link map {} to verify order file: {e}",
                link_map.display()
            ))
        })?;
        verify_link_map_order(&bytes, &self.symbols)
    }
}

/// Stages an opt-in order file from `path` (when `Some`) into `out` and appends its
/// `-Xlinker -order_file` arguments to `args`. Adds zero arguments when `path` is `None`.
pub fn stage_optional(
    path: Option<&Path>,
    out: &Path,
    args: &mut Vec<String>,
) -> Result<Option<StagedOrderFile>> {
    let Some(path) = path else {
        return Ok(None);
    };
    if path.as_os_str().is_empty() {
        return Err(Failure::Internal(format!(
            "{ORDER_FILE_ENV} is set to an empty path; unset it or supply a valid order file"
        )));
    }
    let validated = ValidatedOrderFile::load(path)?;
    let staged = validated.stage_private(out)?;
    args.extend(staged.linker_args());
    Ok(Some(staged))
}

/// Stages an opt-in order file when `EXACT_APPLE_ORDER_FILE` is set in the environment.
pub fn stage_if_configured(out: &Path, args: &mut Vec<String>) -> Result<Option<StagedOrderFile>> {
    let env_path = std::env::var_os(ORDER_FILE_ENV).map(PathBuf::from);
    stage_optional(env_path.as_deref(), out, args)
}

/// Appends the standard Apple executable linker tail (`-dead_strip`, `-no_adhoc_codesign`,
/// `-map`, optional `-order_file` when `EXACT_APPLE_ORDER_FILE` is set, and `-o <executable>`).
pub fn append_link_tail(
    out: &Path,
    executable: &Path,
    args: &mut Vec<String>,
) -> Result<Option<StagedOrderFile>> {
    args.extend(
        [
            "-Xlinker",
            "-dead_strip",
            "-Xlinker",
            "-no_adhoc_codesign",
            "-Xlinker",
            "-map",
            "-Xlinker",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    args.push(out.join("link.map").display().to_string());
    let staged = stage_if_configured(out, args)?;
    args.extend(["-o".into(), executable.display().to_string()]);
    Ok(staged)
}

impl Drop for StagedOrderFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Verifies against an ld64 link map (`-Xlinker -map`) that every requested symbol in
/// `expected_symbols` resolved in the live `# Symbols:` section and appears in non-decreasing
/// address order (LLP 1237.001 D3).
pub fn verify_link_map_order(map: &[u8], expected_symbols: &[String]) -> Result<()> {
    let text = String::from_utf8_lossy(map);
    let mut in_symbols = false;
    let mut addresses: HashMap<String, u64> = HashMap::new();
    for line in text.lines() {
        if let Some(header) = line.strip_prefix("# ") {
            in_symbols = header == "Symbols:";
            continue;
        }
        if !in_symbols || line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let Some(addr_str) = parts.next() else {
            continue;
        };
        let _size = parts.next();
        let Some(rest) = parts.next() else {
            continue;
        };
        let Some((_, sym)) = rest.split_once(']') else {
            continue;
        };
        let sym = sym.trim();
        let Some(hex) = addr_str.trim().strip_prefix("0x") else {
            continue;
        };
        if let Ok(addr) = u64::from_str_radix(hex, 16) {
            addresses.entry(sym.to_owned()).or_insert(addr);
        }
    }

    let mut prev: Option<(&str, u64)> = None;
    for sym in expected_symbols {
        let Some(&addr) = addresses.get(sym.as_str()) else {
            return Err(Failure::Internal(format!(
                "order file symbol `{sym}` did not resolve in the live link map; regenerate the order file for this binary"
            )));
        };
        if let Some((prev_sym, prev_addr)) = prev {
            if addr < prev_addr {
                return Err(Failure::Internal(format!(
                    "order file symbol `{sym}` landed at 0x{addr:x} before `{prev_sym}` at 0x{prev_addr:x}; verify ld64 -order_file application"
                )));
            }
        }
        prev = Some((sym.as_str(), addr));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_file_refuses_invalid_inputs_fail_closed() {
        assert!(ValidatedOrderFile::parse_bytes(vec![], "empty").is_err());
        assert!(
            ValidatedOrderFile::parse_bytes(b"# only comments\n\n".to_vec(), "comments").is_err()
        );
        assert!(ValidatedOrderFile::parse_bytes(b"_main\0_foo\n".to_vec(), "nul").is_err());
        assert!(ValidatedOrderFile::parse_bytes(vec![0xff, 0xfe], "utf8").is_err());
        assert!(ValidatedOrderFile::parse_bytes(b"_bad symbol\n".to_vec(), "space").is_err());
    }

    #[test]
    fn order_file_stages_privately_and_cleans_up_on_drop() {
        let dir = std::env::temp_dir().join(format!("exact-order-test-{}", std::process::id()));
        let parsed = ValidatedOrderFile::parse_bytes(
            b"# launch order\n_main\narm64:_exact_session_create\n".to_vec(),
            "launch.order",
        )
        .unwrap();
        assert_eq!(parsed.symbols(), &["_main", "_exact_session_create"]);

        let path_a;
        let path_b;
        {
            let a = parsed.stage_private(&dir).unwrap();
            let b = parsed.stage_private(&dir).unwrap();
            assert_ne!(
                a.path(),
                b.path(),
                "concurrent invocations must get distinct private staging paths"
            );
            path_a = a.path().to_path_buf();
            path_b = b.path().to_path_buf();
            assert!(path_a.exists() && path_b.exists());
            let args = a.linker_args();
            assert_eq!(args[0], "-Xlinker");
            assert_eq!(args[1], "-order_file");
            assert_eq!(args[2], "-Xlinker");
            assert_eq!(args[3], path_a.display().to_string());
        }
        assert!(
            !path_a.exists() && !path_b.exists(),
            "staged files must clean up on drop"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn link_map_verifier_enforces_resolution_and_order() {
        let map = b"# Object files:\n[  1] app.o\n# Symbols:\n0x1000\t0x10\t[  1] _main\n0x1010\t0x20\t[  1] _exact_session_create\n0x1030\t0x10\t[  1] _exact_session_open\n";
        let ordered = vec![
            "_main".into(),
            "_exact_session_create".into(),
            "_exact_session_open".into(),
        ];
        assert!(verify_link_map_order(map, &ordered).is_ok());

        // W1 seed: out-of-order symbols refused.
        let swapped = vec!["_exact_session_open".into(), "_main".into()];
        assert!(verify_link_map_order(map, &swapped).is_err());

        // W1 seed: unresolved symbol refused.
        let missing = vec!["_main".into(), "_nonexistent_symbol".into()];
        assert!(verify_link_map_order(map, &missing).is_err());
    }

    #[test]
    fn optional_order_file_adds_zero_args_when_unset_and_fails_closed_when_invalid() {
        let dir = std::env::temp_dir().join(format!("exact-order-opt-{}", std::process::id()));
        let mut args = vec!["swiftc".to_owned()];
        let none = stage_optional(None, &dir, &mut args).unwrap();
        assert!(none.is_none());
        assert_eq!(args, ["swiftc"]);

        // Empty path fails closed.
        assert!(stage_optional(Some(Path::new("")), &dir, &mut args).is_err());
        assert_eq!(args, ["swiftc"]);

        // Missing file fails closed.
        assert!(stage_optional(Some(&dir.join("does-not-exist.order")), &dir, &mut args).is_err());
        assert_eq!(args, ["swiftc"]);

        // Valid file stages privately, appends 4 linker args, and verifies link.map.
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("launch.order");
        fs::write(&src, "_main\n_exact_session_create\n").unwrap();
        let map_path = dir.join("link.map");
        fs::write(
            &map_path,
            "# Symbols:\n0x1000\t0x10\t[  1] _main\n0x1010\t0x20\t[  1] _exact_session_create\n",
        )
        .unwrap();
        let staged = stage_optional(Some(&src), &dir, &mut args)
            .unwrap()
            .expect("valid order file should stage");
        assert_eq!(args.len(), 5);
        assert_eq!(args[1], "-Xlinker");
        assert_eq!(args[2], "-order_file");
        assert!(staged.verify_link_map(&map_path).is_ok());
        drop(staged);
        let _ = fs::remove_dir_all(&dir);
    }
}
