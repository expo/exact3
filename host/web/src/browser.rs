//! Layout-free web DOM constructor for projection templates.
use exact_engine_api::host_seams::web_runtime::WebDom;

/// A layout-free DOM tree for web HTML/CSS projection.
pub(crate) fn browser_kernel() -> WebDom {
    WebDom::new()
}
