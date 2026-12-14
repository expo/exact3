//! Watch admission (LLP 1126.002 D9): what the watch's live driver draws and
//! takes as input. The schema's `watch` column admits a prop or style row,
//! as `snapshot` does for a widget; absence refuses it at bake, with the edit
//! to make, so the watch never meets a node it cannot place.

use crate::CompileError;
use contract_lower::tags::{attr_valued, AttrTarget};
use contract_syntax::{Attr, Expr, File, Node, Span, TemplatePart};
use exact_kernel_style::{PropId, StyleId};
use exact_plan::Plan;
use std::{collections::HashSet, path::Path, sync::OnceLock};

/// The elements the driver draws: the snapshot driver's, and what a live
/// session adds (a scroller, a button, a text field).
const TAGS: &[&str] = &[
    "view", "box", "row", "column", "text", "image", "link", "main", "section", "header", "footer",
    "article", "aside", "hr", "time", "progress", "scroll", "button", "input",
];

/// The events the driver delivers: a tap, a field's text, and the
/// platform's Back to a navigation root. A scroller's offset reaches the
/// runner, but its `scroll` and `scrollend` are not dispatched yet.
const HANDLERS: &[&str] = &["press", "input", "navigate"];

/// A horizontal scroller: the driver scrolls vertically only. A value it
/// cannot read at bake may be one.
fn scrolls_across(row: StyleId, value: &Expr) -> bool {
    row.name() == "overflow_x"
        && match value {
            Expr::Str(s, _) => matches!(s.trim(), "scroll" | "auto"),
            _ => true,
        }
}

fn column(table: &str, name: &str) -> HashSet<String> {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/tables/schema.json"))
            .expect("schema JSON");
    schema[table]
        .as_array()
        .expect("schema rows")
        .iter()
        .filter_map(|row| {
            let mark = row["watch"].as_str()?;
            assert_eq!(mark, "admit", "unknown watch admission");
            Some(row[name].as_str().expect("row name").to_string())
        })
        .collect()
}

/// Whether the watch driver admits a style row.
pub fn admits(row: StyleId) -> bool {
    static COLUMN: OnceLock<HashSet<String>> = OnceLock::new();
    COLUMN
        .get_or_init(|| column("styles", "field"))
        .contains(row.name())
}

/// Whether the watch driver admits a prop row.
pub fn admits_prop(row: PropId) -> bool {
    static COLUMN: OnceLock<HashSet<String>> = OnceLock::new();
    COLUMN
        .get_or_init(|| column("props", "name"))
        .contains(row.name())
}

fn refusal(id: &str, message: String, span: Span) -> CompileError {
    CompileError {
        pass: "watch",
        id: id.into(),
        message,
        span,
        file: None,
        related: Box::new([]),
    }
}

/// A length the driver's style reader cannot resolve: `calc()` or `env()`,
/// which the kernel lays out but the drawn box does not take.
fn calculated(e: &Expr) -> bool {
    match e {
        Expr::Str(s, _) => s.contains("calc(") || s.contains("env("),
        Expr::Template(parts, _) => parts.iter().any(
            |p| matches!(p, TemplatePart::Text(s) if s.contains("calc(") || s.contains("env(")),
        ),
        Expr::Ternary(_, a, b, _) => calculated(a) || calculated(b),
        _ => false,
    }
}

