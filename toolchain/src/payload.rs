//! Pure-Rust pack-time native binary ABI verification (LLP 1214.002).
#![forbid(unsafe_code)]

use crate::{Component, Refusal, Result, Target};
use std::{collections::BTreeMap, fs, path::Path};

const PAGE_16K: u64 = 16_384;
const CPU_TYPE_ARM64: u32 = 0x0100_000C;
const MH_OBJECT: u32 = 1;
const LC_CODE_SIGNATURE: u32 = 0x1D;
const LC_VERSION_MIN_MACOSX: u32 = 0x24;
const LC_VERSION_MIN_IPHONEOS: u32 = 0x25;
const LC_BUILD_VERSION: u32 = 0x32;
const PLATFORM_IOS: u32 = 2;
const PLATFORM_IOSSIMULATOR: u32 = 7;
const MAX_FAT_ARCHES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MachoPolicy {
    MacHost,
    IosArchiveOrBinary,
    IosUnsigned { simulator: bool, object: bool },
}

const ANDROID_NDK_ALLOWED: &[&str] = &[
    "libc.so",
    "libm.so",
    "libdl.so",
    "liblog.so",
    "libandroid.so",
    "libvulkan.so",
    "libGLESv2.so",
    "libGLESv3.so",
    "libEGL.so",
    "libOpenSLES.so",
    "libaaudio.so",
    "libmediandk.so",
    "libjnigraphics.so",
    "libz.so",
    "libcamera2ndk.so",
    "libnativewindow.so",
];

const METADATA_EXTENSIONS: &[&str] = &[
    "json",
    "txt",
    "h",
    "modulemap",
    "swift",
    "kt",
    "java",
    "plist",
    "md",
    "js",
    "mjs",
    "wasm",
];

fn bad(path: &str, detail: impl std::fmt::Display, fix: &'static str) -> Refusal {
    Refusal::with_remedy(
        "toolchain.payload-invalid",
        format!("{path}: {detail}"),
        fix,
    )
}

fn u16_le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u32_be(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64_le(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}
fn u64_be(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn has_native_magic(b: &[u8]) -> bool {
    b.starts_with(b"\x7fELF")
        || b.starts_with(b"!<arch>\n")
        || b.get(0..4).is_some_and(|m| {
            matches!(
                u32::from_be_bytes([m[0], m[1], m[2], m[3]]),
                0xFEED_FACF | 0xCFFA_EDFE | 0xCAFE_BABE | 0xBEBA_FECA | 0xCAFE_BABF | 0xBFBA_FECA
            )
        })
}

fn is_metadata_path(rel: &str) -> bool {
    Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            METADATA_EXTENSIONS
                .iter()
                .any(|m| ext.eq_ignore_ascii_case(m))
        })
}

fn is_android_so_path(rel: &str) -> bool {
    let name = Path::new(rel)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    name.ends_with(".so") || name.contains(".so.")
}

fn is_dev_host_metadata_path(rel: &str) -> bool {
    is_metadata_path(rel)
        || Path::new(rel)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "PkgInfo")
}

fn has_code_signature_component(rel: &str) -> bool {
    Path::new(rel)
        .components()
        .any(|c| c.as_os_str() == "_CodeSignature")
}

// Layout exported by apple/tool/src/build/module_pack.rs. Host verification also
// runs on non-Apple platforms, without a Swift compiler or the Apple builder.
const IOS_MODULE_INPUTS: &[&str] = &[
    "ExactHost.o",
    "libExactSession.a",
    "libExactModules.a",
    "libExactAppModules.a",
    "libExactVectors.a",
    "libExactClipboardAdapter.a",
    "ExactModules.swiftmodule",
    "ExactAppModules.swiftmodule",
    "ExactModules.swiftinterface",
    "ExactAppModules.swiftinterface",
];

const REPACK: &str = "rebuild the complete module kit with its unsigned iOS development host";

#[derive(serde::Deserialize)]
struct AppleHost {
    commit: String,
    target: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ModuleIndex {
    abi: u32,
    commit: String,
    target: String,
    files: BTreeMap<String, String>,
}

#[derive(Default)]
struct ModuleKit {
    index: Option<ModuleIndex>,
    files: BTreeMap<String, String>,
}

#[derive(Default)]
struct Checked {
    mobile: usize,
    host: Option<AppleHost>,
    modules: Option<ModuleKit>,
}

impl ModuleKit {
    fn add(&mut self, path: &str, bytes: &[u8], simulator: bool) -> Result<()> {
        let name = path.strip_prefix("apple/modules/").unwrap();
        if name == "index.json" {
            self.index = Some(serde_json::from_slice(bytes).map_err(|e| bad(path, e, REPACK))?);
            return Ok(());
        }
        if !IOS_MODULE_INPUTS.contains(&name) {
            return Err(bad(path, "unexpected module kit input", REPACK));
        }
        let policy = MachoPolicy::IosUnsigned {
            simulator,
            object: true,
        };
        if name.ends_with(".a") {
            verify_bsd_archive(bytes, path, policy)?;
        } else if name.ends_with(".o") {
            verify_macho_thin(bytes, path, policy)?;
        } else if !swift_metadata_matches(name, bytes, simulator) {
            return Err(bad(
                path,
                "expected matching ARM64 Swift module metadata",
                REPACK,
            ));
        }
        self.files.insert(name.to_owned(), crate::digest(bytes));
        Ok(())
    }

