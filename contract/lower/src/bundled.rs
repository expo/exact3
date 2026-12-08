//! A literal file an `image`, `video` or `audio` names is read from the
//! app's `assets/` (or `deck/`), the folders every host ships for them, so
//! `image "public/logo.png"` built green and drew nothing on the phone
//!. A `host.*.resources` tree is not one: it ships
//! separately, for native code and `fs.read bundle:/` (docs/reference.md). A
//! URL, a symbol, a host path (`/…`) or a computed source is not a file of
//! the app's; a bare word is `lower-image-source`'s warning.

use crate::LowerError;
use contract_syntax::{Expr, File, Node, Span, TemplatePart};
use std::path::Path;

/// The folders the build bundles into the app.
const BUNDLED: &[&str] = &["assets", "deck"];

/// Literal bundled paths, and SVG image files checked by the native parser
/// (LLP 1011.001 D5), once per place written.
pub(crate) fn check(
    view: &[Node],
    root: &Path,
    native: bool,
) -> (Vec<LowerError>, Vec<LowerError>) {
    let (mut out, mut warnings) = (Vec::new(), Vec::new());
    let mut images = Vec::new();
    sources(view, |what, source, span| {
        if what == "image source" && !images.contains(&(source.clone(), span)) {
            images.push((source.clone(), span));
            image_svg(root, native, &source, span, &mut out, &mut warnings);
        }
        if let Some(e) = refusal(what, &source, span) {
            // A component used twice is inlined twice: one refusal for its source.
            if !out.contains(&e) {
                out.push(e);
            }
        }
    });
    (out, warnings)
}

/// Literal bundled SVG images the build may read, including files not yet
/// present. Watchers use the same path and expression rules as lowering,
/// resolved via a memoized unexpanded component-DAG walk propagating constant
/// string/template bindings strictly to `image` arguments (`LLP 1229.004` D3.3)
/// so split templates like `` `${dir}/icon.${"svg"}` `` are caught without
/// triggering on unrelated `"SVG"` labels.
pub fn image_svg_paths(file: &File) -> Vec<String> {
    let mut paths = Vec::new();
    let mut comps = std::collections::HashMap::<&str, &contract_syntax::Component>::new();
    for c in file.components.iter().chain(file.members.iter()) {
        comps.entry(c.name.as_str()).or_insert(c);
    }
    let Some(root) = file.components.first() else {
        return paths;
    };
    let mut visited = std::collections::BTreeSet::<(String, Vec<(String, String)>)>::new();
    let mut active = std::collections::BTreeSet::<&str>::new();
    let mut env = std::collections::BTreeMap::<String, String>::new();
    collect_comp_svgs(
        root,
        &comps,
        &mut env,
        &mut active,
        &mut visited,
        &mut paths,
    );
    paths
}

fn eval_const_str(e: &Expr, env: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    match e {
        Expr::Str(s, _) => vec![s.clone()],
        Expr::Ident(name, _) => env.get(name).cloned().into_iter().collect(),
        Expr::Binary(contract_syntax::BinOp::Add, left, right, _) => {
            let ls = eval_const_str(left, env);
            let rs = eval_const_str(right, env);
            let mut out = Vec::new();
            for l in &ls {
                for r in &rs {
                    out.push(format!("{l}{r}"));
                }
            }
            out
        }
        Expr::Template(parts, _) => {
            let mut acc = vec![String::new()];
            for p in parts {
                match p {
                    TemplatePart::Text(t) => {
                        for s in &mut acc {
                            s.push_str(t);
                        }
                    }
                    TemplatePart::Expr(inner) => {
                        let vals = eval_const_str(inner, env);
                        if vals.is_empty() {
                            return Vec::new();
                        }
                        let mut next = Vec::with_capacity(acc.len() * vals.len());
                        for prefix in &acc {
                            for v in &vals {
                                next.push(format!("{prefix}{v}"));
                            }
                        }
                        acc = next;
                    }
                }
            }
            acc
        }
        Expr::Ternary(_, then, otherwise, _) => {
            let mut out = eval_const_str(then, env);
            out.extend(eval_const_str(otherwise, env));
            out
        }
        _ => Vec::new(),
    }
}

