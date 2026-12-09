//! The signed product and the decisions returned by its build.
use super::*;
use exact_session_host::{BuildInput, BuildRecord};

pub(super) fn add_launch_sources(
    sources: &mut Vec<PathBuf>,
    out: &Path,
    options: Options,
    launch_marks: bool,
    audit_launch: Option<&Path>,
) -> Result<()> {
    if options.reference {
        let hooks = swift_hooks::launch_hooks(false, false, false, false, options.simulator);
        fs::write(out.join("Links.swift"), hooks).map_err(|e| e.to_string())?;
        sources.push(out.join("Links.swift"));
    }
    if launch_marks {
        sources.push(root().join("apple/development/LaunchObservation.swift"));
    }
    if let Some(audit) = audit_launch {
        if !options.simulator || !launch_marks {
            return Err(
                "a launch audit requires a simulator development app with transport".into(),
            );
        }
        sources.push(audit.to_path_buf());
    }
    Ok(())
}

#[doc(hidden)]
pub fn build_app_with_launch_audit(
    options: Options,
    app: &str,
    source: &Path,
    audit: &Path,
) -> Result<Product> {
    app_product_at(
        options,
        (app, source),
        true,
        false,
        None,
        BuildAction::LinkWithLaunchAudit(audit),
        None,
    )
}

#[derive(Serialize)]
#[serde(transparent)]
pub struct Publication {
    product: Product,
    #[serde(skip)]
    build: BuildRecord,
    #[serde(skip)]
    data_app: PathBuf,
    #[serde(skip)]
    _output: fs::File,
    #[serde(skip)]
    manifest: contract::Manifest,
}

pub(super) struct Output<'a> {
    pub(super) path: &'a Path,
    lock: fs::File,
}

impl<'a> Output<'a> {
    pub(super) fn claim(path: &'a Path) -> Result<Self> {
        fs::create_dir_all(path).map_err(|e| e.to_string())?;
        let lock = fs::File::open(path).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| {
            format!("resident output {} is unavailable: {e}; wait for its owning session or use another output directory", path.display())
        })?;
        Ok(Self { path, lock })
    }
}

impl std::ops::Deref for Publication {
    type Target = Product;

    fn deref(&self) -> &Product {
        &self.product
    }
}

impl Publication {
    pub(super) fn new(
        product: Product,
        build: BuildRecord,
        output: Output<'_>,
        data_app: &Path,
        manifest: contract::Manifest,
    ) -> Self {
        Self {
            product,
            build,
            data_app: data_app.to_path_buf(),
            _output: output.lock,
            manifest,
        }
    }

    pub fn build(&self) -> &BuildRecord {
        &self.build
    }

    pub fn manifest(&self) -> &contract::Manifest {
        &self.manifest
    }

    pub fn replace(
        &self,
        session: &str,
        out: &Path,
        source: &Path,
        input: Option<BuildInput>,
    ) -> Result<Self> {
        prebuilt::stamp_with(
            session,
            || Output::claim(out),
            source,
            &self.data_app,
            |_| Ok(()),
            Some(self),
            input,
        )
    }
}

/// Whether `plan` uses multi-window routing (`route_windows`, `openWindow`, `link window=`,
/// or `target="_blank"`), gating `UIApplicationSupportsMultipleScenes` (`LLP 1212.003` D2, `P9`).
pub(super) fn supports_multiple_scenes(plan: &exact_plan::Plan) -> bool {
    if !plan.route_windows.is_empty() {
        return true;
    }
    if plan.router.is_some()
        && (0..plan.strings.len()).any(|i| plan.str(exact_plan::StrId(i as u32)) == "openWindow")
    {
        return true;
    }
    let target_prop = exact_schema::PropId::Target as u16;
    plan.bindings
        .iter()
        .any(|b| b.kind == exact_plan::BindingKind::Prop && b.id == target_prop)
}