    fn verify(self, host: Option<AppleHost>, target: &str) -> Result<()> {
        let path = "apple/modules/index.json";
        let Some(index) = self.index else {
            return Err(bad(path, "missing module kit index", REPACK));
        };
        let Some(host) = host else {
            return Err(bad("apple/manifest.json", "missing host identity", REPACK));
        };
        if index.abi != 1
            || index.target != target
            || host.target != target
            || index.commit != host.commit
            || !crate::hex(&host.commit, 40)
        {
            return Err(bad(
                path,
                "module ABI, commit or target differs from the host",
                REPACK,
            ));
        }
        if self.files.len() != IOS_MODULE_INPUTS.len() || index.files != self.files {
            return Err(bad(
                path,
                "incomplete or mismatched module kit inventory",
                REPACK,
            ));
        }
        Ok(())
    }
}

fn swift_metadata_matches(name: &str, bytes: &[u8], simulator: bool) -> bool {
    let (module, extension) = name.split_once('.').unwrap();
    let target_ok = |triple: &str| {
        let Some(ios) = triple.strip_prefix("arm64-apple-ios") else {
            return false;
        };
        let Some(version) = ios.strip_suffix(if simulator { "-simulator" } else { "" }) else {
            return false;
        };
        version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    };
    if extension == "swiftmodule" {
        // In a serialized Swift module the module name precedes the target.
        // After it, a matching name might only identify an import.
        let prefix = b"arm64-apple-";
        let Some(start) = bytes.windows(prefix.len()).position(|s| s == prefix) else {
            return false;
        };
        let triple = bytes[start..].split(|b| *b == 0).next().unwrap();
        return bytes.starts_with(b"\xe2\x9c\xa8\x0e")
            && bytes[..start]
                .windows(module.len())
                .any(|s| s == module.as_bytes())
            && std::str::from_utf8(triple).is_ok_and(target_ok);
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Some(flags) = text
        .lines()
        .find_map(|line| line.strip_prefix("// swift-module-flags: "))
    else {
        return false;
    };
    let words: Vec<_> = flags.split_ascii_whitespace().collect();
    let argument = |flag| {
        let mut positions = words.iter().enumerate().filter(|(_, word)| **word == flag);
        let (i, _) = positions.next()?;
        if positions.next().is_some() {
            return None;
        }
        words.get(i + 1).copied()
    };
    text.starts_with("// swift-interface-format-version: ")
        && argument("-module-name") == Some(module)
        && argument("-target").is_some_and(target_ok)
}

/// Verifies every staged native binary in `directory` for `component` and `target`.
pub fn verify_directory(
    component: Component,
    directory: &Path,
    target: &str,
    strict_host: bool,
) -> Result<()> {
    component.validate_pack_target(target)?;
    let mut checked = Checked::default();
    verify_walk(
        component,
        directory,
        directory,
        target,
        strict_host,
        &mut checked,
    )?;
    if let Some(modules) = checked.modules {
        modules.verify(checked.host, target)?;
    }
    if matches!(
        component,
        Component::AndroidHost | Component::IosHost | Component::IosDevHost | Component::IosSimHost
    ) && checked.mobile == 0
    {
        return Err(bad(
            &directory.display().to_string(),
            "mobile archive contains no verified native binary payload",
            "stage the compiled native library, executable, or static archive before packing",
        ));
    }
    Ok(())
}

fn managed_command(rel: &str, target: &str) -> bool {
    let windows = target == Target::WindowsX64.tag();
    let matches = |name: &str| {
        if windows {
            rel.eq_ignore_ascii_case(name)
        } else {
            rel == name
        }
    };
    if matches(crate::component_entry(Component::ManagedRust, target))
        || matches(if windows {
            "rust/bin/cargo.exe"
        } else {
            "rust/bin/cargo"
        })
    {
        return true;
    }
    let linker = if windows { "rust-lld.exe" } else { "rust-lld" };
    rel.rsplit('/')
        .next()
        .is_some_and(|file| file.eq_ignore_ascii_case(linker))
        && matches(&format!("rust/lib/rustlib/{target}/bin/{linker}"))
}

fn verify_walk(
    component: Component,
    root: &Path,
    dir: &Path,
    target: &str,
    strict_host: bool,
    checked: &mut Checked,
) -> Result<()> {
    let entries = fs::read_dir(dir).map_err(|e| {
        bad(
            &dir.display().to_string(),
            format!("cannot read payload directory: {e}"),
            "check directory permissions and retry packing",
        )
    })?;
    let mut paths: Vec<_> = entries
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| {
            bad(
                &dir.display().to_string(),
                format!("cannot list payload directory: {e}"),
                "check directory permissions and retry packing",
            )
        })?
        .into_iter()
        .map(|e| e.path())
        .collect();
    paths.sort();
    for path in paths {
        let meta = fs::symlink_metadata(&path).map_err(|e| {
            bad(
                &path.display().to_string(),
                format!("cannot stat payload entry: {e}"),
                "remove unreadable entries before packing",
            )
        })?;
        let name = crate::archive_name(root, &path).map_err(|e| {
            bad(
                &path.display().to_string(),
                e.reason,
                "use relative UTF-8 archive paths without colons or backslashes",
            )
        })?;
        let rel = name.as_str();
        if crate::is_link(&meta) {
            return Err(bad(
                rel,
                "symlink or reparse point is forbidden in a toolchain payload",
                "copy the target regular file instead of staging a symlink",
            ));
        }
        let apple_dev = matches!(component, Component::IosDevHost | Component::IosSimHost);
        if apple_dev && rel == "apple/modules" {
            if !meta.is_dir() {
                return Err(bad(rel, "expected module kit directory", REPACK));
            }
            checked.modules = Some(ModuleKit::default());
        }
        if meta.is_dir() {
            if apple_dev && rel.starts_with("apple/modules/") {
                return Err(bad(rel, "unexpected directory in module kit", REPACK));
            }
            if apple_dev && has_code_signature_component(rel) {
                return Err(bad(
                    rel,
                    "prebuilt iOS host payload must not contain _CodeSignature",
                    "pack unsigned prebuilt iOS hosts without code signature directories",
                ));
            }
            verify_walk(component, root, &path, target, strict_host, checked)?;
            continue;
        }
        if !meta.is_file() {
            return Err(bad(
                rel,
                "non-regular file is forbidden in a toolchain payload",
                "stage only regular files before packing",
            ));
        }
        let bytes = fs::read(&path).map_err(|e| {
            bad(
                rel,
                format!("cannot read payload file: {e}"),
                "check file permissions and retry packing",
            )
        })?;
        match component {
            Component::AndroidHost => {
                if is_android_so_path(rel) || bytes.starts_with(b"\x7fELF") {
                    verify_android_so(&bytes, rel)?;
                    checked.mobile += 1;
                } else if !is_metadata_path(rel) {
                    return Err(bad(
                        rel,
                        "unrecognized non-metadata file in android-host payload",
                        "stage only verified AArch64 .so libraries and allowed metadata files",
                    ));
                }
            }
            Component::IosHost => {
                if !is_metadata_path(rel) {
                    let is_ar = rel.ends_with(".a");
                    verify_ios_binary(&bytes, rel, is_ar)?;
                    checked.mobile += 1;
                }
            }
            Component::IosDevHost | Component::IosSimHost => {
                let simulator = component == Component::IosSimHost;
                if has_code_signature_component(rel) {
                    return Err(bad(
                        rel,
                        "prebuilt iOS host payload must not contain _CodeSignature",
                        "pack unsigned prebuilt iOS hosts without code signature files",
                    ));
                }
                if rel.starts_with("apple/modules/") {
                    checked
                        .modules
                        .get_or_insert_default()
                        .add(rel, &bytes, simulator)?;
                } else if rel == "apple/manifest.json" {
                    checked.host = serde_json::from_slice(&bytes).ok();
                } else if rel.ends_with(".swiftmodule") || rel.ends_with(".swiftinterface") {
                    return Err(bad(
                        rel,
                        "Swift module metadata outside the module kit",
                        REPACK,
                    ));
                } else if !is_dev_host_metadata_path(rel) {
                    verify_ios_unsigned_binary(&bytes, rel, simulator)?;
                    checked.mobile += 1;
                }
            }
            Component::Core
            | Component::Javascript
            | Component::WebBake
            | Component::ManagedRust => {
                let windows = target == Target::WindowsX64.tag();
                let is_bin = if component == Component::ManagedRust {
                    managed_command(rel, target)
                } else if component == Component::WebBake {
                    rel == crate::component_entry(component, target)
                } else {
                    rel.starts_with("bin/")
                };
                if matches!(component, Component::ManagedRust | Component::WebBake)
                    && is_bin
                    && strict_host
                    && !crate::archive_executable(&path, &meta, target)
                {
                    return Err(bad(
                        rel,
                        "toolchain command lacks executable permission",
                        "stage the executable with its execute bits set",
                    ));
                }
                if is_bin && (strict_host || windows || has_native_magic(&bytes)) {
                    if windows
                        && path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
                    {
                        verify_windows_image(&bytes, rel, true)?;
                    } else {
                        verify_host_executable(&bytes, target, rel)?;
                    }
                } else if component != Component::ManagedRust && is_android_so_path(rel) {
                    verify_android_so(&bytes, rel)?;
                }
            }
            Component::Browser
            | Component::WebMotion
            | Component::GameEngine
            | Component::DebugSymbols => {}
        }
    }
    Ok(())
}

struct LoadSeg {
    offset: u64,
    vaddr: u64,
    filesz: u64,
}

fn parse_elf64_segments(
    bytes: &[u8],
    path: &str,
    want_machine: u16,
    allowed_types: &[u16],
    min_load_align: Option<u64>,
) -> Result<(Vec<LoadSeg>, Option<(usize, usize)>)> {
    let fix = "rebuild the ELF64 binary for the target architecture and linker flags";
    if bytes.len() < 64 || !bytes.starts_with(b"\x7fELF\x02\x01\x01") {
        return Err(bad(path, "not an ELF64 little-endian binary", fix));
    }
    let e_type = u16_le(bytes, 16).ok_or_else(|| bad(path, "truncated e_type", fix))?;
    let e_machine = u16_le(bytes, 18).ok_or_else(|| bad(path, "truncated e_machine", fix))?;
    let e_version = u32_le(bytes, 20).ok_or_else(|| bad(path, "truncated e_version", fix))?;
    let e_phoff = u64_le(bytes, 32).ok_or_else(|| bad(path, "truncated e_phoff", fix))?;
    let e_phentsize = u16_le(bytes, 54).ok_or_else(|| bad(path, "truncated e_phentsize", fix))?;
    let e_phnum = u16_le(bytes, 56).ok_or_else(|| bad(path, "truncated e_phnum", fix))?;
    if e_version != 1
        || !allowed_types.contains(&e_type)
        || e_machine != want_machine
        || e_phentsize != 56
        || e_phnum == 0
        || e_phnum == 0xFFFF
    {
        return Err(bad(
            path,
            format!(
                "unexpected ELF64 header (type={e_type}, machine={e_machine}, phnum={e_phnum})"
            ),
            fix,
        ));
    }
    let table_len = u64::from(e_phnum) * 56;
    let table_end = e_phoff
        .checked_add(table_len)
        .filter(|&end| end <= bytes.len() as u64)
        .ok_or_else(|| bad(path, "program header table exceeds file bounds", fix))?;
    let headers = &bytes[e_phoff as usize..table_end as usize];
    let mut loads = Vec::new();
    let mut dynamic = None;
    for (idx, h) in headers.chunks_exact(56).enumerate() {
        let p_type = u32_le(h, 0).unwrap();
        let p_offset = u64_le(h, 8).unwrap();
        let p_vaddr = u64_le(h, 16).unwrap();
        let p_filesz = u64_le(h, 32).unwrap();
        let p_memsz = u64_le(h, 40).unwrap();
        let p_align = u64_le(h, 48).unwrap();
        let file_end = p_offset
            .checked_add(p_filesz)
            .filter(|&end| end <= bytes.len() as u64)
            .ok_or_else(|| {
                bad(
                    path,
                    format!("program header #{idx} exceeds file bounds"),
                    fix,
                )
            })?;
        if p_type == 1 {
            if p_filesz > p_memsz || p_vaddr.checked_add(p_memsz).is_none() {
                return Err(bad(
                    path,
                    format!("PT_LOAD #{idx} has invalid memory bounds"),
                    fix,
                ));
            }
            if let Some(min_align) = min_load_align {
                if p_align < min_align
                    || !p_align.is_power_of_two()
                    || p_offset % p_align != p_vaddr % p_align
                {
                    return Err(bad(
                        path,
                        format!("PT_LOAD #{idx} alignment {p_align} fails 16 KiB requirement"),
                        "relink with -Wl,-z,max-page-size=16384",
                    ));
                }
            } else if p_align > 1
                && (!p_align.is_power_of_two() || p_offset % p_align != p_vaddr % p_align)
            {
                return Err(bad(
                    path,
                    format!("PT_LOAD #{idx} has invalid alignment {p_align}"),
                    fix,
                ));
            }
            loads.push(LoadSeg {
                offset: p_offset,
                vaddr: p_vaddr,
                filesz: p_filesz,
            });
        } else if p_type == 2 {
            if dynamic.is_some() {
                return Err(bad(
                    path,
                    "ELF64 binary declares multiple PT_DYNAMIC program headers",
                    fix,
                ));
            }
            if p_filesz < 16 || p_filesz % 16 != 0 {
                return Err(bad(path, "PT_DYNAMIC has invalid size", fix));
            }
            dynamic = Some((p_offset as usize, file_end as usize));
        }
    }
    if loads.is_empty() {
        return Err(bad(path, "ELF64 binary has no PT_LOAD segments", fix));
    }
    Ok((loads, dynamic))
}

fn read_elf_dynamic_strings(
    bytes: &[u8],
    loads: &[LoadSeg],
    dyn_range: (usize, usize),
    path: &str,
) -> Result<(Vec<String>, Vec<String>, bool)> {
    let fix = "relink without forbidden DT_RPATH/DT_RUNPATH or non-public libraries";
    let dyn_slice = &bytes[dyn_range.0..dyn_range.1];
    let mut strtab_vaddr: Option<u64> = None;
    let mut strsz: Option<u64> = None;
    let mut needed_offs = Vec::new();
    let mut runpath_offs = Vec::new();
    let mut has_rpath = false;
    let mut saw_null = false;
    for entry in dyn_slice.chunks_exact(16) {
        let tag = i64::from_le_bytes(entry[0..8].try_into().unwrap());
        let val = u64::from_le_bytes(entry[8..16].try_into().unwrap());
        match tag {
            0 => {
                saw_null = true;
                break;
            }
            1 => needed_offs.push(val),
            5 => strtab_vaddr = Some(val),
            10 => strsz = Some(val),
            15 => has_rpath = true,
            29 => runpath_offs.push(val),
            _ => {}
        }
    }
    if !saw_null {
        return Err(bad(path, "PT_DYNAMIC is not terminated by DT_NULL", fix));
    }
    if needed_offs.is_empty() && runpath_offs.is_empty() {
        return Ok((Vec::new(), Vec::new(), has_rpath));
    }
    let vaddr = strtab_vaddr.ok_or_else(|| bad(path, "DT_STRTAB is missing", fix))?;
    let size = strsz.ok_or_else(|| bad(path, "DT_STRSZ is missing", fix))?;
    let seg = loads
        .iter()
        .find(|s| vaddr >= s.vaddr && s.vaddr.checked_add(s.filesz).is_some_and(|end| vaddr < end))
        .ok_or_else(|| {
            bad(
                path,
                "DT_STRTAB does not map into any PT_LOAD file range",
                fix,
            )
        })?;
    let rel = vaddr - seg.vaddr;
    let file_off = seg
        .offset
        .checked_add(rel)
        .ok_or_else(|| bad(path, "DT_STRTAB file offset overflow", fix))?;
    let seg_file_end = seg
        .offset
        .checked_add(seg.filesz)
        .ok_or_else(|| bad(path, "PT_LOAD file range overflow", fix))?;
    let str_end = file_off
        .checked_add(size)
        .filter(|&end| end <= seg_file_end && end <= bytes.len() as u64)
        .ok_or_else(|| bad(path, "DT_STRTAB + DT_STRSZ exceeds PT_LOAD file range", fix))?;
    let strtab = &bytes[file_off as usize..str_end as usize];
    let read_cstr = |off: u64| -> Result<String> {
        let start = usize::try_from(off).map_err(|_| bad(path, "string offset overflow", fix))?;
        let tail = strtab
            .get(start..)
            .ok_or_else(|| bad(path, "dynamic string offset out of bounds", fix))?;
        let nul = tail
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| bad(path, "unterminated dynamic string", fix))?;
        let text = std::str::from_utf8(&tail[..nul])
            .map_err(|_| bad(path, "non-UTF-8 dynamic string", fix))?;
        Ok(text.to_string())
    };
    let mut needed = Vec::with_capacity(needed_offs.len());
    for off in needed_offs {
        needed.push(read_cstr(off)?);
    }
    let mut runpaths = Vec::with_capacity(runpath_offs.len());
    for off in runpath_offs {
        runpaths.push(read_cstr(off)?);
    }
    Ok((needed, runpaths, has_rpath))
}

