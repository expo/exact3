//! Two-stage, race-free, non-circular verification for Android hybrid and embedded-world APKs
//! (`LLP 1224.000` D3).
//!
//! Stage 1 audits private unstripped `.so` copies via demangled `llvm-nm` (`no_driver` plus zero
//! `naga::`/`4naga`/`libnaga` symbols on embedded world libraries). Stage 2 validates the staged
//! signed APK before atomic publication: ZIP32 layout (at most 16 non-image entries plus up to
//! 496 allowlisted `assets/app_assets/` bundled image assets, `4..=512` total), stored uncompressed
//! 16 KiB `PT_LOAD`-aligned ELF64 AArch64 libraries, platform-only `NEEDED` libs, zero WGSL payload
//! `extractNativeLibs=false`, release-not-debuggable, no default cleartext traffic, cryptographic
//! `apksigner verify`, and `ExactWorldSurface` DEX P9 zero-world isolation.

use crate::build::linked_symbols;
use crate::game::{self, GAME_MANIFEST, PLATFORM};
use crate::sdk::{run, Sdk};
use crate::verify::{
    self, directory_in_range, elf, entry, half, launchable, native_extraction, signature,
};
use crate::world_table::parse_app_worlds;
use crate::{Result, TARGET_SDK};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const HYBRID_LIB: &str = "lib/arm64-v8a/libexact_android.so";
const SURFACE_LIB: &str = "lib/arm64-v8a/libexact_surface.so";
const HYBRID_PLAN: &str = "assets/app.plan";
const HYBRID_ADMISSION: &str = "assets/app.plan.admission.json";
const HYBRID_LAUNCH_EXLS: &str = "assets/launch.exls";
const HYBRID_FONT_STACKS: &str = "assets/font-stacks.json";
const WORLD_NAME_ASSET: &str = "assets/world.name";
const BUNDLED_ASSET_PREFIX: &str = "assets/app_assets/";
/// Maximum non-image entries (manifest, resources, dex, libraries, plan, font-stacks, world/shader assets).
const HYBRID_MAX_CORE_ENTRIES: usize = 16;
/// Maximum total ZIP entries in a hybrid APK (core entries plus bounded bundled image/video/font assets).
const HYBRID_MAX_ENTRIES: usize = 512;
const BUNDLED_IMAGE_EXTS: [&str; 8] = [
    ".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".heic", ".heif",
];
const BUNDLED_VIDEO_EXTS: [&str; 2] = [".mp4", ".m4v"];
const BUNDLED_FONT_EXTS: [&str; 2] = [".ttf", ".otf"];
/// Maximum size of one bundled video clip (10 MiB) and total bundled video payload (32 MiB).
const BUNDLED_VIDEO_MAX_CLIP_BYTES: u64 = 10 * 1024 * 1024;
const BUNDLED_VIDEO_MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum size of one bundled font face (8 MiB) and total bundled font payload (24 MiB).
const BUNDLED_FONT_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const BUNDLED_FONT_MAX_TOTAL_BYTES: u64 = 24 * 1024 * 1024;
/// A local-dev origin rewrite (`build.sh --origin`), admitted only with `--allow-cleartext`.
const ORIGIN_ASSET: &str = "assets/exact-origin.txt";
const WORLD_SURFACE_CLASS: &str = "dev.exact.shell.ExactWorldSurface";
const WORLD_GLYPHS_CLASS: &str = "dev.exact.shell.ExactWorldGlyphs";
const NATIVE_VIEW_MODULE_CLASS: &str = "exact.android.ExactModule";
const NATIVE_VIEW_INSTANCE_CLASS: &str = "exact.android.ExactNativeInstance";
const NATIVE_VIEW_EVENTS_CLASS: &str = "exact.android.ExactNativeEvents";
const NATIVE_VIEW_ENTRY_CLASS: &str = "exact.android.app.GeneratedExactModuleEntry";
const NATIVE_VIEW_CAPABILITY_SYMBOL: &str =
    "Java_exact_android_ExactNativeViewHost_nativeCapability";
const HYBRID_ACTIVITY: &str = "exact.android.ExactActivity";
const HYBRID_MIN_SDK: u32 = 29;
const WORLD_MIN_SDK: u32 = 33;

struct BuiltInWorld {
    stem: &'static str,
    crate_package: &'static str,
    symbol_prefix: &'static str,
    uses_world_bake_example: bool,
}

/// Single authoritative table of all in-tree embedded Android worlds (`P11`, `P15`), shared
/// between shader-bundle verification and cross-world symbol-isolation checks.
const BUILT_IN_WORLDS: [BuiltInWorld; 5] = [
    BuiltInWorld {
        stem: "plant-life",
        crate_package: "exact-game-plant-life",
        symbol_prefix: "exact_game_plant_life::",
        uses_world_bake_example: true,
    },
    BuiltInWorld {
        stem: "vector-swarm",
        crate_package: "exact-game-vector-swarm",
        symbol_prefix: "exact_game_vector_swarm::",
        uses_world_bake_example: true,
    },
    BuiltInWorld {
        stem: "chronobounce",
        crate_package: "chronobounce",
        symbol_prefix: "chronobounce::",
        uses_world_bake_example: true,
    },
    BuiltInWorld {
        stem: "drift",
        crate_package: "exact-game-drift",
        symbol_prefix: "exact_game_drift::",
        uses_world_bake_example: false,
    },
    BuiltInWorld {
        stem: "greybox",
        crate_package: "exact-game-greybox",
        symbol_prefix: "exact_game_greybox::",
        uses_world_bake_example: false,
    },
];

/// Options for [`verify_hybrid_apk`].
#[derive(Clone, Debug, Default)]
pub struct HybridVerifyOptions {
    pub apk: PathBuf,
    pub app_dir: Option<PathBuf>,
    pub package_override: Option<String>,
    pub world_override: Option<Option<String>>,
    pub unstripped_android: Option<PathBuf>,
    pub unstripped_surface: Option<PathBuf>,
    pub allow_cleartext: bool,
    pub expect_native_views: Option<bool>,
}

