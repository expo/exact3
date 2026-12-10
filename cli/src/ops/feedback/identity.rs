//! Workspace identity (`workspaceId`), ephemeral/sandbox detection, and per-user standing consent
//! for `exact feedback` (zero process-wide mutable state, P12).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConsentMode {
    #[default]
    Ask,
    Local,
    Always,
    Never,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectConsent {
    pub mode: ConsentMode,
    #[serde(default)]
    pub include_surface: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cohort_project_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FeedbackConfigFile {
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectConsent>,
    #[serde(default)]
    pub allow_source_disclosure: bool,
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex_encode(&digest)
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn mint_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{}-{}-{}-{}-{}",
        hex_encode(&b[0..4]),
        hex_encode(&b[4..6]),
        hex_encode(&b[6..8]),
        hex_encode(&b[8..10]),
        hex_encode(&b[10..16])
    )
}

pub fn config_root_dir() -> PathBuf {
    if let Ok(d) = env::var("EXACT3_FEEDBACK_CONFIG_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg);
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".config");
        }
    }
    env::temp_dir().join("exact3-config")
}

pub fn consent_config_path() -> PathBuf {
    config_root_dir().join("exact3").join("feedback.json")
}

pub fn salt_file_path() -> PathBuf {
    config_root_dir().join("expo-feedback").join("salt")
}

pub fn is_globally_disabled() -> bool {
    env::var("EXACT3_FEEDBACK")
        .ok()
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off" | "never"
            )
        })
        .unwrap_or(false)
}

pub fn is_ephemeral_env() -> bool {
    const MARKERS: &[&str] = &[
        "CI",
        "GITHUB_ACTIONS",
        "KUBERNETES_SERVICE_HOST",
        "BUILDKITE",
        "CIRCLECI",
        "GITLAB_CI",
        "EXACT3_SANDBOX",
    ];
    for k in MARKERS {
        if let Ok(v) = env::var(k) {
            if !v.trim().is_empty() && v.trim() != "0" && !v.trim().eq_ignore_ascii_case("false") {
                return true;
            }
        }
    }
    Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists()
}

pub fn is_agent_sandbox_env() -> bool {
    is_ephemeral_env()
        || env::var("EXACT3_AGENT_SANDBOX")
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false)
}

pub fn git_common_dir(project_dir: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--git-common-dir"])
        .current_dir(project_dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

pub fn git_toplevel(project_dir: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(project_dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

pub fn canonical_project_key(project_dir: &Path) -> String {
    if let Some(common) = git_common_dir(project_dir) {
        let abs = if common.is_absolute() {
            common
        } else {
            project_dir.join(common)
        };
        if let Ok(canon) = fs::canonicalize(&abs) {
            return canon.to_string_lossy().into_owned();
        }
        return abs.to_string_lossy().into_owned();
    }
    fs::canonicalize(project_dir)
        .unwrap_or_else(|_| project_dir.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub fn load_or_create_machine_salt() -> Result<Vec<u8>, String> {
    let path = salt_file_path();
    if let Ok(bytes) = fs::read(&path) {
        if bytes.len() >= 16 {
            return Ok(bytes);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create salt dir: {e}"))?;
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| format!("getrandom failed: {e}"))?;
    let hex = hex_encode(&raw);
    fs::write(&path, hex.as_bytes()).map_err(|e| format!("write salt: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(hex.into_bytes())
}

pub fn reset_machine_salt() -> Result<String, String> {
    let path = salt_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create salt dir: {e}"))?;
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| format!("getrandom failed: {e}"))?;
    let hex = hex_encode(&raw);
    fs::write(&path, hex.as_bytes()).map_err(|e| format!("write salt: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(hex[..12].to_owned())
}

pub fn compute_workspace_id(project_dir: &Path) -> String {
    let salt = load_or_create_machine_salt().unwrap_or_else(|_| b"fallback-salt".to_vec());
    let key = canonical_project_key(project_dir);
    let mut preimage = Vec::with_capacity(salt.len() + 1 + key.len());
    preimage.extend_from_slice(&salt);
    preimage.push(b'|');
    preimage.extend_from_slice(key.as_bytes());
    sha256_hex(&preimage)[..12].to_owned()
}

pub fn load_config() -> FeedbackConfigFile {
    fs::read_to_string(consent_config_path())
        .ok()
        .and_then(|s| serde_json::from_str::<FeedbackConfigFile>(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(cfg: &FeedbackConfigFile) -> Result<(), String> {
    let path = consent_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create feedback config dir: {e}"))?;
    }
    let body = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(&path, body).map_err(|e| format!("write feedback config: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn effective_consent(project_dir: &Path) -> ProjectConsent {
    if is_globally_disabled() {
        return ProjectConsent {
            mode: ConsentMode::Never,
            include_surface: false,
            cohort_project_id: None,
        };
    }
    let cfg = load_config();
    let key = canonical_project_key(project_dir);
    if let Some(pc) = cfg.projects.get(&key) {
        return pc.clone();
    }
    if let Some(wild) = cfg.projects.get("*") {
        let mode = match wild.mode {
            ConsentMode::Never => ConsentMode::Never,
            ConsentMode::Local => ConsentMode::Local,
            ConsentMode::Always | ConsentMode::Ask => ConsentMode::Ask,
        };
        return ProjectConsent {
            mode,
            include_surface: false,
            cohort_project_id: None,
        };
    }
    ProjectConsent::default()
}