/// Verifies an Android AArch64 shared object (16 KiB PT_LOAD, no RPATH/RUNPATH, public NDK DT_NEEDED).
pub fn verify_android_so(bytes: &[u8], path: &str) -> Result<()> {
    let (loads, dynamic) = parse_elf64_segments(bytes, path, 183, &[3], Some(PAGE_16K))?;
    let dyn_range = dynamic.ok_or_else(|| {
        bad(
            path,
            "Android shared library lacks PT_DYNAMIC segment",
            "relink the Android shared object with NDK clang",
        )
    })?;
    let (needed, runpaths, has_rpath) = read_elf_dynamic_strings(bytes, &loads, dyn_range, path)?;
    if has_rpath || !runpaths.is_empty() {
        return Err(bad(
            path,
            "Android shared object carries forbidden DT_RPATH or DT_RUNPATH",
            "strip RPATH/RUNPATH linker flags when building Android libraries",
        ));
    }
    for lib in &needed {
        if !ANDROID_NDK_ALLOWED.contains(&lib.as_str()) {
            return Err(bad(
                path,
                format!("Android shared object links disallowed DT_NEEDED '{lib}'"),
                "link only public Android NDK libraries or statically link the dependency",
            ));
        }
    }
    Ok(())
}

fn verify_macho_thin(bytes: &[u8], path: &str, policy: MachoPolicy) -> Result<()> {
    let fix = "rebuild the Mach-O binary for arm64 with the matching Apple platform SDK";
    if bytes.len() < 32 {
        return Err(bad(path, "truncated 64-bit Mach-O header", fix));
    }
    let magic_be = u32_be(bytes, 0).unwrap();
    let le = match magic_be {
        0xCFFA_EDFE => true,
        0xFEED_FACF => false,
        _ => return Err(bad(path, "not a 64-bit Mach-O binary", fix)),
    };
    let r32 = |at: usize| {
        if le {
            u32_le(bytes, at)
        } else {
            u32_be(bytes, at)
        }
    };
    let cputype = r32(4).unwrap();
    if cputype != CPU_TYPE_ARM64 {
        return Err(bad(
            path,
            format!("Mach-O cputype 0x{cputype:08x} is not ARM64"),
            fix,
        ));
    }
    let ncmds = r32(16).unwrap() as usize;
    let sizeofcmds = r32(20).unwrap() as usize;
    let cmds_end = 32usize
        .checked_add(sizeofcmds)
        .filter(|&end| end <= bytes.len())
        .ok_or_else(|| bad(path, "Mach-O load commands exceed file bounds", fix))?;
    if policy == MachoPolicy::MacHost {
        return Ok(());
    }
    let (want_platform, reject_code_signature, rust_device_object) = match policy {
        MachoPolicy::IosArchiveOrBinary => (PLATFORM_IOS, false, false),
        MachoPolicy::IosUnsigned { simulator, object } => {
            if object && r32(12) != Some(MH_OBJECT) {
                return Err(bad(path, "expected a relocatable Mach-O object", REPACK));
            }
            (
                if simulator {
                    PLATFORM_IOSSIMULATOR
                } else {
                    PLATFORM_IOS
                },
                true,
                !simulator && object && path == "apple/modules/libExactSession.a",
            )
        }
        MachoPolicy::MacHost => unreachable!(),
    };
    let mut found_platform = false;
    let mut pos = 32usize;
    for _ in 0..ncmds {
        if pos + 8 > cmds_end {
            return Err(bad(path, "truncated Mach-O load command", fix));
        }
        let cmd = r32(pos).unwrap();
        let cmdsize = r32(pos + 4).unwrap() as usize;
        if cmdsize < 8 || pos.checked_add(cmdsize).is_none_or(|end| end > cmds_end) {
            return Err(bad(path, "invalid Mach-O load command size", fix));
        }
        if cmd == LC_VERSION_MIN_MACOSX {
            return Err(bad(
                path,
                "iOS payload carries LC_VERSION_MIN_MACOSX instead of iOS platform",
                "compile with the matching iOS SDK and target triple",
            ));
        }
        if reject_code_signature && cmd == LC_CODE_SIGNATURE {
            return Err(bad(
                path,
                "prebuilt iOS host binary carries LC_CODE_SIGNATURE",
                "link prebuilt iOS host binaries unsigned with -no_adhoc_codesign and skip codesign before packing",
            ));
        }
        if cmd == LC_VERSION_MIN_IPHONEOS {
            // The Rust device archive includes arm64 objects targeting iOS 10,
            // before LC_BUILD_VERSION. Keep this form out of the executable,
            // the Swift libraries and every simulator input.
            if !rust_device_object
                || found_platform
                || cmdsize != 16
                || !(0x0007_0000..0x000C_0000).contains(&r32(pos + 8).unwrap())
            {
                return Err(bad(path, "unexpected LC_VERSION_MIN_IPHONEOS", fix));
            }
            found_platform = true;
        }
        if cmd == LC_BUILD_VERSION {
            if found_platform {
                return Err(bad(path, "multiple Mach-O platform commands", fix));
            }
            if cmdsize < 12 {
                return Err(bad(path, "truncated LC_BUILD_VERSION command", fix));
            }
            let platform = r32(pos + 8).unwrap();
            if platform != want_platform {
                let (expected_label, remedy) = if want_platform == PLATFORM_IOS {
                    (
                        "iOS=2",
                        "compile for iphoneos (aarch64-apple-ios), not macOS or iOS Simulator",
                    )
                } else {
                    (
                        "iOS Simulator=7",
                        "compile for iphonesimulator (aarch64-apple-ios-sim), not macOS or iOS device",
                    )
                };
                return Err(bad(
                    path,
                    format!(
                        "iOS payload carries LC_BUILD_VERSION platform {platform} (expected {expected_label})"
                    ),
                    remedy,
                ));
            }
            found_platform = true;
        }
        pos += cmdsize;
    }
    if !found_platform {
        return Err(bad(
            path,
            "iOS Mach-O payload is missing required LC_BUILD_VERSION load command",
            "rebuild with a modern Apple toolchain emitting LC_BUILD_VERSION for the target platform",
        ));
    }
    Ok(())
}

