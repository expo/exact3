//! The region loaders a cold document opens its continuation by.
use super::*;

pub(super) const LOADER: &str = include_str!("../region-loader.js");
pub(super) const PRESS_LOADER: &str = include_str!("../region-press.js");
pub(super) fn quote_rows(rows: &[[serde_json::Value; 3]]) -> String {
    crate::sanitize::escape_inline_script(&serde_json::to_string(rows).unwrap())
}

/// The binding a shared region module declares as its first statement: the continuation its
/// loader opens. The host reads it there and refuses a record that names another.
pub(super) const CONTINUATION: &str = "regionContinuation";

pub(super) fn continuation_declaration(kernel: &str) -> String {
    format!("const {CONTINUATION}={};", resource::quote(kernel))
}

/// `kernel` is the expression the loader opens the continuation by.
pub(super) fn loader_from(
    source: &str,
    kernel: &str,
    data: &str,
    hints: &str,
    source_row: Option<&str>,
    redirects: bool,
) -> Result<String, String> {
    let mut js = String::new();
    let mut rest = source;
    let entry = source_row.map(|i| ("/*region.source*/", i));
    let redirect_slots = [
        ("/*region.redirects*/", hints),
        (
            "/*region.hints*/",
            if hints.is_empty() {
                ""
            } else {
                ",regionHints:hints"
            },
        ),
    ];
    for (slot, value) in std::iter::once(("/*region.data*/", data))
        .chain(entry.filter(|_| redirects))
        .chain(std::iter::once(("/*region.kernel*/", kernel)))
        .chain(entry.filter(|_| !redirects))
        .chain(redirects.then_some(redirect_slots).into_iter().flatten())
    {
        let (head, tail) = rest
            .split_once(slot)
            .filter(|_| source.matches(slot).count() == 1)
            .ok_or_else(|| format!("Region loader needs one {slot} slot in order"))?;
        js.push_str(head);
        js.push_str(value);
        rest = tail;
    }
    js.push_str(rest);
    Ok(js)
}

pub(super) fn loader(
    kernel: &str,
    full_manifest: &str,
    hints: &str,
    press: Option<&PressRows>,
    fallback: bool,
    redirects: bool,
    literal_build: bool,
    integrity: bool,
    capture: &str,
) -> Result<String, String> {
    let single = !redirects && press.is_some_and(|rows| rows.single);
    let (template, manifest, source_row, aliases) = match press {
        Some(rows) => (
            PRESS_LOADER,
            rows.manifest.as_str(),
            (!single).then_some("source"),
            rows.aliases,
        ),
        None => (LOADER, full_manifest, None, false),
    };
    let source = loader_template(template, fallback, aliases, single, redirects, integrity);
    let source = crate::routes::select_template(&source, "literal", literal_build);
    let source: String = source.lines().map(str::trim).collect();
    // The press loader is one module an app's documents share: each passes its root, its state
    // and its route's row. It, and the shared URL module that holds the verifying loader, open
    // the continuation they declare first; an inline loader names it in place.
    let mut js = match press {
        Some(_) => continuation_declaration(kernel) + "export default(r,regionState,source)=>{",
        None => GUARD[usize::from(literal_build)].to_owned(),
    };
    let kernel = match press.is_some() || integrity {
        true => CONTINUATION.to_owned(),
        false => resource::quote(kernel),
    };
    if integrity {
        js.push_str("if(!document.createElement('link').relList.supports('modulepreload'))return;const loadRegion=regionState.loadTemplate;");
    }
    js.extend(include_str!("../literal-door.js").lines().map(str::trim));
    js.push_str(capture);
    js.push_str(&loader_from(
        &source, &kernel, manifest, hints, source_row, redirects,
    )?);
    js.truncate(js.trim_end().len());
    if press.is_some() {
        js.push('}');
    }
    js.push('\n');
    Ok(js)
}

pub(super) fn loader_template(
    template: &str,
    fallback: bool,
    aliases: bool,
    single: bool,
    redirects: bool,
    integrity: bool,
) -> String {
    let source = crate::routes::select_template(template, "integrity", integrity);
    let source = crate::routes::select_template(&source, "fallback", fallback);
    let source = crate::routes::select_template(&source, "aliases", aliases);
    let source = crate::routes::select_template(&source, "single", single);
    crate::routes::select_template(&source, "redirect", redirects)
}

/// The navigation guard of a boot, as it returns before any door is attached.
pub(super) const GUARD: [&str; 2] = ["if(!window.navigation)return;", literal::DOOR_GUARD];
