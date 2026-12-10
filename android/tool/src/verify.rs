use crate::delivery::ASSET;
use crate::sdk::{run, Sdk};
use crate::{Product, Result, Sizes, LIBRARY, MIN_SDK, PAGE, PLAN, TARGET_SDK};
use std::collections::HashSet;
use std::{fs, path::Path};

/// `delivery` says the build stored a validated `delivery.json`; only then is that entry allowed.
pub(crate) fn verify(
    bytes: &[u8],
    product: Product,
    ceiling: Sizes,
    delivery: bool,
    inspect: impl FnOnce() -> Result<(String, String)>,
) -> Result<Sizes> {
    let sizes = measure(bytes, product, delivery)?;
    sizes.check(ceiling)?;
    let (badge, tree) = inspect()?;
    badging(&badge, product)?;
    native_extraction(&tree)?;
    Ok(sizes)
}

pub(crate) fn native_extraction(tree: &str) -> Result<()> {
    // The pinned aapt2 indents direct children of the manifest six spaces.
    let element = "      E: application ";
    if attribute(tree, element, "extractNativeLibs(0x010104ea)") != Some(vec!["false"]) {
        return Err("android:extractNativeLibs must be explicitly false on application; rebuild the manifest".into());
    }
    Ok(())
}

/// The values of the platform attribute `name` (with its resource identifier) among the
/// attributes of the sole `element` line of the pinned aapt2's manifest tree, its
/// indentation included, or none when there is no such element or more than one.
pub(crate) fn attribute<'a>(tree: &'a str, element: &str, name: &str) -> Option<Vec<&'a str>> {
    let depth = element.len() - element.trim_start().len() + 2;
    let attributes = format!("{:depth$}A: ", "");
    let value = format!("{attributes}http://schemas.android.com/apk/res/android:{name}=");
    let mut lines = tree.lines();
    lines.find(|line| line.starts_with(element))?;
    let mut found = Vec::new();
    for line in lines.by_ref() {
        if let Some(v) = line.strip_prefix(&value) {
            found.push(v);
        } else if !line.starts_with(&attributes) {
            if line.starts_with(element) {
                return None;
            }
            break;
        }
    }
    if lines.any(|line| line.starts_with(element)) {
        return None;
    }
    Some(found)
}

fn badging(output: &str, product: Product) -> Result<()> {
    let package = product.package();
    let activity = format!("{package}.MainActivity");
    launchable(output, package, MIN_SDK, TARGET_SDK, &activity)
}

/// Checks the badging names `package`, its least API, the API it targets and the one
/// launchable `activity`, and is not debuggable.
pub(crate) fn launchable(
    output: &str,
    package: &str,
    min: u32,
    target: u32,
    activity: &str,
) -> Result<()> {
    for (prefix, value, name) in [
        ("package: name=", package.to_owned(), "package"),
        ("minSdkVersion:", min.to_string(), "minSdk"),
        ("targetSdkVersion:", target.to_string(), "targetSdk"),
        (
            "launchable-activity: name=",
            activity.into(),
            "launchable Activity",
        ),
    ] {
        let actual: Vec<_> = output
            .lines()
            .filter_map(|line| line.strip_prefix(prefix))
            .map(|line| {
                line.strip_prefix('\'')
                    .and_then(|line| line.split_once('\'').map(|(value, _)| value))
            })
            .collect();
        if actual.as_slice() != [Some(value.as_str())] {
            return Err(format!("{name} must be {value}; rebuild the manifest"));
        }
    }
    if output.lines().any(|line| line == "application-debuggable") {
        return Err("release APK is debuggable; rebuild the release manifest".into());
    }
    Ok(())
}