fn attrs<'a>(tag: &str, attrs: impl IntoIterator<Item = &'a Attr>, errors: &mut Vec<CompileError>) {
    for a in attrs {
        let fail = |id, edit: &str| refusal(id, format!("`{}` on `{tag}`: {edit}", a.name), a.span);
        // A state part's row (`:disabled opacity`, LLP 1121 D8). The runner's states
        // fold into ordinary rows, checked as they are; a host state (`:active`,
        // `:hover`, `:focus-visible`) is paint the driver does not draw.
        if let Some((state, row)) = contract_syntax::state::state_of(&a.name) {
            if matches!(state, "disabled" | "checked") {
                let plain = Attr {
                    name: row.to_owned(),
                    ..a.clone()
                };
                self::attrs(tag, std::iter::once(&plain), errors);
            } else {
                errors.push(fail(
                    "watch-state",
                    "the watch draws no pressed, hovered or focus paint; remove this state from the watch entry",
                ));
            }
            continue;
        }
        if a.name == "hatch" {
            errors.push(fail(
                "watch-hatch",
                "the watch has no native hatch; remove it from the watch entry",
            ));
            continue;
        }
        match attr_valued(&a.name, &a.value) {
            Some(AttrTarget::Handler(event)) if !HANDLERS.contains(&event) => errors.push(fail(
                "watch-handler",
                "the watch delivers press, input and the platform's Back; remove this handler from the watch entry",
            )),
            Some(AttrTarget::DataTransfer) => errors.push(fail(
                "watch-prop",
                "the watch driver cannot offer a drag; remove it from the watch entry",
            )),
            Some(AttrTarget::Surface | AttrTarget::MediaMetadata) => errors.push(fail(
                "watch-surface",
                "the watch has no GPU surface or media player; remove it from the watch entry",
            )),
            Some(AttrTarget::Prop(p) | AttrTarget::InvertedBoolProp(p)) if !admits_prop(p) => {
                errors.push(fail("watch-prop", "the watch driver does not draw this prop; remove it from the watch entry"));
            }
            Some(AttrTarget::Styles(_) | AttrTarget::Shorthand | AttrTarget::Flex) => {
                if let Ok(rows) = contract_lower::style_values(&a.name, &a.value) {
                    if rows.iter().any(|(row, _)| !admits(*row)) {
                        errors.push(fail("watch-row", "the watch driver cannot draw this row; remove it from the watch entry"));
                    } else if rows.iter().any(|(row, value)| scrolls_across(*row, value)) {
                        errors.push(fail("watch-scroll-x", "the watch scrolls vertically only; write overflow-y, or overflow-x=\"hidden\""));
                    }
                }
                if calculated(&a.value) {
                    errors.push(fail("watch-calc", "the watch driver draws boxes at plain lengths; write points or a percentage, not calc() or env()"));
                }
                // The driver paints with the snapshot driver's leaves, so their
                // value limits are its own (one border for four sides, sRGB…).
                crate::snapshot::values::attribute(a, errors, true);
            }
            _ => {}
        }
    }
}

/// An image the driver cannot draw, in any branch: its leaf reads the bundle and
/// the app group, never the network. A source computed at run time is the runtime's.
fn remote_image(src: &Expr) -> bool {
    match src {
        Expr::Template(parts, _) => parts.iter().any(|p| match p {
            TemplatePart::Text(t) => t.contains("://"),
            TemplatePart::Expr(e) => remote_image(e),
        }),
        Expr::Str(..) => !crate::snapshot::local_image(src),
        Expr::Ternary(_, a, b, _)
        | Expr::Match {
            some: a, none: b, ..
        } => remote_image(a) || remote_image(b),
        Expr::Let { body, .. } => remote_image(body),
        _ => false,
    }
}

/// The rows a named style gives an element (`class=Name`, or `class=(cond ? A
///: B)`), checked as its own are: each alternative's, less the attributes the
/// element writes itself, which win in lowering (`contract/lower/src/class.rs`).
fn classes(file: &File, own: &[Attr], errors: &mut Vec<CompileError>) {
    for a in own.iter().filter(|a| a.name == "class") {
        let names = match &a.value {
            Expr::Ident(name, _) => vec![name],
            Expr::Ternary(_, yes, no, _) => match (&**yes, &**no) {
                (Expr::Ident(x, _), Expr::Ident(y, _)) => vec![x, y],
                _ => {
                    errors.push(refusal("watch-class", "choose named styles with `class=(condition ? A : B)`, so the bake can check each".into(), a.span));
                    continue;
                }
            },
            _ => {
                errors.push(refusal(
                    "watch-class",
                    "write a style name or `class=(condition ? A : B)`, so the bake can check each"
                        .into(),
                    a.span,
                ));
                continue;
            }
        };
        for name in names {
            for style in file.styles.iter().filter(|s| &s.name == name) {
                let rows = style
                    .attrs
                    .iter()
                    .filter(|r| !own.iter().any(|o| o.name == r.name));
                attrs(&format!("style {name}"), rows, errors);
            }
        }
    }
}