fn verify_macho_fat(
    bytes: &[u8],
    path: &str,
    policy: MachoPolicy,
    allow_archive_slice: bool,
) -> Result<()> {
    let fix = "rebuild the universal Mach-O binary with a valid ARM64 slice";
    if bytes.len() < 8 {
        return Err(bad(path, "truncated fat Mach-O header", fix));
    }
    let magic = u32_be(bytes, 0).unwrap();
    let (is_64, be) = match magic {
        0xCAFE_BABE => (false, true),
        0xBEBA_FECA => (false, false),
        0xCAFE_BABF => (true, true),
        0xBFBA_FECA => (true, false),
        _ => return Err(bad(path, "not a universal Mach-O header", fix)),
    };
    let nfat = (if be {
        u32_be(bytes, 4)
    } else {
        u32_le(bytes, 4)
    })
    .unwrap() as usize;
    if nfat == 0 || nfat > MAX_FAT_ARCHES {
        return Err(bad(
            path,
            format!("invalid universal Mach-O slice count {nfat}"),
            fix,
        ));
    }
    let entry_size = if is_64 { 32 } else { 20 };
    let header_end = 8usize
        .checked_add(nfat * entry_size)
        .filter(|&end| end <= bytes.len())
        .ok_or_else(|| bad(path, "universal Mach-O table exceeds file bounds", fix))?;
    let mut found_arm64 = false;
    for i in 0..nfat {
        let base = 8 + i * entry_size;
        let cputype = (if be {
            u32_be(bytes, base)
        } else {
            u32_le(bytes, base)
        })
        .unwrap();
        let (off, size) = if is_64 {
            let o = (if be {
                u64_be(bytes, base + 8)
            } else {
                u64_le(bytes, base + 8)
            })
            .unwrap();
            let s = (if be {
                u64_be(bytes, base + 16)
            } else {
                u64_le(bytes, base + 16)
            })
            .unwrap();
            (o, s)
        } else {
            let o = (if be {
                u32_be(bytes, base + 8)
            } else {
                u32_le(bytes, base + 8)
            })
            .unwrap();
            let s = (if be {
                u32_be(bytes, base + 12)
            } else {
                u32_le(bytes, base + 12)
            })
            .unwrap();
            (u64::from(o), u64::from(s))
        };
        let end = off
            .checked_add(size)
            .filter(|&e| off >= header_end as u64 && e <= bytes.len() as u64)
            .ok_or_else(|| {
                bad(
                    path,
                    format!("universal Mach-O slice #{i} out of bounds"),
                    fix,
                )
            })?;
        if cputype == CPU_TYPE_ARM64 {
            let slice = &bytes[off as usize..end as usize];
            if allow_archive_slice && slice.starts_with(b"!<arch>\n") {
                verify_bsd_archive(slice, path, policy)?;
            } else {
                verify_macho_thin(slice, path, policy)?;
            }
            found_arm64 = true;
        }
    }
    if !found_arm64 {
        return Err(bad(path, "universal Mach-O contains no ARM64 slice", fix));
    }
    Ok(())
}

