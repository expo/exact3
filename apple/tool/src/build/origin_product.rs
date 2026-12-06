//! A qualified origin product links a session archive of its own.

use super::*;

pub(super) const RESOURCE: &str = "origin.plan";
const ARCHIVE: &str = "exact_apple_origin";
const PACKAGE: &str = "exact-apple-origin";
pub(super) const START: &str = "_exact_apple_origin_start";

/// Link the Notebook origin product for SDK qualification and size recording.
#[doc(hidden)]
pub fn build(options: Options) -> Result<Product> {
    if options.reference || options.development {
        return Err("origin qualification requires a release host".into());
    }
    link_notebook(options, BuildAction::LinkOrigin)
}

#[derive(Clone, Copy)]
pub(super) struct Probe<'a> {
    pub name: &'a str,
    pub source: &'a Path,
}

/// Build simulator-only instrumentation with the release flags and a separate bundle identity.
#[doc(hidden)]
pub fn build_probe(name: &str, source: &Path) -> Result<Product> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(
            "choose a nonempty probe name with lowercase letters, digits or hyphens".into(),
        );
    }
    link_notebook(
        Options {
            simulator: true,
            development: false,
            reference: false,
        },
        BuildAction::LinkOriginProbe(Probe { name, source }),
    )
}

fn link_notebook(options: Options, action: BuildAction<'_>) -> Result<Product> {
    let source = root().join("apps/notebook/app.contract");
    app_product_at(
        options,
        ("notebook", &source),
        true,
        false,
        None,
        action,
        None,
    )
}

pub(super) fn archive(
    out: &Path,
    target: &str,
    catalogue: &str,
    piece: &str,
    probe: bool,
) -> Result<PathBuf> {
    let (cargo, args) = command(out, target, (catalogue, piece), probe)?;
    let messages = catalogue::run_recipe_command(&root(), cargo, "cargo", &args)?;
    core_product::artifact_archive(&messages, ARCHIVE)
        .ok_or_else(|| "Cargo reported no origin archive".into())
}

pub(super) fn command(
    out: &Path,
    target: &str,
    (catalogue, piece): (&str, &str),
    probe: bool,
) -> Result<(std::process::Command, Vec<String>)> {
    if (catalogue, piece) != ("rust", "shown") {
        return Err(format!(
            "origin qualification needs the shown Rust archive, but this plan selects {catalogue}/{piece}"
        )
        .into());
    }
    let directory = if let Some(target) = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET") {
        PathBuf::from(target).join(if probe {
            "rust-origin-probes"
        } else {
            "rust-origin"
        })
    } else if probe {
        product_directory("simulator-notebook-origin-probes").join("rust-origin")
    } else {
        out.join("rust-origin")
    };
    let directory = directory
        .to_str()
        .ok_or("the origin output path is not UTF-8")?;
    let mut args = rust_archive_in(target, directory, PACKAGE);
    if probe {
        args.extend(strings(&["--features", "startup-probe"]));
    }
    args.push("--message-format=json-render-diagnostics".into());
    Ok((
        catalogue::device_cargo(&root(), Path::new(directory), &mut args)?,
        args,
    ))
}

pub(super) fn link(args: &mut Vec<String>, bundle: &Path, origin: &origin::Origin) -> Result<()> {
    args.extend(strings(&["-Xlinker", "-u", "-Xlinker", START]));
    fs::write(bundle.join(RESOURCE), &origin.envelope).map_err(|error| error.to_string().into())
}

pub(super) fn identifiers(header: &mut String, swift: &mut String) {
    *header += "ExactIdentifierCursor *exact_origin_view_identifiers(void *, ExactIdentifierCursor *, void *, ExactIdentifierReceive);\n";
    *swift += "let exact_session_identifiers = exact_origin_view_identifiers\n";
}

pub(super) fn startup(
    header: &mut String,
    swift: &mut String,
    sources: &mut Vec<PathBuf>,
    simulator: bool,
    probe: Option<Probe<'_>>,
) {
    *header += "#include \"Origin.h\"\n";
    *swift += r#"@inline(__always) func appSceneDelegate(_: SceneDelegate.Type) -> AnyClass { OriginStartup.self }
@inline(__always) func defersAppSession(_: SessionView.Type) -> Bool { true }
func createAppSession(_ b: UnsafePointer<UInt8>?, _ n: Int, _ id: UInt64, _ w: Float, _ h: Float, _ font: Float, _ openAtCreation: Bool = true) -> UnsafeMutableRawPointer? { preconditionFailure("mount a certified origin session") }
"#;
    for name in [
        "open",
        "resize",
        "run",
        "take",
        "free",
        "error",
        "acknowledge",
        "refuse",
        "scrolled",
        "press",
        "text",
    ] {
        use std::fmt::Write;
        let _ = writeln!(swift, "let exact_session_{name} = exact_origin_view_{name}");
    }
    if simulator {
        *header += "#include \"Clock.h\"\n";
        sources.push(root().join("apple/tool/tests/origin/Observe.swift"));
    } else {
        *swift += "@inline(__always) func originStartupWitness(_ startup: OriginStartup, _ event: String) {}\n";
    }
    if let Some(probe) = probe {
        *header += include_str!("../../tests/origin/Probe.h");
        sources.push(probe.source.to_owned());
    } else {
        sources.push(root().join("apple/swift/OriginStartup.swift"));
        if simulator {
            *swift += "@inline(__always) func originProbeControl(_ startup: OriginStartup, _ control: OriginProbeControl) {}\n";
            *swift += "@inline(__always) func originProbeDraft(_ app: SessionView, _ draft: UITextField) {}\n";
            *swift +=
                "@inline(__always) func originProbeTouch(_ app: SessionView, _ name: String) {}\n";
            *swift += "@inline(__always) func originProbeBackground(_ app: SessionView) {}\n";
        }
        *swift += "@inline(__always) func originProbeReading(_ startup: OriginStartup) -> [String: Any] { [:] }\n@inline(__always) func originProbeTeardown(_ startup: OriginStartup, _ write: @escaping () -> Void) {}\n";
    }
}
