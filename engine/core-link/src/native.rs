use super::{emit_for, AdmissionHost};
use exact_plan::Plan;

/// Emit product-scoped links for a target native archive whose `exact_native` /
/// `exact_scene_admission` cfgs are known at build time (independent of the host tool's cfgs).
pub fn emit_native(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    emit_native_with_colours(p, with_images, tier2, native, scene_admission, false)
}

/// Like [`emit_native`], optionally forcing literal-colour admission (`literal_colours = true`)
/// for target archives compiled with `--cfg exact_no_scene_colours` (`LLP 1252` D2.2).
pub fn emit_native_with_colours(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
    literal_colours: bool,
) -> Result<String, String> {
    let native_cfg = native.then_some(NativeTarget {
        scene_admission: Some(scene_admission),
        host: AdmissionHost::Portable,
    });
    emit_for(p, false, with_images, tier2, native_cfg, literal_colours).map(|(src, _)| src)
}

#[derive(Clone, Copy)]
pub(super) struct NativeTarget {
    pub scene_admission: Option<bool>,
    pub host: AdmissionHost,
}

/// Select UIKit presentation policies without changing admission for other native hosts.
pub fn emit_uikit(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    let target = Some(NativeTarget {
        scene_admission: native.then_some(scene_admission),
        host: AdmissionHost::UIKit,
    });
    emit_for(p, false, with_images, tier2, target, true).map(|(src, _)| src)
}

/// Emit links with the command vocabulary and literal colours of the Mac archive.
pub fn emit_appkit(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    let target = native.then_some(NativeTarget {
        scene_admission: Some(scene_admission),
        host: AdmissionHost::AppKit,
    });
    emit_for(p, false, with_images, tier2, target, true).map(|(src, _)| src)
}
