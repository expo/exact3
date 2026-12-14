use exact_op::{Outcome, Request};
use exact_static_web::build_record;
use serde_json::json;
use std::path::{Path, PathBuf};

/// A packaged toolchain uses its archive pin. A source build uses its revision.
pub fn revision() -> Result<String, String> {
    if let Some(root) = std::env::var_os("EXACT_TOOLCHAIN_ROOT") {
        if let Some(pin) = Path::new(&root).file_name().and_then(|s| s.to_str()) {
            return Ok(pin.into());
        }
        return Err("Cannot identify the installed toolchain revision".into());
    }
    if let Some(revision) = option_env!("EXACT_SOURCE_REVISION") {
        return Ok(revision.into());
    }
    let error = |e| format!("Cannot identify the toolchain revision: {e}");
    let path = std::env::current_exe().map_err(error)?;
    let bytes = std::fs::read(path).map_err(error)?;
    Ok(exact_toolchain::digest(&bytes))
}

pub fn why(request: &Request) -> Outcome {
    let subject = request.target.as_deref().unwrap_or_default();
    let path = Path::new(subject);
    if request.host.is_some()
        || request.string("property").is_some()
        || !(path.is_absolute()
            || subject
                .split_once(std::path::is_separator)
                .is_some_and(|(root, _)| matches!(root, "." | "..")))
    {
        #[cfg(unix)]
        return exact_session::cli::why(request);
        #[cfg(not(unix))]
        return crate::ops::session_unavailable(request);
    }
    let out: PathBuf = request.cwd.join(path);
    let app = request
        .cwd
        .join("app.contract")
        .is_file()
        .then_some(request.cwd.as_path());
    match revision().and_then(|revision| build_record::why(&out, app, &revision)) {
        Ok(build) => {
            let why = exact_session_api::Why::Build(build);
            let text = why.to_string();
            Outcome::new(json!({"subject": subject, "why": why, "text": text}), text)
        }
        Err(message) => Outcome::refused(vec![build_record::refusal(message)]),
    }
}