#[cfg(test)]
pub(super) fn plist(identifier: &str, images: bool) -> String {
    plist_for_world(identifier, images, false)
}
#[cfg(test)]
pub(super) fn plist_for_world(identifier: &str, images: bool, high_refresh: bool) -> String {
    plist_with_network(
        identifier,
        "Hello",
        images,
        false,
        false,
        None,
        None,
        high_refresh,
        false,
    )
}
pub(super) fn plist_for_app(
    identifier: &str,
    images: bool,
    high_refresh: bool,
    multiple_scenes: bool,
) -> String {
    plist_with_network(
        identifier,
        "Hello",
        images,
        false,
        false,
        None,
        None,
        high_refresh,
        multiple_scenes,
    )
}
/// Derive a per-app RFC-3986 URL scheme from its bundle identifier so multiple
/// installed `exact3` iOS apps do not collide on the global `exact3://` scheme
/// when opened by external launchers.
pub(super) fn app_url_scheme(identifier: &str) -> String {
    let stripped = identifier
        .strip_prefix("org.exact.skeleton.")
        .or_else(|| identifier.strip_prefix("org.exact3."))
        .or_else(|| identifier.strip_prefix("org.exact."))
        .unwrap_or(identifier);
    let mut scheme = String::from("exact3-");
    let mut last_dash = true;
    for b in stripped.bytes() {
        if b.is_ascii_alphanumeric() {
            scheme.push(b.to_ascii_lowercase() as char);
            last_dash = false;
        } else if !last_dash {
            scheme.push('-');
            last_dash = true;
        }
    }
    while scheme.ends_with('-') {
        scheme.pop();
    }
    if scheme == "exact3" {
        "exact3-app".to_owned()
    } else {
        scheme
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plist_with_network(
    identifier: &str,
    name: &str,
    images: bool,
    identifiers: bool,
    field_submit: bool,
    dialog_features: Option<(bool, bool, bool)>,
    authored_inert: Option<bool>,
    high_refresh: bool,
    multiple_scenes: bool,
) -> String {
    let network = if images {
        "<key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>"
    } else {
        ""
    };
    let identifiers = if identifiers {
        "<key>ExactTestIdentifiers</key><true/>"
    } else {
        ""
    };
    let submit = if field_submit {
        format!("<key>{FIELD_SUBMIT_KEY}</key><true/>")
    } else {
        String::new()
    };
    let dialogs = dialog_features.map_or_else(String::new, |(commands, guards, invokers)| {
        let flags = u8::from(commands) | (u8::from(guards) << 1) | (u8::from(invokers) << 2);
        format!("<key>ExactDialogFeatures</key><integer>{flags}</integer>")
    });
    let inert = match authored_inert {
        Some(true) => "<key>ExactAuthoredInert</key><true/>",
        Some(false) => "<key>ExactAuthoredInert</key><false/>",
        None => "",
    };
    let refresh = if high_refresh {
        "<key>CADisableMinimumFrameDurationOnPhone</key><true/>"
    } else {
        ""
    };
    let name = name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let multiple_scenes = if multiple_scenes {
        "<true/>"
    } else {
        "<false/>"
    };
    let app_scheme = app_url_scheme(identifier);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{identifier}</string>
<key>CFBundleExecutable</key><string>Hello</string>
<key>CFBundleName</key><string>{name}</string><key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1.0</string>
<key>MinimumOSVersion</key><string>16.0</string><key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
<key>UILaunchScreen</key><dict/><key>UIStatusBarHidden</key><true/><key>UIViewControllerBasedStatusBarAppearance</key><false/>
<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLSchemes</key><array><string>{app_scheme}</string><string>exact3</string></array></dict></array>
<key>UIApplicationSceneManifest</key><dict><key>UIApplicationSupportsMultipleScenes</key>{multiple_scenes}
<key>UISceneConfigurations</key><dict><key>UIWindowSceneSessionRoleApplication</key><array><dict>
<key>UISceneConfigurationName</key><string>Exact</string><key>UISceneClassName</key><string>UIWindowScene</string>
<key>UISceneDelegateClassName</key><string>ExactHello.SceneDelegate</string></dict></array></dict></dict>
{network}{identifiers}{submit}{dialogs}{inert}{refresh}</dict></plist>
"#
    )
}

pub(super) fn worlds(
    manifest: &serde_json::Value,
) -> Result<std::collections::BTreeMap<String, String>> {
    let mut out = std::collections::BTreeMap::new();
    let Some(raw) = manifest.get("worlds") else {
        return Ok(out);
    };
    let map = raw
        .as_object()
        .ok_or("worlds must be an object mapping canvas surface names to world package names")?;
    for (surface, pkg) in map {
        if surface.trim().is_empty() {
            return Err("worlds surface name must not be empty".into());
        }
        let crate_name = pkg
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("worlds.{surface} must be a non-empty world package name"))?;
        out.insert(surface.clone(), crate_name.to_string());
    }
    Ok(out)
}

pub(super) fn launch_link(manifest: &serde_json::Value) -> Result<bool> {
    let Some(apple) = manifest.get("apple") else {
        return Ok(true);
    };
    let apple = apple
        .as_object()
        .ok_or("apple must be an object; use {\"launchLink\": false} to opt out")?;
    apple.get("launchLink").map_or(Ok(true), |value| {
        value
            .as_bool()
            .ok_or_else(|| "apple.launchLink must be true or false; use false to opt out".into())
    })
}

pub fn outcome(product: &Product) -> Result<Outcome> {
    let mut outcome = Outcome::new(
        serde_json::to_value(product).unwrap(),
        "The Apple bundle is linked.",
    );
    for path in [
        product.executable.clone(),
        product.bundle.join("Info.plist"),
        product.bundle.parent().unwrap().join("link.map"),
    ] {
        outcome.artifacts.push(artifact(&path)?);
    }
    let plan = product.bundle.join("hello.plan");
    if plan.exists() {
        outcome.artifacts.push(artifact(&plan)?);
    }
    Ok(outcome)
}