fn verify_bsd_archive(bytes: &[u8], path: &str, policy: MachoPolicy) -> Result<()> {
    let fix = "rebuild the static archive with ARM64 Mach-O object members";
    if !bytes.starts_with(b"!<arch>\n") {
        return Err(bad(path, "not a BSD static archive", fix));
    }
    let mut pos = 8usize;
    let mut members = 0usize;
    while pos < bytes.len() {
        if pos + 60 > bytes.len() {
            return Err(bad(path, "truncated archive member header", fix));
        }
        let header = &bytes[pos..pos + 60];
        if &header[58..60] != b"`\n" {
            return Err(bad(path, "malformed archive member header terminator", fix));
        }
        let raw_name = std::str::from_utf8(&header[0..16])
            .map_err(|_| bad(path, "non-UTF-8 archive member name", fix))?
            .trim_end();
        let size_str = std::str::from_utf8(&header[48..58])
            .map_err(|_| bad(path, "non-UTF-8 archive member size", fix))?
            .trim();
        let member_size: usize = size_str.parse().map_err(|_| {
            bad(
                path,
                format!("invalid archive member size {size_str:?}"),
                fix,
            )
        })?;
        let data_start = pos + 60;
        let data_end = data_start
            .checked_add(member_size)
            .filter(|&e| e <= bytes.len())
            .ok_or_else(|| bad(path, "archive member exceeds file bounds", fix))?;
        let payload = &bytes[data_start..data_end];
        let (name, body) = if let Some(rest) = raw_name.strip_prefix("#1/") {
            let name_len: usize = rest
                .parse()
                .map_err(|_| bad(path, format!("invalid BSD extended name {raw_name:?}"), fix))?;
            if name_len > payload.len() {
                return Err(bad(path, "BSD extended name exceeds member size", fix));
            }
            let ext = std::str::from_utf8(&payload[..name_len])
                .map_err(|_| bad(path, "non-UTF-8 BSD extended member name", fix))?
                .trim_end_matches(['\0', ' ']);
            (ext, &payload[name_len..])
        } else {
            (raw_name.trim_end_matches(['\0', ' ']), payload)
        };
        let is_meta = matches!(
            name,
            "__.SYMDEF" | "__.SYMDEF SORTED" | "/" | "/SYM64/" | "//"
        );
        if !is_meta {
            verify_macho_thin(body, path, policy)?;
            members += 1;
        }
        pos = data_end;
        if member_size % 2 == 1 && pos < bytes.len() {
            if bytes[pos] != b'\n' {
                return Err(bad(path, "invalid odd-size archive padding byte", fix));
            }
            pos += 1;
        }
    }
    if members == 0 {
        return Err(bad(path, "static archive contains no object members", fix));
    }
    Ok(())
}