fn measure(bytes: &[u8], product: Product, delivery: bool) -> Result<Sizes> {
    let invalid = "APK ZIP directory is malformed; rebuild the APK";
    let (directory, mut index, count) = directory(bytes).ok_or(invalid)?;
    let block = signature(bytes, index).ok_or(
        "APK signature block is missing or malformed; sign the aligned APK with apksigner",
    )?;
    let payload_end = index - block;
    let mut seen = HashSet::with_capacity(count);
    let mut bootstrap = 0;
    let mut sizes = Sizes {
        apk: bytes.len() as u64,
        signature: block as u64,
        ..Sizes::default()
    };
    for _ in 0..count {
        let central = bytes
            .get(index..directory)
            .filter(|row| row.len() >= 46 && row.starts_with(b"PK\x01\x02"))
            .ok_or(invalid)?;
        if half(central, 8) & 8 != 0 {
            return Err(
                "APK ZIP data descriptors are unsupported; rebuild with the SDK pipeline".into(),
            );
        }
        let (entry, length) = entry(bytes, payload_end, central).ok_or(invalid)?;
        index += length;
        if !seen.insert(entry.name) {
            return Err(format!(
                "duplicate APK entry {}; rebuild the APK",
                entry.name
            ));
        }
        let len = entry.data.len() as u64;
        match entry.name {
            LIBRARY if matches!(product, Product::Hello) => {
                if entry.method != 0 {
                    return Err("native library must be stored; pack it with zip -0".into());
                }
                elf(entry.data)?;
                sizes.library = len;
            }
            PLAN if matches!(product, Product::Hello) => sizes.plan = len,
            ASSET if delivery && matches!(product, Product::Hello) => bootstrap = len,
            "classes.dex" => sizes.dex = len,
            "AndroidManifest.xml" => sizes.resources += len,
            "resources.arsc" if entry.method == 0 => sizes.resources += len,
            name => {
                return Err(format!(
                    "unexpected APK entry {name}; rebuild the product package"
                ));
            }
        }
    }
    if index != directory {
        return Err(invalid.into());
    }
    if !seen.contains("AndroidManifest.xml")
        || !seen.contains("resources.arsc")
        || sizes.dex == 0
        || matches!(product, Product::Hello) && (sizes.library == 0 || sizes.plan == 0)
        || delivery && !seen.contains(ASSET)
    {
        return Err("APK entries are missing; rebuild the product package".into());
    }
    // The delivery bootstrap is an app asset like the plan and is counted with it.
    sizes.plan += bootstrap;
    sizes.zip_overhead = sizes
        .apk
        .checked_sub(sizes.library + sizes.dex + sizes.resources + sizes.plan + sizes.signature)
        .ok_or(invalid)?;
    Ok(sizes)
}

pub(crate) struct Entry<'a> {
    pub(crate) name: &'a str,
    pub(crate) method: u16,
    pub(crate) uncompressed_len: usize,
    pub(crate) data: &'a [u8],
}

// The SDK pipeline produces single-disk ZIP32 APKs without archive comments. Hello stores
// at most six entries: manifest, resources, dex, library, plan and a delivery bootstrap; the
// game package six: manifest, resources, dex, library and two shader bundles.
pub(crate) fn directory(bytes: &[u8]) -> Option<(usize, usize, usize)> {
    directory_in_range(bytes, 3, 6)
}

pub(crate) fn directory_in_range(
    bytes: &[u8],
    min: usize,
    max: usize,
) -> Option<(usize, usize, usize)> {
    let end = bytes.len().checked_sub(22)?;
    let record = &bytes[end..];
    let offset = word(record, 16) as usize;
    let count = half(record, 10) as usize;
    (record.starts_with(b"PK\x05\x06\0\0\0\0")
        && half(record, 8) as usize == count
        && (min..=max).contains(&count)
        && half(record, 20) == 0
        && offset.checked_add(word(record, 12) as usize)? == end)
        .then_some((end, offset, count))
}

pub(crate) fn signature(bytes: &[u8], directory: usize) -> Option<usize> {
    let footer = directory.checked_sub(24)?;
    let len = usize::try_from(wide(bytes, footer)).ok()?.checked_add(8)?;
    let start = directory.checked_sub(len)?;
    (len >= 32
        && &bytes[footer + 8..directory] == b"APK Sig Block 42"
        && wide(bytes, start) == (len - 8) as u64)
        .then_some(len)
}

