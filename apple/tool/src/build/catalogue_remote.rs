use super::*;
use std::process::Command;

include!("catalogue_recipe.rs");

pub(super) fn requires_mac() -> Failure {
    Failure::environment("build Apple archives on a Mac with Xcode")
}

pub(crate) fn prepare(_: bool) -> Result<PathBuf> {
    Err(requires_mac())
}

pub(super) use prepare as read;

pub fn prepare_host() -> Result<HostInputs> {
    Err(requires_mac())
}

pub(crate) fn device_cargo(_: &Path, _: &Path, _: &mut Vec<String>) -> Result<Command> {
    Err(requires_mac())
}