fn collect_comp_svgs<'a>(
    comp: &'a contract_syntax::Component,
    comps: &std::collections::HashMap<&'a str, &'a contract_syntax::Component>,
    inherited: &mut std::collections::BTreeMap<String, String>,
    active: &mut std::collections::BTreeSet<&'a str>,
    visited: &mut std::collections::BTreeSet<(String, Vec<(String, String)>)>,
    paths: &mut Vec<String>,
) {
    if !active.insert(comp.name.as_str()) {
        return;
    }
    let mut env = inherited.clone();
    for p in &comp.params.list {
        if !p.default.is_empty() {
            env.entry(p.name.clone())
                .or_insert_with(|| p.default.clone());
        }
    }
    for b in comp
        .states
        .iter()
        .chain(comp.derives.iter())
        .chain(comp.provides.iter())
    {
        let vals = eval_const_str(&b.expr, &env);
        if vals.len() == 1 {
            env.insert(b.name.clone(), vals.into_iter().next().unwrap());
        }
    }
    let key_env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    if visited.insert((comp.name.clone(), key_env)) {
        collect_nodes_svgs(&comp.view, comps, &env, active, visited, paths);
    }
    active.remove(comp.name.as_str());
}

fn collect_nodes_svgs<'a>(
    nodes: &'a [Node],
    comps: &std::collections::HashMap<&'a str, &'a contract_syntax::Component>,
    env: &std::collections::BTreeMap<String, String>,
    active: &mut std::collections::BTreeSet<&'a str>,
    visited: &mut std::collections::BTreeSet<(String, Vec<(String, String)>)>,
    paths: &mut Vec<String>,
) {
    for node in nodes {
        match node {
            Node::Element {
                tag,
                positional,
                children,
                ..
            } => {
                if tag == "image" {
                    if let Some(arg) = positional.first() {
                        for cand in eval_const_str(arg, env) {
                            if let Some(p) = svg_path(&cand) {
                                if !paths.iter().any(|x| x == p) {
                                    paths.push(p.to_string());
                                }
                            }
                        }
                    }
                }
                collect_nodes_svgs(children, comps, env, active, visited, paths);
            }
            Node::Use {
                name,
                args,
                children,
                ..
            } => {
                if let Some(&callee) = comps.get(name.as_str()) {
                    let mut child_env = std::collections::BTreeMap::new();
                    for a in args {
                        let vals = eval_const_str(&a.value, env);
                        if vals.len() == 1 {
                            child_env.insert(a.name.clone(), vals.into_iter().next().unwrap());
                        }
                    }
                    collect_comp_svgs(callee, comps, &mut child_env, active, visited, paths);
                }
                collect_nodes_svgs(children, comps, env, active, visited, paths);
            }
            Node::Let {
                name, value, body, ..
            } => {
                let mut inner_env = env.clone();
                let vals = eval_const_str(value, env);
                if vals.len() == 1 {
                    inner_env.insert(name.clone(), vals.into_iter().next().unwrap());
                }
                collect_nodes_svgs(body, comps, &inner_env, active, visited, paths);
            }
            other => {
                for list in other.child_lists() {
                    collect_nodes_svgs(list, comps, env, active, visited, paths);
                }
            }
        }
    }
}

fn sources(view: &[Node], mut visit: impl FnMut(&str, String, Span)) {
    let mut stack: Vec<&Node> = view.iter().rev().collect();
    while let Some(node) = stack.pop() {
        let children: Vec<&Node> = match node {
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                ..
            } => {
                let mut sources: Vec<(&str, &Expr)> = Vec::new();
                let what = match tag.as_str() {
                    "image" => Some("image source"),
                    "video" => Some("video source"),
                    "audio" => Some("audio source"),
                    _ => None,
                };
                if let Some(what) = what {
                    sources.extend(positional.first().map(|e| (what, e)));
                }
                if matches!(tag.as_str(), "video" | "audio") {
                    for a in attrs {
                        match a.name.as_str() {
                            "src" => sources.push((what.unwrap_or_default(), &a.value)),
                            "poster" => sources.push(("video poster", &a.value)),
                            _ => {}
                        }
                    }
                }
                for (what, e) in sources {
                    let mut found = Vec::new();
                    literals(e, &mut found);
                    for (source, span) in found {
                        visit(what, source, span);
                    }
                }
                children.iter().collect()
            }
            other => other.child_lists().flatten().collect(),
        };
        stack.extend(children.into_iter().rev());
    }
}

fn svg_path(source: &str) -> Option<&str> {
    let mut path = source;
    while let Some(relative) = path.strip_prefix("./") {
        path = relative;
    }
    (exact_plan::is_portable_asset_path(path)
        && path.to_ascii_lowercase().ends_with(".svg")
        && path
            .split_once('/')
            .is_some_and(|(dir, _)| BUNDLED.contains(&dir)))
    .then_some(path)
}

