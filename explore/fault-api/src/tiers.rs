//! Artifact-faithful effect tier qualification and JS simulator determinism
//! envelope (LLP 1201 D2, Decision A).
//!
//! Linked only into verification and test binaries (`0 B` in release apps, P9).
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Declared effect tier checked against a target's shipped artifact (LLP 1201 D2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtifactTier {
    Pure,
    DeterministicActor,
    External,
}

/// One deterministic violation found while qualifying a shipped artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierViolation {
    pub code: String,
    pub location: String,
    pub message: String,
}

/// Result of qualifying an artifact against LLP 1201 D2 rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierAuditReport {
    pub tier: ArtifactTier,
    pub qualified: bool,
    pub violations: Vec<TierViolation>,
}

impl TierAuditReport {
    fn from_violations(tier: ArtifactTier, violations: Vec<TierViolation>) -> Self {
        Self {
            tier,
            qualified: violations.is_empty(),
            violations,
        }
    }
}

/// Audits a native Rust crate directory (`Cargo.toml` + `src/**/*.rs`) for
/// `NativeAudited` qualification under LLP 1201 D2:
/// - `#![no_std]` and `#![forbid(unsafe_code)]` on `src/lib.rs`,
/// - zero forbidden ambient authority or hash-randomized containers
///   (`HashMap`, `HashSet`, `std::time`, `std::fs`, `std::net`, `std::env`,
///   `std::process`, `thread_local!`, `static mut`, `RandomState`),
/// - zero ambient OS/RNG crates in `[dependencies]`.
pub fn audit_native_rust_crate(
    crate_dir: &Path,
    tier: ArtifactTier,
) -> Result<TierAuditReport, String> {
    if tier == ArtifactTier::External {
        return Ok(TierAuditReport::from_violations(tier, Vec::new()));
    }
    let mut violations = Vec::new();

    let lib_rs = crate_dir.join("src/lib.rs");
    let lib_src = fs::read_to_string(&lib_rs)
        .map_err(|e| format!("cannot read {}: {e}", lib_rs.display()))?;
    if !lib_src.contains("#![no_std]") {
        violations.push(TierViolation {
            code: "native-missing-no-std".into(),
            location: "src/lib.rs".into(),
            message: "NativeAudited crate must declare #![no_std] in src/lib.rs".into(),
        });
    }
    if !lib_src.contains("#![forbid(unsafe_code)]") {
        violations.push(TierViolation {
            code: "native-missing-forbid-unsafe".into(),
            location: "src/lib.rs".into(),
            message: "NativeAudited crate must declare #![forbid(unsafe_code)] in src/lib.rs"
                .into(),
        });
    }

    let cargo_toml = crate_dir.join("Cargo.toml");
    let manifest = fs::read_to_string(&cargo_toml)
        .map_err(|e| format!("cannot read {}: {e}", cargo_toml.display()))?;
    audit_normal_dependencies(&manifest, &mut violations);

    let mut rs_files = Vec::new();
    collect_rs_files(&crate_dir.join("src"), &mut rs_files)?;
    rs_files.sort();
    for file in rs_files {
        let rel = file
            .strip_prefix(crate_dir)
            .unwrap_or(&file)
            .display()
            .to_string();
        let text = fs::read_to_string(&file)
            .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        audit_rust_source(&rel, &text, &mut violations);
    }

    Ok(TierAuditReport::from_violations(tier, violations))
}

fn audit_normal_dependencies(manifest: &str, violations: &mut Vec<TierViolation>) {
    const FORBIDDEN_DEPS: &[&str] = &["rand", "getrandom", "reqwest", "tokio", "async-std", "ureq"];
    let mut in_deps = false;
    for raw in manifest.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            in_deps = line == "[dependencies]";
            continue;
        }
        if !in_deps {
            continue;
        }
        if let Some((key, _)) = line.split_once('=') {
            let dep = key.trim();
            if FORBIDDEN_DEPS.contains(&dep) {
                violations.push(TierViolation {
                    code: "native-forbidden-dependency".into(),
                    location: "Cargo.toml".into(),
                    message: format!("NativeAudited crate may not depend on ambient crate `{dep}`"),
                });
            }
        }
    }
}