/// Verifies an iOS ARM64 Mach-O binary, universal fat binary, or BSD/GNU static archive.
pub fn verify_ios_binary(bytes: &[u8], path: &str, is_archive: bool) -> Result<()> {
    if bytes.starts_with(b"!<arch>\n") {
        return verify_bsd_archive(bytes, path, MachoPolicy::IosArchiveOrBinary);
    }
    if let Some(magic) = u32_be(bytes, 0) {
        if matches!(magic, 0xCAFE_BABE | 0xBEBA_FECA | 0xCAFE_BABF | 0xBFBA_FECA) {
            return verify_macho_fat(bytes, path, MachoPolicy::IosArchiveOrBinary, is_archive);
        }
    }
    verify_macho_thin(bytes, path, MachoPolicy::IosArchiveOrBinary)
}

/// Verifies an unsigned prebuilt iOS device (`simulator == false`) or iOS Simulator
/// (`simulator == true`) ARM64 Mach-O binary (`LLP 1242` D1).
pub fn verify_ios_unsigned_binary(bytes: &[u8], path: &str, simulator: bool) -> Result<()> {
    let policy = MachoPolicy::IosUnsigned {
        simulator,
        object: false,
    };
    if let Some(magic) = u32_be(bytes, 0) {
        if matches!(magic, 0xCAFE_BABE | 0xBEBA_FECA | 0xCAFE_BABF | 0xBFBA_FECA) {
            return verify_macho_fat(bytes, path, policy, false);
        }
    }
    verify_macho_thin(bytes, path, policy)
}