/// A literal SVG under a bundled folder; remote, mutable and computed
/// sources and files unavailable at build are the host's to check at run time.
fn image_svg(
    root: &Path,
    native: bool,
    source: &str,
    span: Span,
    errors: &mut Vec<LowerError>,
    warnings: &mut Vec<LowerError>,
) {
    let Some(path) = svg_path(source) else {
        return;
    };
    let Ok(bytes) = std::fs::read(root.join(path)) else {
        return;
    };
    // Native loaders identify raster formats by bytes, regardless of the suffix.
    if raster(&bytes) {
        return;
    }
    let parsed = String::from_utf8(bytes)
        .map_err(|e| e.to_string())
        .and_then(|text| exact_svg_file::parse(&text).map_err(|e| e.to_string()));
    let diagnostic = |reason: &str, fix: &str| LowerError {
        id: "lower-image-svg",
        message: format!("image source `{source}` on native hosts: {reason}. To fix it, {fix}"),
        span,
    };
    match parsed {
        Ok(document) => {
            for reason in document.warnings {
                warnings.push(diagnostic(
                    &reason,
                    "rewrite the named construct as static SVG shapes or use a raster image; use inline SVG for animation",
                ));
            }
        }
        Err(reason) => {
            let error = diagnostic(
                &format!("the SVG parser refuses this file: {reason}"),
                "correct the SVG or use a raster image",
            );
            if native {
                errors.push(error);
            } else {
                warnings.push(error);
            }
        }
    }
}

