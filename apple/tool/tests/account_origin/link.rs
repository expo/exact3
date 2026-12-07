//! What a Simulator link map says an app took from the account-origin unit. The release
//! executable is stripped, so the map's objects say which Rust archives it linked and its
//! live symbols what it holds; a name the linker dead-stripped is not linked.
use exact_apple_tool::{build, ledger};

/// The Rust archives a link map took objects from, by file name.
pub fn archives(map: &str) -> Vec<&str> {
    let mut found: Vec<&str> = map
        .lines()
        .take_while(|line| !line.starts_with("# Sections:"))
        .filter_map(|line| {
            let (path, _) = line.split_once("] ")?.1.split_once(".a(")?;
            let name = path.rsplit('/').next()?;
            name.starts_with("libexact_").then_some(name)
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// The live symbols of a link map that name `prefix`.
pub fn live(map: &[u8], prefix: &str) -> Vec<String> {
    let symbols = ledger::live_symbols(map).unwrap_or_else(|e| panic!("{e}"));
    let mut found: Vec<String> = symbols
        .iter()
        .map(|symbol| String::from_utf8_lossy(symbol).into_owned())
        .filter(|symbol| symbol.contains(prefix))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// What an account app's link holds: its live account entries, or why it holds what it should
/// not: an origin taken from any archive but the account-origin unit's, or another origin's
/// view entries.
pub fn account_link(map: &[u8]) -> Result<Vec<String>, String> {
    let text = String::from_utf8_lossy(map);
    let taken = archives(&text);
    let units = [
        "libexact_apple_origin",
        "libexact_apple_account_origin",
        "libexact_apple_auth",
    ];
    let origins: Vec<_> = taken.iter().filter(|name| units.contains(name)).collect();
    if origins != [&"libexact_apple_account_origin"] {
        return Err(format!("the account app took its origin from {taken:?}"));
    }
    let origin_view = live(map, "exact_origin_view_");
    if !origin_view.is_empty() {
        return Err(format!(
            "the account app holds another origin's entries: {origin_view:?}"
        ));
    }
    let mut held = live(map, "exact_account_origin_");
    held.extend(live(map, "exact_account_view_"));
    Ok(held)
}

/// Why an app that is no account product holds account-origin code: the unit's archive among
/// its objects, or its symbols live.
pub fn no_account_code(map: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(map);
    if archives(&text).contains(&"libexact_apple_account_origin") {
        return Err("it took the account-origin archive".into());
    }
    for prefix in ["exact_account_", "AccountOrigin"] {
        let held = live(map, prefix);
        if !held.is_empty() {
            return Err(format!("it holds {held:?}"));
        }
    }
    Ok(())
}

/// The link map beside a product the build linked.
pub fn link_map(product: &build::Product) -> Vec<u8> {
    let out = product.bundle.parent().unwrap();
    std::fs::read(out.join("link.map")).unwrap()
}