fn audit_rust_source(rel: &str, text: &str, violations: &mut Vec<TierViolation>) {
    const FORBIDDEN_PATTERNS: &[(&str, &str)] = &[
        ("HashMap", "native-forbidden-hashmap"),
        ("HashSet", "native-forbidden-hashset"),
        ("RandomState", "native-forbidden-random-state"),
        ("std::time", "native-forbidden-std-time"),
        ("SystemTime", "native-forbidden-std-time"),
        ("Instant::now", "native-forbidden-std-time"),
        ("std::fs", "native-forbidden-std-fs"),
        ("std::net", "native-forbidden-std-net"),
        ("std::env", "native-forbidden-std-env"),
        ("std::process", "native-forbidden-std-process"),
        ("thread_local!", "native-forbidden-thread-local"),
        ("static mut ", "native-forbidden-static-mut"),
    ];

    let mut in_cfg_test = false;
    for (idx, raw) in text.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with("#[cfg(test)]") || trimmed.starts_with("#[cfg(all(test") {
            in_cfg_test = true;
            continue;
        }
        if in_cfg_test || trimmed.starts_with("//") {
            continue;
        }
        let code_part = trimmed.split("//").next().unwrap_or("");
        for (needle, code) in FORBIDDEN_PATTERNS {
            if contains_token(code_part, needle) {
                violations.push(TierViolation {
                    code: (*code).to_owned(),
                    location: format!("{rel}:{}", idx + 1),
                    message: format!("forbidden ambient or nondeterministic construct `{needle}`"),
                });
            }
        }
    }
}

fn contains_token(line: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = line[start..].find(needle) {
        let abs = start + pos;
        let before_ok = abs == 0
            || !line[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after = abs + needle.len();
        let after_ok = after >= line.len()
            || !line[after..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle.len();
    }
    false
}

fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if file_name == "tests.rs" || file_name.ends_with("_tests.rs") {
                continue;
            }
            out.push(path);
        }
    }
    Ok(())
}

/// Audits a compiled WebAssembly binary for `Pure` web Rust qualification
/// (`toolchain/web-bake` zero-import wasm contract, LLP 1201 D2).
pub fn audit_pure_wasm_bytes(bytes: &[u8]) -> TierAuditReport {
    let mut violations = Vec::new();
    if bytes.len() < 8 || &bytes[0..8] != b"\0asm\x01\0\0\0" {
        violations.push(TierViolation {
            code: "wasm-invalid-header".into(),
            location: "module".into(),
            message: "not a valid WebAssembly v1 binary".into(),
        });
        return TierAuditReport::from_violations(ArtifactTier::Pure, violations);
    }

    let mut pos = 8usize;
    while pos < bytes.len() {
        let section_id = bytes[pos];
        pos += 1;
        let Some((section_len, next_pos)) = read_leb_u32(bytes, pos) else {
            violations.push(TierViolation {
                code: "wasm-truncated-section".into(),
                location: format!("offset:{pos}"),
                message: "truncated WebAssembly section length".into(),
            });
            break;
        };
        pos = next_pos;
        let end = pos.saturating_add(section_len as usize);
        if end > bytes.len() {
            violations.push(TierViolation {
                code: "wasm-truncated-section".into(),
                location: format!("offset:{pos}"),
                message: "WebAssembly section extends past end of binary".into(),
            });
            break;
        }
        // Section ID 2 is the Import section.
        if section_id == 2 {
            let count = read_leb_u32(bytes, pos).map(|(n, _)| n).unwrap_or(1);
            if count > 0 {
                violations.push(TierViolation {
                    code: "wasm-nonzero-imports".into(),
                    location: format!("section:import(offset:{pos})"),
                    message: format!(
                        "Pure web-bake wasm module declares {count} import(s); must declare zero imports"
                    ),
                });
            }
        }
        pos = end;
    }

    TierAuditReport::from_violations(ArtifactTier::Pure, violations)
}

fn read_leb_u32(bytes: &[u8], mut pos: usize) -> Option<(u32, usize)> {
    let mut result = 0u32;
    let mut shift = 0u32;
    loop {
        let byte = *bytes.get(pos)?;
        pos += 1;
        result |= u32::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some((result, pos));
        }
        shift += 7;
        if shift >= 35 {
            return None;
        }
    }
}