pub(super) fn record_product(
    out: &Path,
    bundle: PathBuf,
    executable: PathBuf,
    identifier: String,
) -> Result<Product> {
    let executable_bytes = fs::metadata(&executable).map_err(|e| e.to_string())?.len();
    let ledger = ledger::of_bundle(&out.join("link.map"), &bundle, &executable)?;
    let bundle_bytes = directory_bytes(&bundle)?;
    if ledger.values().sum::<u64>() != bundle_bytes {
        return Err(Failure::Internal(format!(
            "the ledger attributes {} of the bundle's {bundle_bytes} bytes",
            ledger.values().sum::<u64>()
        )));
    }
    let product = Product {
        bundle_bytes,
        bundle,
        executable,
        identifier,
        executable_bytes,
        ledger,
    };
    fs::write(
        out.join("product.json"),
        serde_json::to_vec_pretty(&product).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    Ok(product)
}

pub(super) fn directory_bytes(path: &Path) -> Result<u64> {
    let mut bytes = 0;
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        bytes += if entry.path().is_dir() {
            directory_bytes(&entry.path())?
        } else {
            entry.metadata().map_err(|e| e.to_string())?.len()
        };
    }
    Ok(bytes)
}

pub(super) struct MarkerExpectations<'a> {
    pub flavor: &'a str,
    pub platform: &'a str,
    pub development: bool,
    pub reference: bool,
    pub resident: bool,
    pub launch_marks: bool,
    pub notes_checks: bool,
    pub observed: bool,
    pub own_observed: bool,
    pub admits_canvas: bool,
    pub sites_symbol: &'a str,
}

pub(super) fn verify_executable_markers(
    symbols: &str,
    binary: &[u8],
    expect: MarkerExpectations<'_>,
) -> Result<()> {
    let holds = |text: &str| binary.windows(text.len()).any(|w| w == text.as_bytes());
    let sites_linked = if expect.development {
        symbols.contains(expect.sites_symbol)
    } else {
        symbols
            .lines()
            .any(|line| line.ends_with("_development_sites"))
    };
    let markers = [
        (
            "exact_host_create",
            symbols.contains("exact_host_create"),
            expect.resident,
        ),
        (
            "--open-own-url",
            holds("--open-own-url"),
            expect.development,
        ),
        ("ownURL", holds("ownURL"), expect.development),
        (
            "org.exact.launch",
            holds("org.exact.launch"),
            expect.launch_marks,
        ),
        (
            expect.sites_symbol,
            sites_linked,
            expect.development && !expect.reference,
        ),
        (
            "accessibility automation entry unavailable",
            holds("accessibility automation entry unavailable"),
            expect.notes_checks,
        ),
        (
            "revisionWork",
            !expect.reference && symbols.contains("revisionWork"),
            expect.development && !expect.reference,
        ),
        (
            "sceneDidBecomeActive",
            symbols.contains("sceneDidBecomeActive"),
            expect.development,
        ),
        (
            "org.exact.skeleton",
            holds("org.exact.skeleton"),
            expect.observed,
        ),
        (
            "exact-launch-mark",
            holds("exact-launch-mark"),
            expect.own_observed,
        ),
        (
            "exact_snapshot_admits_canvas",
            symbols.contains("exact_snapshot_admits_canvas"),
            expect.admits_canvas,
        ),
    ];
    check_executable_markers(expect.flavor, expect.platform, &markers)
}

pub(super) fn check_executable_markers(
    flavor: &str,
    platform: &str,
    markers: &[(&str, bool, bool)],
) -> Result<()> {
    if let Some((marker, found, _)) = markers.iter().find(|(_, found, want)| found != want) {
        let message = if *found {
            format!(
                "the {flavor} {platform} executable holds {marker:?}; compile the self-open under DEVELOPMENT and the event log under OBSERVATION, and link the launch mark's report into the observed pair only"
            )
        } else {
            format!(
                "the {flavor} {platform} executable lacks {marker:?}, so its absence elsewhere proves nothing; name a marker the instrument links"
            )
        };
        return Err(Failure::finding(
            message,
            &[
                "cargo",
                "run",
                "-p",
                "exact-apple-tool",
                "--",
                "build",
                platform,
            ],
        ));
    }
    Ok(())
}

/// Strip the linked executable, write `Info.plist`, ad-hoc sign simulator bundles, and record the product.
pub(super) fn finalize_bundle(
    out: &Path,
    bundle: PathBuf,
    executable: PathBuf,
    identifier: String,
    plist: &str,
    simulator: bool,
) -> Result<Product> {
    crate::run("xcrun", &["strip".into(), executable.display().to_string()])?;
    fs::write(bundle.join("Info.plist"), plist).map_err(|e| e.to_string())?;
    if simulator {
        crate::run(
            "/usr/bin/codesign",
            &[
                "--force".into(),
                "--sign".into(),
                "-".into(),
                bundle.display().to_string(),
            ],
        )?;
    }
    record_product(out, bundle, executable, identifier)
}