/// Every refusal in a watch entry's file, each with the edit that admits it.
pub fn check(file: &File) -> Result<(), Vec<CompileError>> {
    contract_lower::check_collection_port(file).map_err(CompileError::from)?;
    let mut errors = Vec::new();
    // The driver stacks one tab's routes (LLP 1126.002 §4: tabs are stage 4's).
    if let Some(routes) = &file.routes {
        if routes.rows.iter().filter(|r| r.tab).count() > 1 {
            errors.push(refusal(
                "watch-tabs",
                "the watch shows one tab's routes; declare one `tab` in the watch entry's routes"
                    .into(),
                routes.span,
            ));
        }
    }
    for c in &file.components {
        Node::walk(&c.view).for_each(|n| {
            if let Node::Element {
                tag,
                attrs: a,
                positional,
                span,
                ..
            } = n
            {
                if tag == "image" {
                    let src = a
                        .iter()
                        .find(|a| a.name == "src")
                        .map(|a| &a.value)
                        .or(positional.first());
                    if let Some(src) = src.filter(|src| remote_image(src)) {
                        errors.push(refusal(
                            "watch-image",
                            "the watch draws an image from the app: an `app:/` path, a bundle-relative path, or a `symbol:` source".into(),
                            src.span(),
                        ));
                    }
                }
                if !TAGS.contains(&tag.as_str()) {
                    errors.push(refusal(
                        "watch-tag",
                        format!("`{tag}` has no watch drawing; replace it with boxes, text, an image, a button, a field or a scroller"),
                        *span,
                    ));
                }
                attrs(tag, a, &mut errors);
                classes(file, a, &mut errors);
            }
        });
    }
    // A style several elements apply is refused once.
    let mut seen = HashSet::new();
    errors.retain(|e| seen.insert((e.id.clone(), e.span, e.message.clone())));
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Compile an app's watch entry (LLP 1126.002 D4): its own file, whose first
/// component is the root, refused by the watch's admission (D9) and then
/// compiled as a whole live plan with the main plan's checks, as a terminal
/// entry is its own file (LLP 1101 D2).
pub fn compile_watch(
    app: &Path,
    entry: &crate::manifest::WatchEntry,
) -> Result<Plan, Vec<CompileError>> {
    compile_watch_with_sites(app, entry, contract_lower::CaptureSites::None).map(|(plan, _)| plan)
}

pub(crate) fn compile_watch_with_sites(
    app: &Path,
    entry: &crate::manifest::WatchEntry,
    capture: contract_lower::CaptureSites,
) -> Result<(Plan, Option<crate::SourceMap>), Vec<CompileError>> {
    let path = app.join(&entry.source);
    let src = crate::read_source(&path).map_err(|e| vec![e])?;
    // The app directory's manifest and packages, wherever the source sits.
    let root = crate::app_root(&app.join("app.json"))?;
    let (file, sources) = crate::sources::load(&path, &src, &root)?;
    compile_loaded_watch(app, entry, capture, file, sources)
}

pub(crate) fn compile_loaded_watch(
    app: &Path,
    entry: &crate::manifest::WatchEntry,
    capture: contract_lower::CaptureSites,
    file: File,
    sources: crate::sources::Sources,
) -> Result<(Plan, Option<crate::SourceMap>), Vec<CompileError>> {
    let path = app.join(&entry.source);
    check(&file).map_err(|all| {
        all.into_iter()
            .map(|e| sources.resolve(e))
            .collect::<Vec<_>>()
    })?;
    if file.components.first().map(|c| c.name.as_str()) != Some(entry.component.as_str()) {
        return Err(vec![CompileError {
            pass: "watch",
            id: "watch-component".to_owned(),
            message: format!(
                "app.json's watch.component is `{}`, which is not the first component of {}; make it the first, or name the first",
                entry.component, entry.source
            ),
            span: Span::default(),
            file: Some(path.clone().into_boxed_path()),
            related: Box::default(),
        }]);
    }
    // The app's own plan's profile: the watch runs the same runner and kernel.
    // Its manifest and package selection are the app directory's, wherever
    // the watch source sits below it.
    crate::compile_loaded(
        &path,
        &crate::app_root(&app.join("app.json"))?,
        file,
        sources,
        capture,
        true,
        contract_lower::Profile::Web,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(src: &str) -> Vec<String> {
        let file = contract_syntax::parse(src).expect("parses");
        check(&file)
            .err()
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.id)
            .collect()
    }

    #[test]
    fn caltrains_watch_entry_is_admitted() {
        let src = include_str!("../../../apps/caltrain/watch.contract");
        assert_eq!(ids(src), Vec::<String>::new());
    }

    #[test]
    fn what_the_driver_cannot_draw_or_deliver_is_refused() {
        let ok = "component A\n  action go\n    nothing()\n  view\n    scroll width=\"100%\" height=\"100%\"\n      button press=go padding=8 border-radius=10\n        text \"Go\"\n";
        assert_eq!(ids(ok), Vec::<String>::new());
        let bad = "component A\n  action go\n    nothing()\n  view\n    column width=\"calc(100% - 8px)\" hover=go\n      canvas width=10\n      text \"hi\" box-shadow=\"0 1px #000\"\n";
        assert_eq!(
            ids(bad),
            ["watch-calc", "watch-handler", "watch-tag", "watch-row"]
        );
        let scrolled = "component A\n  action go\n    nothing()\n  view\n    column scroll=go overflow-x=\"scroll\"\n      text \"hi\"\n";
        assert_eq!(ids(scrolled), ["watch-handler", "watch-scroll-x"]);
        let clipped = "component A\n  view\n    column overflow=\"hidden\" data-privacy=\"private\"\n      link href=\"/stations\"\n        text \"Stations\"\n";
        assert_eq!(ids(clipped), Vec::<String>::new());
        let tabs = "routes nav\n  tab home \"/\"\n  tab more \"/more\"\ncomponent A\n  view\n    text \"hi\"\n";
        assert_eq!(ids(tabs), ["watch-tabs"]);
    }

    /// A named style is checked as an element's own rows are, and the leaves'
    /// paint limits are the watch's: one border for four sides, a local image.
    /// A computed value is the runtime's.
    #[test]
    fn named_styles_and_the_leaves_paint_limits_are_the_watchs() {
        let classed = "style Card\n  box-shadow=\"0 1px #000\"\nstyle Wide\n  overflow-x=\"scroll\"\ncomponent A\n  state on = false\n  view\n    column class=Card\n      column class=(on ? Wide : Card)\n        text \"hi\"\n";
        assert_eq!(ids(classed), ["watch-row", "watch-scroll-x"]);
        let painted = "component A\n  view\n    column border-left=\"4px solid red\"\n      image \"https://example.com/a.png\" width=10 height=10\n      image \"assets/a.png\" width=10 height=10\n";
        assert_eq!(ids(painted), ["snapshot-border", "watch-image"]);
        let computed = "component A\n  state tint = \"#ff0000\"\n  state src = \"assets/a.png\"\n  view\n    column color=tint background-color=\"accent.fill\" overflow-y=\"auto\"\n      image src width=10 height=10\n";
        assert_eq!(ids(computed), Vec::<String>::new());
        // The element's own row wins over its style's, as lowering has it; a
        // style's state block is a host state the watch does not paint.
        let overridden = "style Shared\n  overflow-x=\"auto\"\nstyle Pressy\n  :active\n    background-color=\"red\"\n  :disabled\n    opacity=0.4\ncomponent A\n  view\n    column class=Shared overflow-x=\"hidden\"\n      column class=Pressy\n        text \"hi\"\n      column class=Pressy\n        text \"again\"\n";
        assert_eq!(ids(overridden), ["watch-state"]);
        let disabled = "style Off\n  :disabled\n    box-shadow=\"0 1px #000\"\ncomponent A\n  view\n    column class=Off\n      text \"hi\"\n";
        assert_eq!(ids(disabled), ["watch-row"]);
        let branched = "component A\n  state id = \"a\"\n  state on = false\n  view\n    image (on ? `https://example.com/${id}.png` : \"assets/b.png\") width=10 height=10\n";
        assert_eq!(ids(branched), ["watch-image"]);
        let tokened = "component A\n  view\n    column border=\"1px solid accent.fill\" background-image=\"linear-gradient(accent.fill, white)\"\n      column background-image=\"conic-gradient(accent.fill, white)\"\n        text \"hi\"\n";
        assert_eq!(ids(tokened), ["snapshot-gradient"]);
    }

    /// An app directory holding `files`, removed on drop.
    struct App(std::path::PathBuf);
    impl App {
        fn new(files: &[(&str, &str)]) -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("exact-watch-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("app.json"),
                r#"{"name":"W","app":{"id":"dev.exact.w","name":"W"}}"#,
            )
            .unwrap();
            for (name, src) in files {
                std::fs::write(dir.join(name), src).unwrap();
            }
            Self(dir)
        }
        fn compile(&self, component: &str) -> Vec<String> {
            self.compile_at("watch.contract", component)
                .err()
                .unwrap_or_default()
                .into_iter()
                .map(|e| e.id)
                .collect()
        }
        fn compile_at(&self, source: &str, component: &str) -> Result<Plan, Vec<CompileError>> {
            let entry = crate::manifest::WatchEntry {
                source: source.into(),
                component: component.into(),
            };
            crate::compile_watch(&self.0, &entry)
        }
    }
    impl Drop for App {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_named_component_must_be_the_files_first() {
        let app = App::new(&[(
            "watch.contract",
            "component Root\n  view\n    text \"hi\"\n",
        )]);
        assert_eq!(app.compile("Root"), Vec::<String>::new());
        assert_eq!(app.compile("Other"), ["watch-component"]);
    }

    /// A source below the app directory compiles against the app's manifest,
    /// files and packages, never its own directory's.
    #[test]
    fn a_watch_source_below_the_app_reads_the_apps_manifest_and_packages() {
        let app = App::new(&[]);
        let package = app.0.join("node_modules/@fixture/dial");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::create_dir_all(app.0.join("sub")).unwrap();
        let files = [
            (
                "app.json",
                r#"{"name":"W","app":{"id":"dev.exact.w","name":"W"},"packages":["@fixture/dial"]}"#,
            ),
            ("package.json", r#"{"dependencies":{"@fixture/dial":"1.0.0"}}"#),
            (
                "node_modules/@fixture/dial/package.json",
                r#"{"name":"@fixture/dial","version":"1.0.0","exports":"./exact.json"}"#,
            ),
            (
                "node_modules/@fixture/dial/exact.json",
                r#"{"kind":"interface","name":"@fixture/dial","names":[{"send":"calibrate","answers":null}]}"#,
            ),
            (
                "card.contract",
                "component Card\n  view\n    text \"Card\"\n",
            ),
            (
                "sub/watch.contract",
                "use calibrate from \"@fixture/dial\"\nuse Card from \"../card.contract\"\ncomponent Root\n  action adjust\n    calibrate()\n  view\n    column\n      Card()\n      button \"Calibrate\" press=adjust\n",
            ),
        ];
        for (name, text) in files {
            std::fs::write(app.0.join(name), text).unwrap();
        }
        let plan = app.compile_at("sub/watch.contract", "Root").unwrap();
        assert_eq!(plan.app_id, "dev.exact.w");
        assert!(plan
            .modules
            .iter()
            .any(|row| plan.str(row.package) == "@fixture/dial"));
    }

    #[test]
    fn a_used_files_components_are_admitted_too() {
        let app = App::new(&[
            (
                "watch.contract",
                "use Card from \"./card.contract\"\ncomponent Root\n  view\n    Card()\n",
            ),
            (
                "card.contract",
                "component Card\n  view\n    canvas width=10\n",
            ),
        ]);
        assert_eq!(app.compile("Root"), ["watch-tag"]);
    }
}