/// Verified byte breakdown of a signed hybrid or embedded-world APK.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HybridSizes {
    pub apk: u64,
    pub android_library: u64,
    pub surface_library: u64,
    pub dex: u64,
    pub resources: u64,
    pub plan: u64,
    pub shaders: u64,
    pub signature: u64,
    pub zip_overhead: u64,
}

/// Resolved package and world expectations derived independently from `app.json` and overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HybridExpectation {
    pub package: String,
    pub world: Option<String>,
    pub min_sdk: u32,
    pub allow_cleartext: bool,
}

/// External tool interface for Stage 1 & Stage 2 verification (mocked in hostless W1 tests).
pub(crate) trait HybridTools {
    fn inspect(&self) -> Result<(String, String)>;
    fn needed(&self, entry_name: &str, library: &[u8]) -> Result<String>;
    fn dynamic_symbols(&self, entry_name: &str, library: &[u8]) -> Result<String>;
    fn unstripped_symbols(&self, label: &str, path: &Path) -> Result<String>;
    fn verify_shader_bundle(&self, world: &str, entry_name: &str, bytes: &[u8]) -> Result<()>;
    fn verify_shader_bundle_with_assets(
        &self,
        world: &str,
        entry_name: &str,
        bytes: &[u8],
        _assets: Option<(&str, &[u8])>,
    ) -> Result<()> {
        self.verify_shader_bundle(world, entry_name, bytes)
    }
}

struct LiveTools<'a> {
    sdk: &'a Sdk,
    workspace: &'a Path,
    apk: &'a Path,
    scratch: &'a Path,
}

impl LiveTools<'_> {
    fn extract(&self, name: &str, bytes: &[u8]) -> Result<PathBuf> {
        let flat = name.rsplit('/').next().unwrap_or(name);
        let path = self.scratch.join(flat);
        fs::write(&path, bytes).map_err(|e| format!("extract hybrid APK entry {name}: {e}"))?;
        Ok(path)
    }
}

impl HybridTools for LiveTools<'_> {
    fn inspect(&self) -> Result<(String, String)> {
        verify::inspect(self.sdk, self.apk)
    }

    fn needed(&self, entry_name: &str, library: &[u8]) -> Result<String> {
        let path = self.extract(entry_name, library)?;
        run(
            self.sdk
                .command(&self.sdk.nm.with_file_name("llvm-readelf"))
                .arg("--dynamic")
                .arg(&path),
            &format!("read {entry_name} dynamic section"),
        )
    }

    fn dynamic_symbols(&self, entry_name: &str, library: &[u8]) -> Result<String> {
        let path = self.extract(entry_name, library)?;
        run(
            self.sdk
                .command(&self.sdk.nm)
                .args(["--dynamic", "--defined-only"])
                .arg(&path),
            &format!("read {entry_name} dynamic exports"),
        )
    }

    fn unstripped_symbols(&self, _label: &str, path: &Path) -> Result<String> {
        linked_symbols(self.sdk, path)
    }

    fn verify_shader_bundle(&self, world: &str, entry_name: &str, bytes: &[u8]) -> Result<()> {
        self.verify_shader_bundle_with_assets(world, entry_name, bytes, None)
    }

    fn verify_shader_bundle_with_assets(
        &self,
        world: &str,
        entry_name: &str,
        bytes: &[u8],
        assets: Option<(&str, &[u8])>,
    ) -> Result<()> {
        let path = self.extract(entry_name, bytes)?;
        if let Some(spec) = BUILT_IN_WORLDS
            .iter()
            .find(|spec| spec.stem == world && spec.uses_world_bake_example)
        {
            let pkg = spec.crate_package;
            let assets_path = match assets {
                Some((aname, abytes)) => Some(self.extract(aname, abytes)?),
                None => None,
            };
            let mut cmd = self.sdk.command(&self.sdk.cargo);
            cmd.current_dir(self.workspace)
                .args([
                    "run",
                    "--offline",
                    "--locked",
                    "--manifest-path",
                    GAME_MANIFEST,
                    "-p",
                    pkg,
                    "--example",
                    "bake_shaders",
                    "--",
                    "--verify",
                    "vulkan",
                ])
                .arg(&path);
            if let Some(apath) = &assets_path {
                cmd.arg("--assets").arg(apath);
            }
            run(
                &mut cmd,
                &format!("verify {world} Vulkan shader bundle and SPIR-V modules"),
            )?;
            Ok(())
        } else {
            game::verify_bundles_with(self.workspace, self.sdk, &[path])
        }
    }
}

/// Normalize a Contract `app.id` into an Android package name (matching `android/hybrid/build.sh`).
pub(crate) fn normalize_package(raw: &str) -> Result<String> {
    let folded = raw.trim().replace('-', "_");
    if folded.is_empty()
        || !folded.contains('.')
        || !folded
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
    {
        return Err(format!("invalid Android package identifier {raw:?}"));
    }
    Ok(folded)
}

/// Map a declared `worlds.world` crate name to its canonical Android world/shader stem.
#[cfg(test)]
pub(crate) fn map_world_crate(crate_name: &str) -> Result<Option<String>> {
    let trimmed = crate_name.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(crate::world_table::world_stem(trimmed)?))
}

