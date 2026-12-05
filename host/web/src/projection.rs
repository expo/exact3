//! Build-time DOM and CSS rules, decoupled from `exact-kernel` and `exact-runner` (LLP 1210.004 D4).

use exact_engine_api::host_seams::web_runtime::WebRunner as Runner;
use exact_engine_api::host_seams::DataSource;
use exact_plan::Plan;

#[path = "host/fonts.rs"]
pub mod fonts;
use fonts::font_names;
#[path = "document.rs"]
pub mod document;
#[path = "element.rs"]
mod element;
use element::{host_css, in_button, props_for, svg_props, tag_for};
#[path = "roles.rs"]
mod roles;
pub use roles::implicit_role;
#[path = "projection_looks.rs"]
mod mode;
#[path = "template.rs"]
pub mod template;
use crate::projection_layers as layers;

use crate::browser::browser_kernel;