fn is_allowed_linux_runpath_entry(entry: &str) -> bool {
    entry == "$ORIGIN"
        || entry.starts_with("$ORIGIN/")
        || matches!(entry, "/lib" | "/usr/lib" | "/lib64" | "/usr/lib64")
}

fn verify_linux_elf_host(bytes: &[u8], want_machine: u16, path: &str) -> Result<()> {
    let (loads, dynamic) = parse_elf64_segments(bytes, path, want_machine, &[2, 3], None)?;
    if let Some(dyn_range) = dynamic {
        let (_, runpaths, has_rpath) = read_elf_dynamic_strings(bytes, &loads, dyn_range, path)?;
        if has_rpath {
            return Err(bad(
                path,
                "Linux executable carries forbidden deprecated DT_RPATH",
                "relink without -Wl,-rpath or use $ORIGIN-rooted DT_RUNPATH",
            ));
        }
        for rp in &runpaths {
            for entry in rp.split(':') {
                if !entry.is_empty() && !is_allowed_linux_runpath_entry(entry) {
                    return Err(bad(
                        path,
                        format!("Linux executable carries host DT_RUNPATH entry '{entry}'"),
                        "relink so DT_RUNPATH contains only $ORIGIN or standard system paths",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn verify_windows_image(bytes: &[u8], path: &str, dll: bool) -> Result<()> {
    let fix = if dll {
        "rebuild the library as an x86_64 Windows DLL"
    } else {
        "rebuild the executable as an x86_64 Windows PE32+ binary"
    };
    let invalid = |reason: &str| bad(path, reason, fix);
    if !bytes.starts_with(b"MZ") {
        return Err(invalid("missing Windows DOS signature"));
    }
    let pe = u32_le(bytes, 60)
        .filter(|offset| *offset >= 64)
        .and_then(|offset| bytes.get(offset as usize..))
        .filter(|pe| pe.len() >= 24 && pe.starts_with(b"PE\0\0"))
        .ok_or_else(|| invalid("missing or truncated PE/COFF header"))?;
    let machine = u16_le(pe, 4).unwrap();
    if machine != 0x8664 {
        return Err(bad(
            path,
            format!("Windows PE machine 0x{machine:04x} is not x86_64 (0x8664)"),
            fix,
        ));
    }
    let flags = u16_le(pe, 22).unwrap();
    if flags & 0x0002 == 0 || (flags & 0x2000 != 0) != dll {
        return Err(invalid(
            "PE image characteristics disagree with the staged file's executable or library role",
        ));
    }

    let header_end = 24 + usize::from(u16_le(pe, 20).unwrap());
    let header = pe
        .get(24..header_end)
        .filter(|h| h.len() >= 112 && u16_le(h, 0) == Some(0x20b))
        .ok_or_else(|| invalid("missing or truncated PE32+ optional header"))?;
    if u32_le(header, 108).unwrap() as usize > (header.len() - 112) / 8 {
        return Err(invalid("PE data directories exceed the optional header"));
    }
    let count = usize::from(u16_le(pe, 6).unwrap());
    let sections = pe
        .get(header_end..header_end + 40 * count)
        .filter(|_| (1..=96).contains(&count))
        .ok_or_else(|| invalid("missing or truncated PE section table"))?;
    let entry = u32_le(header, 16).unwrap();
    let mut has_entry = false;
    for section in sections.chunks_exact(40) {
        let raw_size = u32_le(section, 16).unwrap();
        let raw_start = u32_le(section, 20).unwrap();
        if raw_size != 0
            && (raw_start == 0 || u64::from(raw_start) + u64::from(raw_size) > bytes.len() as u64)
        {
            return Err(invalid("PE section data exceeds file bounds"));
        }
        let rva = u32_le(section, 12).unwrap();
        if u32_le(section, 36).unwrap() & 0x20000000 != 0
            && entry
                .checked_sub(rva)
                .is_some_and(|offset| offset < raw_size)
        {
            has_entry = true;
        }
    }
    if !(dll && entry == 0) && (entry == 0 || !has_entry) {
        return Err(invalid(
            "PE entry point is outside the file-backed executable sections",
        ));
    }
    Ok(())
}

/// Verifies a host executable (`bin/exact` or `bin/bun`) for `target`.
pub fn verify_host_executable(bytes: &[u8], target: &str, path: &str) -> Result<()> {
    match Target::parse(target)? {
        Target::LinuxX64 => verify_linux_elf_host(bytes, 62, path),
        Target::LinuxArm64 => verify_linux_elf_host(bytes, 183, path),
        Target::MacArm64 => {
            if let Some(magic) = u32_be(bytes, 0) {
                if matches!(magic, 0xCAFE_BABE | 0xBEBA_FECA | 0xCAFE_BABF | 0xBFBA_FECA) {
                    return verify_macho_fat(bytes, path, MachoPolicy::MacHost, false);
                }
            }
            verify_macho_thin(bytes, path, MachoPolicy::MacHost)
        }
        Target::WindowsX64 => verify_windows_image(bytes, path, false),
    }
}