/// Derive expected package ID and expected world non-circularly from `<app-dir>/app.json`,
/// applying explicit `--package` override to package only without altering world detection.
/// Uses the canonical fail-closed single-`"world"` parser (`LLP 1225.001` D2).
pub(crate) fn resolve_expectations(options: &HybridVerifyOptions) -> Result<HybridExpectation> {
    let mut app_pkg: Option<String> = None;
    let mut app_world: Option<String> = None;
    if let Some(app_dir) = &options.app_dir {
        let app_json = app_dir.join("app.json");
        if app_json.is_file() {
            let text = fs::read_to_string(&app_json)
                .map_err(|e| format!("read {}: {e}", app_json.display()))?;
            let value: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| format!("parse {}: {e}", app_json.display()))?;
            let id = value
                .get("app")
                .and_then(|a| a.get("id"))
                .and_then(|v| v.as_str())
                .or_else(|| value.get("id").and_then(|v| v.as_str()));
            if let Some(id) = id {
                app_pkg = Some(normalize_package(id)?);
            }
            if let Some(spec) = parse_app_worlds(app_dir)? {
                app_world = Some(spec.stem);
            }
        }
    }
    let package = match &options.package_override {
        Some(raw) => normalize_package(raw)?,
        None => app_pkg.unwrap_or_else(|| "org.exact.app".into()),
    };
    let world = match &options.world_override {
        Some(explicit) => explicit.clone(),
        None => app_world,
    };
    let min_sdk = if world.is_some() {
        WORLD_MIN_SDK
    } else {
        HYBRID_MIN_SDK
    };
    Ok(HybridExpectation {
        package,
        world,
        min_sdk,
        allow_cleartext: options.allow_cleartext,
    })
}

/// Delivery-mode refusal guards in `exact_game_core::development` (LLP 1183.012 V12) that
/// intentionally ship in release game surfaces to reject `exact.dev/` commands.
const SURFACE_DEV_GUARDS: [&str; 5] = [
    "exact_game_core::development::topic_reserved",
    "exact_game_core::development::reserved",
    "exact_game_core::development::capsule_input",
    "exact_game_core::development::delivery",
    "exact_game_core::development::recording",
];

/// Verify that an app-specific `libexact_surface.so` does not leak unrelated in-tree
/// worlds or `exact_apple_world` (LLP 1225.001 D1/D2).
pub(crate) fn check_surface_world_isolation(expected_world: &str, symbols: &str) -> Result<()> {
    if symbols.contains("exact_apple_world::") {
        return Err(
            "libexact_surface.so leaked exact_apple_world symbols into an Android build (LLP 1225.001 D1)"
                .into(),
        );
    }
    for spec in &BUILT_IN_WORLDS {
        if spec.stem != expected_world && symbols.contains(spec.symbol_prefix) {
            return Err(format!(
                "libexact_surface.so for world {expected_world:?} leaked unrelated world symbol prefix {} (violates P9 per-app world table isolation, LLP 1225.001 D2)",
                spec.symbol_prefix
            ));
        }
    }
    Ok(())
}