pub(crate) fn entry<'a>(
    bytes: &'a [u8],
    payload_end: usize,
    central: &'a [u8],
) -> Option<(Entry<'a>, usize)> {
    let name_len = half(central, 28) as usize;
    let name_end = 46 + name_len;
    let next = name_end + half(central, 30) as usize + half(central, 32) as usize;
    let local = bytes.get(word(central, 42) as usize..payload_end)?;
    if local.len() < 30 || !local.starts_with(b"PK\x03\x04") || next > central.len() {
        return None;
    }
    let method = half(central, 10);
    let flags = half(central, 8);
    let name = central.get(46..name_end)?;
    let len = word(central, 20) as usize;
    let uncompressed_len = word(central, 24) as usize;
    if flags & 1 != 0
        || !matches!(method, 0 | 8)
        || method == 0 && len != uncompressed_len
        || half(local, 6) != flags
        || half(local, 8) != method
        || local[14..26] != central[16..28]
        || half(local, 26) as usize != name_len
        || local.get(30..30 + name_len)? != name
    {
        return None;
    }
    let start = 30 + name_len + half(local, 28) as usize;
    Some((
        Entry {
            name: std::str::from_utf8(name).ok()?,
            method,
            uncompressed_len,
            data: local.get(start..start.checked_add(len)?)?,
        },
        next,
    ))
}

pub(crate) fn elf(bytes: &[u8]) -> Result<()> {
    let invalid = "native library must be an ELF64 AArch64 shared object; rebuild with NDK clang";
    if bytes.len() < 64
        || !bytes.starts_with(b"\x7fELF\x02\x01\x01")
        || half(bytes, 16) != 3
        || half(bytes, 18) != 183
        || half(bytes, 54) != 56
    {
        return Err(invalid.into());
    }
    let count = half(bytes, 56) as usize;
    let offset = usize::try_from(wide(bytes, 32)).map_err(|_| invalid)?;
    let end = offset.checked_add(count * 56).ok_or(invalid)?;
    let headers = bytes.get(offset..end).ok_or(invalid)?;
    let mut loads = 0;
    for (index, header) in headers.chunks_exact(56).enumerate() {
        if word(header, 0) != 1 {
            continue;
        }
        loads += 1;
        let (offset, address, file, memory, alignment) = (
            wide(header, 8),
            wide(header, 16),
            wide(header, 32),
            wide(header, 40),
            wide(header, 48),
        );
        if alignment < PAGE
            || !alignment.is_power_of_two()
            || offset % alignment != address % alignment
            || file > memory
            || offset.saturating_add(file) > bytes.len() as u64
        {
            return Err(format!(
                "PT_LOAD #{index} has invalid bounds or 16 KiB alignment; relink with -Wl,-z,max-page-size={PAGE}"
            ));
        }
    }
    if loads == 0 {
        return Err("native library has no PT_LOAD segments; rebuild the shared object".into());
    }
    Ok(())
}