/// Audits a JS/TS module source string for deterministic simulator admission
/// (LLP 1201 Decision A & D2):
/// - bans `WeakRef` and `FinalizationRegistry` during deterministic replay,
/// - for `Pure` JS, bans top-level mutable bindings (`let`/`var`) and `globalThis` mutation.
pub fn audit_js_module(source: &str, tier: ArtifactTier) -> TierAuditReport {
    let mut violations = Vec::new();
    if tier == ArtifactTier::External {
        return TierAuditReport::from_violations(tier, violations);
    }
    let mut brace_depth = 0i32;
    for (idx, raw) in source.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        let code = trimmed.split("//").next().unwrap_or("");
        if contains_token(code, "WeakRef") {
            violations.push(TierViolation {
                code: "js-forbidden-weakref".into(),
                location: format!("line:{}", idx + 1),
                message: "WeakRef is banned under the simulator determinism envelope".into(),
            });
        }
        if contains_token(code, "FinalizationRegistry") {
            violations.push(TierViolation {
                code: "js-forbidden-finalization-registry".into(),
                location: format!("line:{}", idx + 1),
                message: "FinalizationRegistry is banned under the simulator determinism envelope"
                    .into(),
            });
        }
        if tier == ArtifactTier::Pure && brace_depth == 0 {
            let decl = code.strip_prefix("export ").unwrap_or(code).trim_start();
            if decl.starts_with("let ") || decl.starts_with("var ") {
                violations.push(TierViolation {
                    code: "js-pure-top-level-mutable".into(),
                    location: format!("line:{}", idx + 1),
                    message: "Pure JS module must not declare top-level mutable bindings".into(),
                });
            }
            if code.contains("globalThis.") && code.contains('=') {
                violations.push(TierViolation {
                    code: "js-pure-global-mutation".into(),
                    location: format!("line:{}", idx + 1),
                    message: "Pure JS module must not mutate globalThis".into(),
                });
            }
        }
        for ch in code.chars() {
            match ch {
                '{' => brace_depth += 1,
                '}' => brace_depth = (brace_depth - 1).max(0),
                _ => {}
            }
        }
    }
    TierAuditReport::from_violations(tier, violations)
}

/// Emits the JS simulator determinism envelope prelude (LLP 1201 Decision A):
/// pins `Date.now`/`new Date`, `Math.random`, and `crypto.getRandomValues` /
/// `crypto.randomUUID` to `(seed, clock_ms)` and bans `WeakRef` / `FinalizationRegistry`.
pub fn js_determinism_envelope_prelude(seed: u64, clock_ms: u64) -> String {
    let seed32 = (seed as u32) ^ ((seed >> 32) as u32);
    format!(
        r#"(() => {{
  let __exactClockMs = {clock_ms};
  let __exactPrng = {seed32} >>> 0;
  function __nextU32() {{
    __exactPrng = (__exactPrng + 0x6d2b79f5) >>> 0;
    let t = Math.imul(__exactPrng ^ (__exactPrng >>> 15), 1 | __exactPrng);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0);
  }}
  const __RealDate = globalThis.Date;
  class __DeterministicDate extends __RealDate {{
    constructor(...args) {{
      if (args.length === 0) super(__exactClockMs);
      else super(...args);
    }}
    static now() {{ return __exactClockMs; }}
  }}
  globalThis.Date = __DeterministicDate;
  Math.random = () => __nextU32() / 4294967296;
  const __detCrypto = {{
    getRandomValues(arr) {{
      for (let i = 0; i < arr.length; i++) arr[i] = __nextU32() & 0xff;
      return arr;
    }},
    randomUUID() {{
      const b = new Uint8Array(16);
      this.getRandomValues(b);
      b[6] = (b[6] & 0x0f) | 0x40;
      b[8] = (b[8] & 0x3f) | 0x80;
      const hex = Array.from(b, x => x.toString(16).padStart(2, '0')).join('');
      return `${{hex.slice(0,8)}}-${{hex.slice(8,12)}}-${{hex.slice(12,16)}}-${{hex.slice(16,20)}}-${{hex.slice(20)}}`;
    }},
  }};
  Object.defineProperty(globalThis, 'crypto', {{ value: __detCrypto, configurable: true }});
  const __banned = name => function() {{ throw new Error(`determinism-envelope: ${{name}} is banned during deterministic replay`); }};
  globalThis.WeakRef = __banned('WeakRef');
  globalThis.FinalizationRegistry = __banned('FinalizationRegistry');
  globalThis.__exactSetClockMs = ms => {{ __exactClockMs = ms; }};
}})();
"#
    )
}