fn no_surface_driver_symbols(symbols: &str) -> Result<()> {
    if symbols.trim().is_empty() {
        return Err(
            "surface symbol table is empty; build libexact_surface.so with strip=false before stripping".into(),
        );
    }
    let filtered: String = symbols
        .lines()
        .filter(|line| {
            !line
                .split_whitespace()
                .last()
                .is_some_and(|sym| SURFACE_DEV_GUARDS.contains(&sym))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if filtered.trim().is_empty() {
        return Ok(());
    }
    verify::no_driver(&filtered)
}

/// Refuse any `naga` translator symbol in demangled or mangled `llvm-nm` output (`LLP 1224.000` D3).
pub(crate) fn no_naga_symbols(symbols: &str) -> Result<()> {
    if symbols.trim().is_empty() {
        return Err(
            "surface symbol table is empty; build libexact_surface.so with strip=false before stripping".into(),
        );
    }
    for line in symbols.lines() {
        let lower = line.to_ascii_lowercase();
        if ["naga::", "4naga", "libnaga"]
            .iter()
            .any(|needle| lower.contains(needle))
        {
            return Err(format!(
                "surface library linked forbidden shader translator symbol {line}; build with --cfg exact_baked_shaders"
            ));
        }
    }
    Ok(())
}

/// Refuse raw WGSL shader fragments in the stripped `libexact_surface.so` bytes.
pub(crate) fn no_wgsl_payload(bytes: &[u8]) -> Result<()> {
    for needle in [
        b"@vertex" as &[u8],
        b"@fragment",
        b"@compute",
        b"@workgroup_size",
        b"fn vs_main",
        b"fn fs_main",
        b"@group(",
        b"@binding(",
        b"var<uniform>",
        b"var<storage",
        b"fn exact_cloud_transmittance",
        b"fn fx_translucency",
        b"fn exact_road_elevation",
        b"fn particle_picture",
        b"fn sdf_box",
        b"lit_payloads[",
    ] {
        if bytes.windows(needle.len()).any(|w| w == needle) {
            let text = String::from_utf8_lossy(needle);
            return Err(format!(
                "{SURFACE_LIB} contains raw WGSL marker `{text}`; build with --cfg exact_baked_shaders"
            ));
        }
    }
    Ok(())
}

/// Refuse any shared library in `llvm-readelf --dynamic` not provided by the Android platform.
pub(crate) fn check_platform_needed(entry_name: &str, dynamic: &str) -> Result<()> {
    let needed: Vec<_> = dynamic
        .lines()
        .filter(|line| line.contains("(NEEDED)"))
        .filter_map(|line| line.split_once("Shared library: [")?.1.strip_suffix(']'))
        .collect();
    if needed.is_empty() {
        return Err(format!("{entry_name} names no needed platform library"));
    }
    if let Some(bad) = needed.iter().find(|name| !PLATFORM.contains(name)) {
        return Err(format!(
            "{entry_name} needs {bad}, which Android does not provide; link it statically"
        ));
    }
    Ok(())
}

/// Refuse any non-allowlisted `android:usesCleartextTraffic` value on `<application>` unless
/// explicitly opted in. Uses `verify::attribute` so duplicate `<application>` elements, resource
/// references (`@bool/...`), and raw `aapt2` boolean encodings (`(type 0x12)0xffffffff`) all fail
/// closed (`P13`).
pub(crate) fn check_cleartext(tree: &str, allow_cleartext: bool) -> Result<()> {
    let values = verify::attribute(
        tree,
        "      E: application ",
        "usesCleartextTraffic(0x010104ec)",
    )
    .ok_or("AndroidManifest.xml must declare exactly one <application>; rebuild the manifest")?;
    if !allow_cleartext && !matches!(values.as_slice(), [] | ["false"]) {
        return Err(format!(
            "release hybrid APK declares non-false android:usesCleartextTraffic ({values:?}); omit cleartext traffic or pass --allow-cleartext for local dev"
        ));
    }
    Ok(())
}

fn dex_entry_index(name: &str) -> Option<usize> {
    if name == "classes.dex" {
        return Some(1);
    }
    let digits = name.strip_prefix("classes")?.strip_suffix(".dex")?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let idx = digits.parse::<usize>().ok()?;
    (idx >= 2).then_some(idx)
}

/// Parse `exact-android-tool verify-hybrid` CLI arguments, rejecting conflicting flags.
pub fn parse_verify_hybrid_args(
    rest: &[std::ffi::OsString],
    usage: &str,
) -> Result<HybridVerifyOptions> {
    let Some(apk) = rest.first() else {
        return Err(format!("missing APK path for verify-hybrid; {usage}"));
    };
    let mut opts = HybridVerifyOptions {
        apk: PathBuf::from(apk),
        ..Default::default()
    };
    let mut i = 1;
    while i < rest.len() {
        let flag = rest[i].to_str().unwrap_or("");
        match flag {
            "--app-dir" => {
                i += 1;
                opts.app_dir = Some(PathBuf::from(
                    rest.get(i).ok_or("missing path after --app-dir")?,
                ));
            }
            "--package" => {
                i += 1;
                opts.package_override = Some(
                    rest.get(i)
                        .and_then(|s| s.to_str())
                        .ok_or("missing package after --package")?
                        .to_owned(),
                );
            }
            "--expect-world" => {
                i += 1;
                let name = rest
                    .get(i)
                    .and_then(|s| s.to_str())
                    .ok_or("missing world name after --expect-world")?
                    .to_owned();
                opts.world_override = Some(Some(name));
            }
            "--no-world" => {
                opts.world_override = Some(None);
            }
            "--expect-native-views" => {
                if opts.expect_native_views == Some(false) {
                    return Err(
                        "conflicting verify-hybrid flags: --expect-native-views and --no-native-views"
                            .into(),
                    );
                }
                opts.expect_native_views = Some(true);
            }
            "--no-native-views" => {
                if opts.expect_native_views == Some(true) {
                    return Err(
                        "conflicting verify-hybrid flags: --expect-native-views and --no-native-views"
                            .into(),
                    );
                }
                opts.expect_native_views = Some(false);
            }
            "--unstripped-android" => {
                i += 1;
                opts.unstripped_android = Some(PathBuf::from(
                    rest.get(i)
                        .ok_or("missing path after --unstripped-android")?,
                ));
            }
            "--unstripped-surface" => {
                i += 1;
                opts.unstripped_surface = Some(PathBuf::from(
                    rest.get(i)
                        .ok_or("missing path after --unstripped-surface")?,
                ));
            }
            "--allow-cleartext" => {
                opts.allow_cleartext = true;
            }
            other => return Err(format!("unknown verify-hybrid flag {other:?}; {usage}")),
        }
        i += 1;
    }
    Ok(opts)
}

/// Validate DEX header fields (magic, version `035`..=`040`, endianness, file/header sizes),
/// string/type/class-def table bounds, MUTF-8 class descriptors, and duplicate class definitions,
/// collecting defined dot-separated class names (e.g. `"exact.android.ExactModule"`). Fails
/// closed (`P13`) on invalid header/table structure or descriptors instead of treating them as
/// absent classes.
fn validate_and_collect_dex_classes(dex: &[u8], out: &mut HashSet<String>) -> Result<()> {
    let invalid = "hybrid APK contains a malformed DEX entry; rebuild the APK";
    if dex.len() < 0x70
        || !dex.starts_with(b"dex\n")
        || !matches!(&dex[4..7], b"035" | b"037" | b"038" | b"039" | b"040")
        || dex[7] != 0
    {
        return Err(invalid.into());
    }
    let word = |at: usize| -> Option<usize> {
        let bytes = dex.get(at..at.checked_add(4)?)?;
        usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    let file_size = word(0x20).ok_or(invalid)?;
    let header_size = word(0x24).ok_or(invalid)?;
    let endian_tag = word(0x28).ok_or(invalid)?;
    if header_size != 0x70 || endian_tag != 0x1234_5678 || file_size != dex.len() {
        return Err(invalid.into());
    }
    let check_table = |size_off: usize, data_off: usize, width: usize| -> Option<(usize, usize)> {
        let count = word(size_off)?;
        let offset = word(data_off)?;
        if count == 0 {
            return Some((0, offset));
        }
        let span = count.checked_mul(width)?;
        let end = offset.checked_add(span)?;
        (offset >= 0x70 && end <= file_size).then_some((count, offset))
    };
    let (str_count, str_off) = check_table(0x38, 0x3c, 4).ok_or(invalid)?;
    let (type_count, type_off) = check_table(0x40, 0x44, 4).ok_or(invalid)?;
    let (def_count, def_off) = check_table(0x60, 0x64, 32).ok_or(invalid)?;

    let decode_mutf8 = |raw: &[u8], expected_utf16: usize| -> Option<String> {
        let mut out = String::with_capacity(raw.len());
        let mut utf16 = 0usize;
        let mut i = 0usize;
        let decode_3 = |slice: &[u8]| -> Option<u32> {
            let (b0, b1, b2) = (*slice.first()?, *slice.get(1)?, *slice.get(2)?);
            if (b0 & 0xF0) != 0xE0 || (b1 & 0xC0) != 0x80 || (b2 & 0xC0) != 0x80 {
                return None;
            }
            let cp = ((u32::from(b0 & 0x0F)) << 12)
                | ((u32::from(b1 & 0x3F)) << 6)
                | u32::from(b2 & 0x3F);
            (cp >= 0x800).then_some(cp)
        };
        while i < raw.len() {
            let b0 = raw[i];
            if b0 == 0 {
                return None;
            } else if b0 < 0x80 {
                out.push(char::from(b0));
                utf16 += 1;
                i += 1;
            } else if (b0 & 0xE0) == 0xC0 {
                let b1 = *raw.get(i + 1)?;
                if (b1 & 0xC0) != 0x80 {
                    return None;
                }
                let cp = (u32::from(b0 & 0x1F) << 6) | u32::from(b1 & 0x3F);
                if cp != 0 && cp < 0x80 {
                    return None;
                }
                out.push(char::from_u32(cp)?);
                utf16 += 1;
                i += 2;
            } else if (b0 & 0xF0) == 0xE0 {
                let cp = decode_3(raw.get(i..i + 3)?)?;
                i += 3;
                if (0xD800..=0xDBFF).contains(&cp) {
                    let lo = decode_3(raw.get(i..i + 3)?)?;
                    if !(0xDC00..=0xDFFF).contains(&lo) {
                        return None;
                    }
                    i += 3;
                    let scalar = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                    out.push(char::from_u32(scalar)?);
                    utf16 += 2;
                } else if (0xDC00..=0xDFFF).contains(&cp) {
                    return None;
                } else {
                    out.push(char::from_u32(cp)?);
                    utf16 += 1;
                }
            } else {
                return None;
            }
        }
        (utf16 == expected_utf16).then_some(out)
    };

    let string_at = |idx: usize| -> Option<String> {
        if idx >= str_count {
            return None;
        }
        let mut at = word(str_off.checked_add(idx.checked_mul(4)?)?)?;
        if at < 0x70 {
            return None;
        }
        let mut utf16_len = 0u32;
        let mut shift = 0u32;
        for step in 0..5 {
            let byte = *dex.get(at)?;
            at += 1;
            let part = u32::from(byte & 0x7F);
            if step == 4 && (byte & 0xF0) != 0 {
                return None;
            }
            utf16_len |= part << shift;
            if (byte & 0x80) == 0 {
                break;
            }
            if step == 4 {
                return None;
            }
            shift += 7;
        }
        let text = dex.get(at..file_size)?;
        let end = text.iter().position(|&b| b == 0)?;
        decode_mutf8(&text[..end], utf16_len as usize)
    };

    for def in 0..def_count {
        let class_idx = word(def_off + def * 32).ok_or(invalid)?;
        if class_idx >= type_count {
            return Err(invalid.into());
        }
        let desc_idx = word(type_off + class_idx * 4).ok_or(invalid)?;
        let desc = string_at(desc_idx).ok_or(invalid)?;
        let inner = desc
            .strip_prefix('L')
            .and_then(|s| s.strip_suffix(';'))
            .filter(|s| {
                !s.is_empty()
                    && !s.starts_with('/')
                    && !s.ends_with('/')
                    && !s.contains("//")
                    && !s
                        .bytes()
                        .any(|b| b < 0x20 || b == b';' || b == b'[' || b == b'.')
            })
            .ok_or(invalid)?;
        let class_name = inner.replace('/', ".");
        if !out.insert(class_name) {
            return Err(
                "hybrid APK contains duplicate DEX class definitions; rebuild the APK".into(),
            );
        }
    }
    Ok(())
}

fn valid_bundled_asset_rel(name: &str) -> Option<&str> {
    let rel = name.strip_prefix(BUNDLED_ASSET_PREFIX)?;
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains('\\')
        || rel
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.starts_with('.'))
    {
        return None;
    }
    Some(rel)
}

fn is_bundled_image_asset(name: &str) -> bool {
    let Some(rel) = valid_bundled_asset_rel(name) else {
        return false;
    };
    let lower = rel.to_ascii_lowercase();
    BUNDLED_IMAGE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn is_bundled_video_asset(name: &str) -> bool {
    let Some(rel) = valid_bundled_asset_rel(name) else {
        return false;
    };
    let lower = rel.to_ascii_lowercase();
    BUNDLED_VIDEO_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn is_bundled_font_asset(name: &str) -> bool {
    let Some(rel) = valid_bundled_asset_rel(name) else {
        return false;
    };
    let lower = rel.to_ascii_lowercase();
    BUNDLED_FONT_EXTS.iter().any(|ext| lower.ends_with(ext))
}

/// Verify a hybrid or embedded-world APK end to end using live SDK tools.
pub fn verify_hybrid_apk(options: &HybridVerifyOptions) -> Result<HybridSizes> {
    let workspace = crate::workspace()?;
    let sdk = Sdk::resolve_allow_newer_platform(&workspace, false)?;
    let bytes = fs::read(&options.apk)
        .map_err(|e| format!("read staged APK {}: {e}", options.apk.display()))?;
    let scratch = tempfile::tempdir().map_err(|e| format!("create verify scratch dir: {e}"))?;
    let tools = LiveTools {
        sdk: &sdk,
        workspace: &workspace,
        apk: &options.apk,
        scratch: scratch.path(),
    };
    let expected = resolve_expectations(options)?;
    verify_hybrid_with(&bytes, options, &expected, &tools)
}

/// Core Stage 1 + Stage 2 verifier decoupled from filesystem/SDK for hostless W1 tests.
pub(crate) fn verify_hybrid_with(
    bytes: &[u8],
    options: &HybridVerifyOptions,
    expected: &HybridExpectation,
    tools: &dyn HybridTools,
) -> Result<HybridSizes> {
    // Stage 1: pre-strip symbol audit on private unstripped .so copies.
    let mut unstripped_android_symbols: Option<String> = None;
    if let Some(unstripped_android) = &options.unstripped_android {
        let symbols = tools.unstripped_symbols(HYBRID_LIB, unstripped_android)?;
        verify::no_driver(&symbols)?;
        unstripped_android_symbols = Some(symbols);
    }
    if let Some(world) = expected.world.as_deref() {
        if let Some(unstripped_surface) = &options.unstripped_surface {
            let symbols = tools.unstripped_symbols(SURFACE_LIB, unstripped_surface)?;
            no_surface_driver_symbols(&symbols)?;
            no_naga_symbols(&symbols)?;
            check_surface_world_isolation(world, &symbols)?;
        }
    } else if options.unstripped_surface.is_some() {
        return Err(
            "non-world hybrid app supplied an unstripped libexact_surface.so; omit world artifacts (P9)".into(),
        );
    }

    // Stage 2: staged signed APK ZIP/ELF/DEX/shader/manifest/signature verification.
    let invalid = "hybrid APK ZIP directory is malformed; rebuild the APK";
    let (directory, mut index, count) =
        directory_in_range(bytes, 4, HYBRID_MAX_ENTRIES).ok_or(invalid)?;
    let block = signature(bytes, index)
        .ok_or("hybrid APK signature block is missing or malformed; sign with apksigner")?;
    let payload_end = index - block;

    let mut seen = HashSet::with_capacity(count);
    let mut core_entries = 0usize;
    let mut bundled_video_total_bytes = 0u64;
    let mut bundled_font_total_bytes = 0u64;
    let mut sizes = HybridSizes {
        apk: bytes.len() as u64,
        signature: block as u64,
        ..HybridSizes::default()
    };
    let mut android_lib: Option<&[u8]> = None;
    let mut surface_lib: Option<&[u8]> = None;
    let mut dex_entries: Vec<(usize, &[u8])> = Vec::new();
    let mut plan_bytes: Option<&[u8]> = None;
    let mut launch_exls_bytes: Option<&[u8]> = None;
    let mut world_name_bytes: Option<&[u8]> = None;
    let mut shader_entry: Option<(&str, &[u8])> = None;
    let mut asset_entry: Option<(&str, &[u8])> = None;
    let expected_shader_path = expected
        .world
        .as_ref()
        .map(|w| format!("assets/{w}.shaders"));
    let expected_asset_path = expected
        .world
        .as_ref()
        .map(|w| format!("assets/{w}.assets"));

    for _ in 0..count {
        let central = bytes
            .get(index..directory)
            .filter(|row| row.len() >= 46 && row.starts_with(b"PK\x01\x02"))
            .ok_or(invalid)?;
        if half(central, 8) & 8 != 0 {
            return Err(
                "hybrid APK ZIP data descriptors are unsupported; rebuild with the SDK pipeline"
                    .into(),
            );
        }
        let (item, length) = entry(bytes, payload_end, central).ok_or(invalid)?;
        index += length;
        if !seen.insert(item.name) {
            return Err(format!("duplicate hybrid APK entry {}", item.name));
        }
        let len = item.data.len() as u64;
        match item.name {
            "AndroidManifest.xml" => sizes.resources += len,
            "resources.arsc" => {
                if item.method != 0 {
                    return Err("resources.arsc must be stored uncompressed".into());
                }
                sizes.resources += len;
            }
            HYBRID_PLAN => {
                if item.method != 0 {
                    return Err(format!(
                        "{HYBRID_PLAN} must be stored uncompressed (aapt2 -0 .plan)"
                    ));
                }
                if item.data.is_empty() {
                    return Err("assets/app.plan is empty".into());
                }
                plan_bytes = Some(item.data);
                sizes.plan += len;
            }
            HYBRID_ADMISSION => sizes.plan += len,
            HYBRID_LAUNCH_EXLS => {
                if item.method != 0 {
                    return Err(format!(
                        "{HYBRID_LAUNCH_EXLS} must be stored uncompressed (aapt2 -0 .exls)"
                    ));
                }
                if item.data.is_empty() {
                    return Err(format!("{HYBRID_LAUNCH_EXLS} is empty (violates P9)"));
                }
                launch_exls_bytes = Some(item.data);
                sizes.plan += len;
            }
            HYBRID_FONT_STACKS => {
                if item.method != 0 {
                    return Err(format!(
                        "{HYBRID_FONT_STACKS} must be stored uncompressed (aapt2 -0 .json)"
                    ));
                }
                if item.data.is_empty() || item.uncompressed_len == 0 {
                    return Err(format!("{HYBRID_FONT_STACKS} is empty"));
                }
                let parsed: serde_json::Value = serde_json::from_slice(item.data)
                    .map_err(|e| format!("{HYBRID_FONT_STACKS} is not valid JSON: {e}"))?;
                if !parsed.is_object() {
                    return Err(format!("{HYBRID_FONT_STACKS} must be a JSON object"));
                }
                sizes.resources += len;
            }
            ORIGIN_ASSET => {
                if !expected.allow_cleartext {
                    return Err(format!(
                        "release hybrid APK carries the local-dev origin rewrite {ORIGIN_ASSET}; omit --origin or pass --allow-cleartext for local dev"
                    ));
                }
                sizes.plan += len;
            }
            name if dex_entry_index(name).is_some() => {
                if item.method != 0 {
                    return Err(format!("{name} must be stored uncompressed (zip -0)"));
                }
                sizes.dex += len;
                dex_entries.push((dex_entry_index(name).unwrap(), item.data));
            }
            HYBRID_LIB => {
                if item.method != 0 {
                    return Err(format!("{HYBRID_LIB} must be stored uncompressed (zip -0)"));
                }
                elf(item.data)?;
                sizes.android_library = len;
                android_lib = Some(item.data);
            }
            SURFACE_LIB => {
                if expected.world.is_none() {
                    return Err(format!(
                        "non-world APK leaked {SURFACE_LIB} (violates P9 zero-world isolation)"
                    ));
                }
                if item.method != 0 {
                    return Err(format!(
                        "{SURFACE_LIB} must be stored uncompressed (zip -0)"
                    ));
                }
                elf(item.data)?;
                no_wgsl_payload(item.data)?;
                sizes.surface_library = len;
                surface_lib = Some(item.data);
            }
            WORLD_NAME_ASSET => {
                if expected.world.is_none() {
                    return Err(format!(
                        "non-world APK leaked {WORLD_NAME_ASSET} (violates P9 zero-world isolation)"
                    ));
                }
                if item.method != 0 {
                    return Err(format!("{WORLD_NAME_ASSET} must be stored uncompressed"));
                }
                sizes.plan += len;
                world_name_bytes = Some(item.data);
            }
            name if expected_shader_path.as_deref() == Some(name) => {
                if item.method != 0 {
                    return Err(format!(
                        "{name} must be stored uncompressed (aapt2 -0 .shaders)"
                    ));
                }
                sizes.shaders += len;
                shader_entry = Some((name, item.data));
            }
            name if name.starts_with("assets/") && name.ends_with(".shaders") => {
                return Err(format!(
                    "unexpected shader bundle entry {name} (expected {:?})",
                    expected_shader_path
                ));
            }
            name if expected_asset_path.as_deref() == Some(name) => {
                if item.method != 0 {
                    return Err(format!(
                        "{name} must be stored uncompressed (aapt2 -0 .assets)"
                    ));
                }
                sizes.shaders += len;
                asset_entry = Some((name, item.data));
            }
            name if name.starts_with("assets/") && name.ends_with(".assets") => {
                return Err(format!(
                    "unexpected asset bundle entry {name} (expected {:?})",
                    expected_asset_path
                ));
            }
            name if is_bundled_image_asset(name) => {
                if item.data.is_empty() || item.uncompressed_len == 0 {
                    return Err(format!("bundled image asset {name} is empty"));
                }
                sizes.resources += len;
                continue;
            }
            name if is_bundled_video_asset(name) => {
                if item.method != 0 {
                    return Err(format!(
                        "bundled video asset {name} must be stored uncompressed (aapt2 -0 .mp4 -0 .m4v)"
                    ));
                }
                if item.data.is_empty() || item.uncompressed_len == 0 {
                    return Err(format!("bundled video asset {name} is empty"));
                }
                if len > BUNDLED_VIDEO_MAX_CLIP_BYTES {
                    return Err(format!(
                        "bundled video asset {name} ({len} bytes) exceeds per-clip limit ({BUNDLED_VIDEO_MAX_CLIP_BYTES} bytes)"
                    ));
                }
                bundled_video_total_bytes = bundled_video_total_bytes.saturating_add(len);
                if bundled_video_total_bytes > BUNDLED_VIDEO_MAX_TOTAL_BYTES {
                    return Err(format!(
                        "bundled video assets total ({bundled_video_total_bytes} bytes) exceeds limit ({BUNDLED_VIDEO_MAX_TOTAL_BYTES} bytes)"
                    ));
                }
                sizes.resources += len;
                continue;
            }
            name if is_bundled_font_asset(name) => {
                if item.method != 0 {
                    return Err(format!(
                        "bundled font asset {name} must be stored uncompressed (aapt2 -0 .ttf -0 .otf)"
                    ));
                }
                if item.data.is_empty() || item.uncompressed_len == 0 {
                    return Err(format!("bundled font asset {name} is empty"));
                }
                if len > BUNDLED_FONT_MAX_FILE_BYTES {
                    return Err(format!(
                        "bundled font asset {name} ({len} bytes) exceeds per-file limit ({BUNDLED_FONT_MAX_FILE_BYTES} bytes)"
                    ));
                }
                bundled_font_total_bytes = bundled_font_total_bytes.saturating_add(len);
                if bundled_font_total_bytes > BUNDLED_FONT_MAX_TOTAL_BYTES {
                    return Err(format!(
                        "bundled font assets total ({bundled_font_total_bytes} bytes) exceeds limit ({BUNDLED_FONT_MAX_TOTAL_BYTES} bytes)"
                    ));
                }
                sizes.resources += len;
                continue;
            }
            name => {
                return Err(format!(
                    "unexpected hybrid APK entry {name}; remove v1 META-INF or unallowlisted assets"
                ));
            }
        }
        core_entries += 1;
        if core_entries > HYBRID_MAX_CORE_ENTRIES {
            return Err(format!(
                "hybrid APK has more than {HYBRID_MAX_CORE_ENTRIES} non-image entries; rebuild the APK"
            ));
        }
    }
    if index != directory {
        return Err(invalid.into());
    }
    if !seen.contains("AndroidManifest.xml")
        || !seen.contains("resources.arsc")
        || !seen.contains(HYBRID_PLAN)
        || dex_entries.is_empty()
        || android_lib.is_none()
    {
        return Err("required hybrid APK entries are missing".into());
    }

    // Fail-closed EXLS v1 validation & P9 zero-launch enforcement (`LLP 1240.002` D3).
    if let Some(exls) = launch_exls_bytes {
        let manifest = exact_loader::exls::decode(exls, plan_bytes, expected.allow_cleartext)
            .map_err(|e| format!("{HYBRID_LAUNCH_EXLS} validation failed: {e}"))?;
        if manifest.pre_url_rows.is_empty() && !manifest.has_route_dependent() {
            return Err(format!(
                "{HYBRID_LAUNCH_EXLS} has zero launch rows (violates P9 zero-cost isolation)"
            ));
        }
    }

    // Dynamic NEEDED and shipped dynamic-export checks on stored ELF libraries.
    let android_dyn = tools.needed(HYBRID_LIB, android_lib.unwrap())?;
    check_platform_needed(HYBRID_LIB, &android_dyn)?;
    let android_dyn_exports = tools.dynamic_symbols(HYBRID_LIB, android_lib.unwrap())?;
    let shipped_has_nv_capability = android_dyn_exports.lines().any(|line| {
        line.split_whitespace()
            .last()
            .is_some_and(|sym| sym == NATIVE_VIEW_CAPABILITY_SYMBOL)
    });

    // Validate canonical contiguous DEX numbering (classes.dex, classes2.dex, ...) and every DEX
    // entry up front, collecting all defined classes (P13 fail-closed).
    dex_entries.sort_by_key(|&(idx, _)| idx);
    for (pos, &(idx, _)) in dex_entries.iter().enumerate() {
        if idx != pos + 1 {
            return Err(
                "hybrid APK DEX entries must be canonical contiguous classes.dex, classes2.dex, ..."
                    .into(),
            );
        }
    }
    let mut dex_classes = HashSet::new();
    for &(_, dex) in &dex_entries {
        validate_and_collect_dex_classes(dex, &mut dex_classes)?;
    }
    let has_world_surface_class = dex_classes.contains(WORLD_SURFACE_CLASS);
    let has_world_glyphs_class = dex_classes.contains(WORLD_GLYPHS_CLASS);

    // Fail-closed assets/app.plan decoding and native-view P9 isolation / presence check (LLP 1024).
    let raw_plan = plan_bytes.ok_or("required hybrid APK entries are missing")?;
    let decoded_plan = exact_plan::Plan::decode(raw_plan)
        .map_err(|e| format!("{HYBRID_PLAN} decode failed: {e}"))?;
    let uses_native_views = exact_core_link::plan_uses_native_views(&decoded_plan);
    if let Some(expected_nv) = options.expect_native_views {
        if uses_native_views != expected_nv {
            return Err(format!(
                "plan native-view usage ({uses_native_views}) disagrees with verify-hybrid expectation ({expected_nv})"
            ));
        }
    }
    let nv_required_classes = [
        NATIVE_VIEW_MODULE_CLASS,
        NATIVE_VIEW_INSTANCE_CLASS,
        NATIVE_VIEW_EVENTS_CLASS,
        NATIVE_VIEW_ENTRY_CLASS,
    ];
    if uses_native_views {
        for required in nv_required_classes {
            if !dex_classes.contains(required) {
                return Err(format!("native-view APK DEX is missing {required}"));
            }
        }
        if !shipped_has_nv_capability {
            return Err(format!(
                "native-view {HYBRID_LIB} is missing dynamic export {NATIVE_VIEW_CAPABILITY_SYMBOL}; rebuild with --cfg exact_native_views"
            ));
        }
        if let Some(symbols) = unstripped_android_symbols.as_deref() {
            if !symbols.contains("exact_android::native_views::") {
                return Err(
                    "native-view libexact_android.so is missing exact_android::native_views symbols; rebuild with --cfg exact_native_views"
                        .into(),
                );
            }
        }
    } else {
        for forbidden in [
            NATIVE_VIEW_MODULE_CLASS,
            NATIVE_VIEW_INSTANCE_CLASS,
            NATIVE_VIEW_EVENTS_CLASS,
            NATIVE_VIEW_ENTRY_CLASS,
            "exact.android.ExactNativeContainer",
            "exact.android.ExactNativeApiKt",
        ] {
            if dex_classes.contains(forbidden) {
                return Err(format!(
                    "non-native-view APK DEX leaked {forbidden} (violates P9 zero-native-view isolation)"
                ));
            }
        }
        if shipped_has_nv_capability {
            return Err(format!(
                "non-native-view {HYBRID_LIB} leaked dynamic export {NATIVE_VIEW_CAPABILITY_SYMBOL} (violates P9 zero-native-view isolation)"
            ));
        }
        if let Some(symbols) = unstripped_android_symbols.as_deref() {
            if symbols.contains("exact_android::native_views::") {
                return Err(
                    "non-native-view libexact_android.so leaked exact_android::native_views symbols (violates P9 zero-native-view isolation)"
                        .into(),
                );
            }
        }
    }

    if let Some(world) = &expected.world {
        let surf =
            surface_lib.ok_or_else(|| format!("world app {world:?} is missing {SURFACE_LIB}"))?;
        let surf_dyn = tools.needed(SURFACE_LIB, surf)?;
        check_platform_needed(SURFACE_LIB, &surf_dyn)?;
        let raw_name = world_name_bytes
            .ok_or_else(|| format!("world app {world:?} is missing {WORLD_NAME_ASSET}"))?;
        let actual_world = std::str::from_utf8(raw_name)
            .map_err(|_| format!("{WORLD_NAME_ASSET} is not valid UTF-8"))?
            .trim();
        if actual_world != world {
            return Err(format!(
                "{WORLD_NAME_ASSET} contains {actual_world:?}, expected {world:?}"
            ));
        }
        let (shader_name, shader_bytes) = shader_entry
            .ok_or_else(|| format!("world app {world:?} is missing assets/{world}.shaders"))?;
        game::shader_bundle(shader_name, shader_bytes)?;
        if let Some((asset_name, asset_bytes)) = asset_entry {
            game::asset_bundle(asset_name, asset_bytes)?;
        }
        tools.verify_shader_bundle_with_assets(world, shader_name, shader_bytes, asset_entry)?;
        if !has_world_surface_class {
            return Err(format!(
                "world app {world:?} DEX is missing {WORLD_SURFACE_CLASS}"
            ));
        }
    } else if has_world_surface_class {
        return Err(format!(
            "non-world APK DEX leaked {WORLD_SURFACE_CLASS} (violates P9 zero-world isolation)"
        ));
    } else if has_world_glyphs_class {
        return Err(format!(
            "non-world APK DEX leaked {WORLD_GLYPHS_CLASS} (violates P9 zero-world isolation)"
        ));
    }

    // Cryptographic signature, alignment, badging, extractNativeLibs, and cleartext policy.
    let (badge, tree) = tools.inspect()?;
    launchable(
        &badge,
        &expected.package,
        expected.min_sdk,
        TARGET_SDK,
        HYBRID_ACTIVITY,
    )?;
    native_extraction(&tree)?;
    check_cleartext(&tree, expected.allow_cleartext)?;

    let accounted = sizes.android_library
        + sizes.surface_library
        + sizes.dex
        + sizes.resources
        + sizes.plan
        + sizes.shaders
        + sizes.signature;
    sizes.zip_overhead = sizes.apk.checked_sub(accounted).ok_or(invalid)?;
    Ok(sizes)
}