pub(crate) fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn wide(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

pub(crate) fn no_driver(symbols: &str) -> Result<()> {
    if symbols.trim().is_empty() {
        return Err(
            "native symbol table is empty; inspect the release library before stripping".into(),
        );
    }
    for line in symbols.lines() {
        let name = line.to_ascii_lowercase();
        if [
            "_development::",
            "::development::",
            "read_development",
            "agent_driver",
            "agentdriver",
            "dev_driver",
            "devdriver",
            "exactdrive",
            "exact_runner::agent::handle",
            "exact_runner::runner::modules::agent::",
            "exact_session::test_driver::run",
            "exact_session::cli::authored_test",
            "exact_session::serve",
        ]
        .iter()
        .any(|word| name.contains(word))
        {
            return Err(format!(
                "development or agent driver symbol {line}; link only the release session"
            ));
        }
    }
    Ok(())
}

const DELIVERY_EXPORTS: [&str; 19] = [
    "Java_dev_exact_core_ExactDelivery_nativeAbandon",
    "Java_dev_exact_core_ExactDelivery_nativeActivate",
    "Java_dev_exact_core_ExactDelivery_nativeApplyUpdate",
    "Java_dev_exact_core_ExactDelivery_nativeDestroy",
    "Java_dev_exact_core_ExactDelivery_nativeMarkAbnormalExit",
    "Java_dev_exact_core_ExactDelivery_nativeMarkCleanExit",
    "Java_dev_exact_core_ExactDelivery_nativeMarkCrashMarker",
    "Java_dev_exact_core_ExactDelivery_nativeMarkFirstPixel",
    "Java_dev_exact_core_ExactDelivery_nativeMarkHealthy",
    "Java_dev_exact_core_ExactDelivery_nativeOpen",
    "Java_dev_exact_core_ExactDelivery_nativeOpenApp",
    "Java_dev_exact_core_ExactDelivery_nativeOpenAsset",
    "Java_dev_exact_core_ExactDelivery_nativeOpenBootstrap",
    "Java_dev_exact_core_ExactDelivery_nativeReportUnhealthy",
    "Java_dev_exact_core_ExactDelivery_nativeResume",
    "Java_dev_exact_core_ExactDelivery_nativeStageBlobFile",
    "Java_dev_exact_core_ExactDelivery_nativeStageMetadata",
    "Java_dev_exact_core_ExactDelivery_nativeStatus",
    "Java_dev_exact_core_ExactDelivery_nativeSuspend",
];

/// `delivery` admits the delivery entry points; without it they are refused.
pub(crate) fn exports(symbols: &str, delivery: bool) -> Result<()> {
    let mut expected = vec![
        "Java_dev_exact_core_ExactJni_appCreate",
        "Java_dev_exact_core_ExactJni_appDestroy",
        "Java_dev_exact_core_ExactJni_sessionAcknowledge",
        "Java_dev_exact_core_ExactJni_sessionCreate",
        "Java_dev_exact_core_ExactJni_sessionDestroy",
        "Java_dev_exact_core_ExactJni_sessionDrain",
        "Java_dev_exact_core_ExactJni_sessionPostInput",
        "Java_dev_exact_core_ExactJni_sessionRevisionRange",
        "Java_dev_exact_core_SceneCatalogueJni_fingerprint",
    ];
    if delivery {
        expected.extend(DELIVERY_EXPORTS);
        expected.sort_unstable();
    }
    let mut actual: Vec<_> = symbols
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    actual.sort_unstable();
    if actual != expected {
        return Err(format!(
            "unexpected release exports {actual:?}; expected only {expected:?}"
        ));
    }
    Ok(())
}

pub(crate) fn verify_apk(
    sdk: &Sdk,
    signed: &Path,
    product: Product,
    ceiling: Sizes,
    delivery: bool,
) -> Result<Sizes> {
    let bytes = fs::read(signed).map_err(|error| format!("read signed APK: {error}"))?;
    verify(&bytes, product, ceiling, delivery, || inspect(sdk, signed))
}

pub(crate) fn inspect(sdk: &Sdk, signed: &Path) -> Result<(String, String)> {
    run(
        sdk.command(&sdk.zipalign)
            .args(["-c", "-P", "16", "-v", "4"])
            .arg(signed),
        "verify APK ZIP alignment",
    )?;
    let signature = run(
        sdk.command(&sdk.apksigner)
            .args(["verify", "--verbose", "--Werr"])
            .arg(signed),
        "verify APK signature",
    )?;
    if !signature.lines().any(|line| {
        ["v2", "v3", "v3.1"].iter().any(|scheme| {
            line.starts_with(&format!("Verified using {scheme} scheme")) && line.ends_with(": true")
        })
    }) {
        return Err(
            "APK signature requires v2 or later; sign the aligned APK with apksigner".into(),
        );
    }
    let badge = run(
        sdk.command(&sdk.aapt2)
            .args(["dump", "badging"])
            .arg(signed),
        "verify Android manifest badging",
    )?;
    let tree = run(
        sdk.command(&sdk.aapt2)
            .args(["dump", "xmltree", "--file", "AndroidManifest.xml"])
            .arg(signed),
        "read the signed Android manifest",
    )?;
    Ok((badge, tree))
}