fn raster(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
        || bytes.starts_with(b"BM")
        || bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*")
        || bytes.starts_with(b"\0\0\x01\0")
        || (bytes.get(4..8) == Some(b"ftyp")
            && matches!(
                bytes.get(8..12),
                Some(b"avif" | b"avis" | b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1")
            ))
}

/// The literal strings `e` can be: a string, a template of literals, either
/// arm of a choice.
fn literals(e: &Expr, out: &mut Vec<(String, Span)>) {
    match e {
        Expr::Str(s, at) => out.push((s.clone(), *at)),
        Expr::Template(parts, at) => {
            if let Some(s) = crate::symbols::constant(parts) {
                out.push((s, *at));
            }
        }
        Expr::Ternary(_, a, b, _) => {
            literals(a, out);
            literals(b, out);
        }
        Expr::Let { body, .. } => literals(body, out),
        _ => {}
    }
}

/// The refusal for one literal source, when it is a relative file path
/// whose first folder is not one the build bundles.
fn refusal(what: &str, source: &str, span: Span) -> Option<LowerError> {
    if !is_outside(source) {
        return None;
    }
    let name = source.rsplit(['/', '\\']).next().unwrap_or(source);
    // `Assets/` resolves on a Mac's case-insensitive volume and nowhere
    // case-sensitive (Linux, a web server): the folder's own spelling.
    let first = source.split('/').find(|s| !s.is_empty() && *s != ".");
    let message = match first.and_then(|f| BUNDLED.iter().find(|b| b.eq_ignore_ascii_case(f) && **b != f)) {
        Some(folder) => format!(
            "{what} `{source}` spells the {folder}/ folder in another case, which a case-sensitive file system (Linux, a web server) does not find; write it \"{folder}/…\" in lowercase"
        ),
        None => format!(
            "{what} `{source}` is outside assets/, the folder every host ships the app's pictures and media from; move the file under assets/ and write \"assets/{name}\""
        ),
    };
    Some(LowerError {
        id: "lower-asset-path",
        message,
        span,
    })
}

/// A relative file path (it has a folder or an extension) that leaves the
/// app or starts outside [`BUNDLED`]. A scheme (`https:`, `symbol:`,
/// `data:`, a package's), a host path (`/…`) and a bare word are not. Folders
/// are `/`-separated on every host, as for fonts and sounds
/// (`exact_plan::is_portable_asset_path`), so a backslash is outside.
fn is_outside(source: &str) -> bool {
    let scheme = source.split_once(':').is_some_and(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    if source.is_empty() || scheme || source.starts_with('/') || !source.contains(['/', '.', '\\'])
    {
        return false;
    }
    if source.contains('\\') || source.split('/').any(|s| s == "..") {
        return true;
    }
    let mut folders = source.split('/').filter(|s| !s.is_empty() && *s != ".");
    let first = folders.next();
    // `assets/` itself, with no file under it, names nothing either.
    !(first.is_some_and(|f| BUNDLED.contains(&f)) && folders.next().is_some())
}

#[cfg(test)]
mod tests {
    use super::{image_svg_paths, is_outside};
    use std::time::Instant;

    #[test]
    fn image_svg_paths_skips_inlining_without_svg_and_still_finds_prop_svg() {
        // 16-level binary component diamond (65,536 expanded leaves) with no SVG:
        // must return empty immediately without invoking `contract_syntax::inline`.
        let mut src = String::from("component App {\n  view { L0() }\n}\n");
        for k in 0..16 {
            src.push_str(&format!(
                "component L{k} {{\n  view {{\n    column {{\n      L{}()\n      L{}()\n    }}\n  }}\n}}\n",
                k + 1,
                k + 1
            ));
        }
        src.push_str("component L16 {\n  view { image(\"assets/photo.png\") }\n}\n");
        let file = contract_syntax::parse(&src).expect("parse component diamond");
        let t0 = Instant::now();
        let paths = image_svg_paths(&file);
        let elapsed = t0.elapsed();
        assert!(paths.is_empty());
        assert!(
            elapsed.as_millis() <= 20,
            "image_svg_paths took {} ms on an SVG-free 16-level component diamond",
            elapsed.as_millis()
        );

        // Positive case: bundled `.svg` passed via component prop must still be discovered.
        let with_svg = "component App {\n  view { Icon(src=\"assets/icons/star.svg\") }\n}\n\
            component Icon {\n  props { src: string }\n  view { image(src) }\n}\n";
        let svg_file = contract_syntax::parse(with_svg).expect("parse prop-svg fixture");
        assert_eq!(image_svg_paths(&svg_file), vec!["assets/icons/star.svg"]);

        // LLP 1229.004 S2e: split-template `.svg` across distinct prop values is discovered,
        // while an unrelated `"SVG"` label inside a 16-level diamond does not expand or match.
        let split_svg = "component App {\n  view {\n    column {\n      Badge(name=\"logo\")\n      Badge(name=\"hero\")\n    }\n  }\n}\n\
            component Badge {\n  props { name: string }\n  view { image(\"assets/icons/\" + name + \".svg\") }\n}\n";
        let split_file = contract_syntax::parse(split_svg).expect("parse split-template svg");
        assert_eq!(
            image_svg_paths(&split_file),
            vec!["assets/icons/logo.svg", "assets/icons/hero.svg"]
        );

        let mut svg_label_diamond = String::from("component App {\n  view { L0() }\n}\n");
        for k in 0..16 {
            svg_label_diamond.push_str(&format!(
                "component L{k} {{\n  view {{\n    column {{\n      L{}()\n      L{}()\n    }}\n  }}\n}}\n",
                k + 1,
                k + 1
            ));
        }
        svg_label_diamond.push_str("component L16 {\n  view { text(\"SVG export\") }\n}\n");
        let label_file =
            contract_syntax::parse(&svg_label_diamond).expect("parse SVG-label diamond");
        let t1 = Instant::now();
        assert!(image_svg_paths(&label_file).is_empty());
        assert!(
            t1.elapsed().as_millis() <= 20,
            "unrelated SVG label took {} ms on 16-level diamond",
            t1.elapsed().as_millis()
        );
    }

    #[test]
    fn a_literal_file_outside_assets_is_refused_and_urls_and_bundled_paths_are_not() {
        for outside in [
            "public/logo.png",
            "logo.png",
            "./public/logo.png",
            "images/a/b.jpg",
            "assets/../public/logo.png",
            "../logo.png",
            "src/assets/logo.png",
            "public/clip.mp4",
            "assets\\logo.png",
            "assets/..",
        ] {
            assert!(is_outside(outside), "{outside} ships");
        }
        for fine in [
            "assets/logo.png",
            "./assets/logo.png",
            "assets/icons/star.svg",
            "deck/slide.png",
            "https://example.com/logo.png",
            "http://example.com/a.png",
            "symbol:heart",
            "symbol:sf/heart.text.square",
            "data:image/png;base64,iVBORw0",
            "app:/tmp/frame.jpg",
            "blob:abc",
            "/assets/photo.jpg",
            "gear",
            "",
        ] {
            assert!(!is_outside(fine), "{fine} is refused");
        }
    }
}
