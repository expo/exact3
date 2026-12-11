//! A product on the incremental core (LLP 1190 C8): the links generated for its plan and
//! the Apple session's archive built for them, in place of a catalogue archive. The
//! current engine stays every product's default; this is a second, explicit build.
use super::*;

const FIX: [&str; 7] = [
    "cargo",
    "run",
    "-p",
    "exact-apple-tool",
    "--",
    "build",
    "device",
];

/// A product with a session archive of its own: Hello on the incremental core, the same
/// build with the current engine in the core's place, or the stampable `dev-device` host
/// linked against `exact_core_link::dynamic(StyleColumn::Web)` (LLP 1242 D2.2).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Own {
    Core,
    Seed,
    Tier2,
    DynamicCore,
}

impl Own {
    /// What names the product apart from the default one: its directory and identifier,
    /// and the build option that asks for it.
    fn suffix(self, observed: bool) -> &'static str {
        match (self, observed) {
            (Self::Core, false) => "-core",
            (Self::Seed, false) => "-core-seed",
            (Self::Tier2, false) => "-tier2",
            (Self::DynamicCore, _) => "-dev-device",
            (Self::Core, true) => "-core-observed",
            (Self::Seed, true) => "-core-seed-observed",
            (Self::Tier2, true) => "-tier2-observed",
        }
    }
}

/// What a build holds of a product with a session archive of its own: which of the pair
/// it is, if either, whether it reports the host's launch mark on a device, and the core
/// links generated for its plan.
pub(super) struct Selected {
    own: Option<Own>,
    observed: bool,
    stress_lab: bool,
    images: bool,
    worlds: bool,
    gestures: bool,
    ibex_carrier: bool,
    links: Option<String>,
}

fn product_for(
    options: Options,
    app: &str,
    source: &Path,
    own: Own,
    observed: bool,
) -> Result<Product> {
    // The reference app links no engine: a build of it under this product's name would
    // be measured as a product it is not.
    if options.reference {
        let named = &own.suffix(false)[1..];
        return Err(Failure::usage(
            exact_diag::ids::CLI_UNEXPECTED_ARGUMENT,
            format!(
                "reference builds the engine-free reference app, which has no engine for {named} to choose; name reference or {named}, not both"
            ),
        ));
    }
    let action = if observed {
        BuildAction::LinkObserved(own)
    } else {
        BuildAction::LinkOwn(own)
    };
    app_product_at(options, (app, source), true, false, None, action, None)
}

fn hello(options: Options, own: Own, observed: bool) -> Result<Product> {
    let source = root().join("apps/hello/app.contract");
    product_for(options, "hello", &source, own, observed)
}

/// Build hello on the incremental core (LLP 1190 C8): a second, explicit build beside the
/// default one on the current engine, under its own product name and identifier.
pub fn build_core(options: Options) -> Result<Product> {
    hello(options, Own::Core, false)
}

/// The core product's build with the current engine in the core's place: the pair its
/// bytes and launch are read against, and the link the forbidden-object gate must refuse.
#[doc(hidden)]
pub fn build_core_seed(options: Options) -> Result<Product> {
    hello(options, Own::Seed, false)
}

/// Build the Tier-2 inline text vertical slice (`apps/tier2-text/app.contract`, `LLP 1186.003` D4):
/// `exact-text` + session-local `CoreTextShaper` + `CTFontDrawGlyphs` rendering.
pub fn build_tier2(options: Options) -> Result<Product> {
    let source = root().join("apps/tier2-text/app.contract");
    product_for(options, "tier2-text", &source, Own::Tier2, false)
}

/// Build any app whose plan the incremental core admits whole, on the core.
pub fn build_app_core(options: Options, app: &str) -> Result<Product> {
    let source = root().join(format!("apps/{app}/app.contract"));
    build_app_core_from(options, app, &source)
}

/// Build any app source whose plan the incremental core admits whole, on the core.
pub fn build_app_core_from(options: Options, app: &str, source: &Path) -> Result<Product> {
    product_for(options, app, source, Own::Core, false)
}

/// The paired build of any app on the current engine using the core product's own recipe.
#[doc(hidden)]
pub fn build_app_core_seed(options: Options, app: &str) -> Result<Product> {
    let source = root().join(format!("apps/{app}/app.contract"));
    product_for(options, app, &source, Own::Seed, false)
}

/// Build the stampable unsigned physical-device development host (`dev-device`,
/// `PLATFORM_IOS = 2`) on `engine/core` with `StyleColumn::Web`, live clock, and
/// unconditional `URLSession` transport, compiled without `-D RESIDENT` (LLP 1242 D2.2).
pub fn build_dev_device() -> Result<Product> {
    hello(
        Options {
            simulator: false,
            development: true,
            reference: false,
        },
        Own::DynamicCore,
        false,
    )
}

/// The pair linked again for a device with the host's launch mark compiled in, the core
/// first: release products under identifiers of their own, unsigned. The shipping pair
/// links none of it.
pub fn build_observed_pair() -> Result<[Product; 2]> {
    let device = Options {
        simulator: false,
        development: false,
        reference: false,
    };
    Ok([
        hello(device, Own::Core, true)?,
        hello(device, Own::Seed, true)?,
    ])
}

impl Selected {
    pub(super) fn of(action: &BuildAction<'_>) -> Self {
        let (own, observed) = match action {
            BuildAction::LinkOwn(own) => (Some(*own), false),
            BuildAction::LinkObserved(own) => (Some(*own), true),
            _ => (None, false),
        };
        Self {
            own,
            observed,
            stress_lab: own == Some(Own::Tier2),
            images: false,
            worlds: false,
            gestures: false,
            ibex_carrier: false,
            links: None,
        }
    }

    /// Whether the product builds on the incremental core.
    pub(super) fn is_core(&self) -> bool {
        matches!(self.own, Some(Own::Core | Own::Tier2))
    }

    /// Whether the product selects the Tier-2 inline text stack (`LLP 1186.003` D4).
    pub(super) fn is_tier2(&self) -> bool {
        self.own == Some(Own::Tier2)
    }

    /// Auto-promotes an ordinary or core product to Tier-2 inline text (`LLP 1186.003` D1)
    /// without attaching the demo Stress Lab overlay.
    pub(super) fn promote_tier2(&mut self) -> bool {
        if matches!(self.own, None | Some(Own::Core)) {
            self.own = Some(Own::Tier2);
            return true;
        }
        false
    }

    /// Whether to link the interactive benchmark & Stress Lab overlay (`apps/tier2-text`).
    pub(super) fn has_tier2_stress_lab(&self) -> bool {
        self.is_tier2() && self.stress_lab
    }

    /// Selects `exact_apple_world` on a core product when the app declares `worlds`.
    pub(super) fn set_worlds(&mut self, worlds: bool) {
        self.worlds = worlds;
        if worlds && self.own.is_none() {
            self.own = Some(Own::Core);
        }
    }

    /// Enables the `gestures` Cargo feature on a core/world/tier2 product archive
    /// so `worlds` or `tier2` products that also declare `gesture="..."` never drop
    /// `--cfg exact_apple_world` or `--cfg exact_tier2_text`.
    pub(super) fn set_gestures(&mut self, gestures: bool) {
        self.gestures = gestures;
    }

    /// Enables the `ibex-carrier` Cargo feature on a core/world/tier2 product archive
    /// when `app.ibc` is bundled beside `app.contract` (`LLP 1208`, P9).
    pub(super) fn set_ibex_carrier(&mut self, ibex_carrier: bool) {
        self.ibex_carrier = ibex_carrier;
    }

    /// Whether the product is the pair's second link, which a device build observes.
    pub(super) fn observed(&self) -> bool {
        self.observed
    }

    /// Compiles the launch mark's report into the observed link and `GlyphTextView.swift`
    /// into a Tier-2 product, and into no other.
    pub(super) fn mark(&self, sources: &mut Vec<PathBuf>) {
        if self.observed {
            sources.push(root().join("apple/swift/LaunchMark.swift"));
        }
        if self.is_tier2() {
            sources.push(root().join("apple/swift/GlyphTextView.swift"));
            if self.has_tier2_stress_lab() {
                sources.push(root().join("apple/tests/swift/Tier2StressLab.swift"));
            }
        }
    }

    /// Extra Apple frameworks and link-time invariants required by an opt-in product
    /// (`CoreText` for Tier-2 text; `_exact_snapshot_admits_canvas` for Canvas/World).
    pub(super) fn link_frameworks(&self, canvas: bool, has_engine: bool, args: &mut Vec<String>) {
        if self.is_tier2() {
            args.extend(strings(&[
                "-framework",
                "CoreText",
                "-framework",
                "CoreFoundation",
            ]));
        }
        if has_engine && (canvas || self.worlds) {
            args.extend(strings(&[
                "-Xlinker",
                "-u",
                "-Xlinker",
                "_exact_snapshot_admits_canvas",
            ]));
        }
    }

    /// The property list, which names an observed link's product to the mark it reports: a
    /// signed bundle keeps that name under any identifier.
    pub(super) fn named(&self, plist: String) -> String {
        match self.own.filter(|_| self.observed) {
            Some(own) => plist.replace(
                "</dict></plist>",
                &format!(
                    "<key>ExactObserved</key><string>{}</string></dict></plist>",
                    &own.suffix(false)[1..]
                ),
            ),
            None => plist,
        }
    }

    /// Whether the product links a session archive of its own, outside the catalogue.
    pub(super) fn is_some(&self) -> bool {
        self.own.is_some()
    }

    /// Whether the product is the stampable `dev-device` dynamic-core host (LLP 1242 D2.2).
    pub(super) fn is_dynamic_core(&self) -> bool {
        self.own == Some(Own::DynamicCore)
    }

    /// What names the product apart from the default one; nothing for the default.
    pub(super) fn suffix(&self) -> &'static str {
        self.own.map_or("", |own| own.suffix(self.observed))
    }

    /// For a product on the core, the links generated for its plan and its registry in
    /// place of the current engine's: no link registry, since the links are compiled into
    /// the engine, and no routed entries. In the registry's place the host passes null for
    /// a session that opens its root at creation, and a word the session never reads for
    /// one whose first open is the host's. A plan the core does not admit whole is
    /// refused by the keys it lacks. Any other product keeps what it has.
    pub(super) fn register(
        &mut self,
        plan: &exact_plan::Plan,
        router: bool,
        images: bool,
        native_hints: bool,
        scene_admission: bool,
        header: &mut String,
        registry: &mut String,
    ) -> Result<()> {
        if !matches!(self.own, Some(Own::Core | Own::Tier2 | Own::DynamicCore)) {
            return Ok(());
        }
        if matches!(self.own, Some(Own::Core | Own::Tier2)) {
            self.images = images;
            let emitted = exact_core_link::emit_native(
                plan,
                images,
                self.is_tier2(),
                native_hints,
                scene_admission,
            );
            self.links = Some(emitted.map_err(|refusal| {
                Failure::finding(
                    format!("the incremental core does not admit this plan whole: {refusal}; build it on the current engine"),
                    &FIX,
                )
            })?);
        }
        header.clear();
        if self.is_tier2() {
            header.push_str(swift_hooks::TIER2_TEXT_C_HEADER);
            if self.has_tier2_stress_lab() {
                header.push_str(swift_hooks::TIER2_STRESS_LAB_C_HEADER);
            }
        }
        let entries = if router {
            ""
        } else {
            "extension SessionView { func presentEntries() throws {} }\n"
        };
        let image_shims = if images { CORE_IMAGE_SHIMS } else { "" };
        *registry = format!("import UIKit\n{OPENS}\n{entries}{image_shims}");
        Ok(())
    }

    /// The archive the product links: its own session archive, built in its directory, or
    /// for every other product the catalogue's `piece` under `prebuilt`.
    pub(super) fn archive(
        &self,
        out: &Path,
        options: Options,
        prebuilt: &Path,
        (catalogue, target, piece): (&str, &str, &str),
    ) -> Result<PathBuf> {
        match self.own {
            Some(Own::DynamicCore) => dynamic_archive(out, options, (catalogue, piece)),
            Some(own) => archive(
                out,
                options,
                (catalogue, piece),
                self.images,
                self.worlds,
                own == Own::Tier2,
                self.gestures,
                self.ibex_carrier,
                self.has_tier2_stress_lab(),
                &self.links,
            ),
            None => Ok(prebuilt.join(format!(
                "{catalogue}/{target}/release/libexact_apple_{piece}.a"
            ))),
        }
    }
}

/// What a core product's host passes where another product passes its link registry.
const OPENS: &str = "func appLinks(_ openAtCreation: Bool = true) -> UnsafeMutableRawPointer? { openAtCreation ? nil : UnsafeMutableRawPointer(bitPattern: 1) }";

/// Core products with images publish `ImageSource` and `ImageStyle` directly through the
/// primary scene tables, so `ImageHost.swift` reads sources from `exact_snapshot_side_text`
/// without linking the companion image archive.
const CORE_IMAGE_SHIMS: &str = "\
func exact_images_snapshot_source(_ raw: UnsafeRawPointer?, _ id: UInt32, _ count: UnsafeMutablePointer<Int>?) -> UnsafePointer<UInt8>? {
  exact_snapshot_side_text(raw, SceneTable.imagesource.rawValue, UInt64(id), count)
}
func exact_images_sizes(_ session: UnsafeMutableRawPointer?, _ rows: UnsafePointer<ExactSceneNaturalImageSize>?, _ count: Int, _ bytes: UnsafePointer<UInt8>?, _ len: Int) -> Bool {
  true
}
";

/// Map a supported core product piece to its Cargo package and library target name.
fn package_for(piece: &str) -> Option<(&'static str, &'static str)> {
    match piece {
        "session" => Some(("exact-apple-session", "exact_apple_session")),
        "transport" => Some(("exact-apple-transport", "exact_apple_transport")),
        "shown" => Some(("exact-apple-shown", "exact_apple_shown")),
        "inputs" => Some(("exact-apple-inputs", "exact_apple_inputs")),
        _ => None,
    }
}

/// Core products support the session, transport, shown, and inputs archives of the
/// base, typography, native, admission, and vector catalogues, in both release and development builds.
fn admit(_development: bool, catalogue: &str, piece: &str) -> Result<(&'static str, &'static str)> {
    let base_catalogue = catalogue.strip_suffix("-images").unwrap_or(catalogue);
    if !matches!(
        base_catalogue,
        "rust"
            | "rust-typography"
            | "rust-native"
            | "rust-admission"
            | "rust-vectors"
            | "rust-vectors-typography"
            | "rust-vectors-native"
            | "rust-vectors-admission"
    ) {
        return Err(Failure::finding(
            format!(
                "a core product's session has no {piece} archive of the {catalogue} catalogue; build this product on the current engine"
            ),
            &FIX,
        ));
    }
    package_for(piece).ok_or_else(|| {
        Failure::finding(
            format!(
                "a core product's session has no {piece} archive of the {catalogue} catalogue; build this product on the current engine"
            ),
            &FIX,
        )
    })
}

/// The directory, under a product's own, that its session archive is built in, and the
/// cfg that selects the core in it. No catalogue recipe has either.
const DIRECTORY: &str = "rust-core";
const DIRECTORY_TIER2: &str = "rust-core-tier2";
const DYNAMIC_DIRECTORY: &str = "rust-core-dynamic";
const SELECTS: &str = "exact_core_product";
const DYNAMIC: &str = "exact_core_dynamic";
const NO_STD: &str = "exact_core_no_std";
const TIER2_TEXT: &str = "exact_tier2_text";

/// Cargo's arguments for one product's session archive: the catalogue's recipe for the
/// piece, into `directory`; with the generated `links`, the core selected for them.
/// Minimal release `hello` (`!development && !images && !tier2 && catalogue == "rust" && piece == "session"`)
/// compiles with `exact_core_no_std` to keep zero std/symbolizer/parser bytes.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn recipe(
    directory: &str,
    target: &str,
    development: bool,
    catalogue: &str,
    piece: &str,
    images: bool,
    tier2: bool,
    links: Option<&str>,
) -> Vec<String> {
    recipe_with_options(
        directory,
        target,
        development,
        catalogue,
        piece,
        images,
        false,
        tier2,
        false,
        false,
        false,
        links,
    )
}

#[allow(clippy::too_many_arguments)]
fn recipe_with_options(
    directory: &str,
    target: &str,
    development: bool,
    catalogue: &str,
    piece: &str,
    images: bool,
    worlds: bool,
    tier2: bool,
    gestures: bool,
    ibex_carrier: bool,
    tier2_stress_lab: bool,
    links: Option<&str>,
) -> Vec<String> {
    let (package, _) = package_for(piece).expect("admitted core product piece");
    let mut args = strings(&[
        "rustc",
        "--locked",
        "--offline",
        "--message-format=json-render-diagnostics",
        "-p",
        package,
        "--release",
        "--lib",
        "--target",
        target,
        "--crate-type",
        "staticlib",
        "--target-dir",
        directory,
        "--config",
        "toolchain/device/release.toml",
    ]);
    let mut features = Vec::new();
    if tier2 {
        let name = if tier2_stress_lab {
            "tier2-stress-lab"
        } else {
            "tier2-text"
        };
        features.push(if piece == "session" {
            name.to_owned()
        } else {
            format!("exact-apple-session/{name}")
        });
    }
    if gestures {
        features.push(if piece == "session" {
            "gestures".to_owned()
        } else {
            "exact-apple-session/gestures".to_owned()
        });
    }
    if ibex_carrier {
        features.push(if piece == "session" {
            "ibex-carrier".to_owned()
        } else {
            "exact-apple-session/ibex-carrier".to_owned()
        });
    }
    if !features.is_empty() {
        args.push("--features".into());
        args.push(features.join(","));
    }
    let mut flags: Vec<&str> = Vec::new();
    if links.is_some() {
        flags.extend([
            "--remap-path-prefix=.=exact3",
            "--remap-path-prefix=/rustc/=/rustc/",
        ]);
    }
    let base_catalogue = catalogue.strip_suffix("-images").unwrap_or(catalogue);
    let is_vectors = base_catalogue.starts_with("rust-vectors");
    if is_vectors {
        flags.extend(["--cfg", "exact_vectors"]);
    }
    match base_catalogue {
        "rust-admission" | "rust-vectors-admission" => flags.extend([
            "--cfg",
            "exact_typography",
            "--cfg",
            "exact_native",
            "--cfg",
            "exact_scene_admission",
        ]),
        "rust-native" | "rust-vectors-native" => {
            flags.extend(["--cfg", "exact_typography", "--cfg", "exact_native"])
        }
        "rust-typography" | "rust-vectors-typography" => {
            flags.extend(["--cfg", "exact_typography"])
        }
        _ if images => flags.extend(["--cfg", "exact_typography"]),
        _ => {}
    }
    if images {
        flags.extend(["--cfg", "exact_canvas_images"]);
        if is_vectors {
            flags.extend(["--cfg", "exact_vector_images"]);
        }
    }
    if worlds {
        flags.extend(["--cfg", "exact_apple_world"]);
    }
    if tier2 {
        flags.extend(["--cfg", TIER2_TEXT]);
    }
    if let Some(links) = links {
        flags.extend(["--cfg", SELECTS]);
        if !development
            && !images
            && !worlds
            && !tier2
            && !gestures
            && !ibex_carrier
            && catalogue == "rust"
            && piece == "session"
        {
            flags.extend(["--cfg", NO_STD]);
        }
        args.push("--config".into());
        args.push("profile.release.panic=\"abort\"".into());
        args.push("--config".into());
        args.push(format!("env.EXACT_CORE_LINKS={links:?}"));
    }
    if !flags.is_empty() {
        let joined = flags
            .iter()
            .map(|flag| format!("'{flag}'"))
            .collect::<Vec<_>>()
            .join(",");
        args.push("--config".into());
        args.push(format!("build.rustflags=[{joined}]"));
    }
    args
}

/// Cargo's arguments for the stampable `dev-device` dynamic-core archive (LLP 1242 D2.2):
/// isolated in `rust-core-dynamic` with `exact_core_dynamic` so per-app core products never
/// depend on `exact-core-link`, `exact-runner`, or `exact-kernel` (P9).
fn dynamic_recipe(directory: &str, target: &str, catalogue: &str, piece: &str) -> Vec<String> {
    let (package, _) = package_for(piece).expect("admitted core product piece");
    let mut args = strings(&[
        "rustc",
        "--locked",
        "--offline",
        "--message-format=json-render-diagnostics",
        "-p",
        package,
        "--release",
        "--lib",
        "--target",
        target,
        "--crate-type",
        "staticlib",
        "--target-dir",
        directory,
        "--config",
        "toolchain/device/release.toml",
        "--config",
        "profile.release.panic=\"abort\"",
    ]);
    let mut flags = vec![
        "--remap-path-prefix=.=exact3",
        "--remap-path-prefix=/rustc/=/rustc/",
        "--cfg",
        SELECTS,
        "--cfg",
        DYNAMIC,
    ];
    if catalogue == "rust-typography" {
        flags.extend(["--cfg", "exact_typography"]);
    }
    let joined = flags
        .iter()
        .map(|flag| format!("'{flag}'"))
        .collect::<Vec<_>>()
        .join(",");
    args.push("--config".into());
    args.push(format!("build.rustflags=[{joined}]"));
    args
}

fn dynamic_archive(
    out: &Path,
    options: Options,
    (catalogue, piece): (&str, &str),
) -> Result<PathBuf> {
    let (_, library) = admit(options.development, catalogue, piece)?;
    let dir = out
        .join(DYNAMIC_DIRECTORY)
        .into_os_string()
        .into_string()
        .map_err(|_| "the dev-device archive output path is not UTF-8")?;
    let mut args = dynamic_recipe(&dir, catalogue::target(options.simulator), catalogue, piece);
    let cargo = catalogue::device_cargo(&root(), Path::new(&dir), &mut args)?;
    let messages = catalogue::run_recipe_command(&root(), cargo, "cargo", &args)?;
    artifact_archive(&messages, library)
        .ok_or_else(|| Failure::Internal(format!("Cargo reported no {library} archive")))
}

/// The session's archive for one product, built in the product's own directory: with
/// `links`, the core selected for them; with none, the current engine, as the catalogue
/// builds it.
#[allow(clippy::too_many_arguments)]
fn archive(
    out: &Path,
    options: Options,
    selected: (&str, &str),
    images: bool,
    worlds: bool,
    tier2: bool,
    gestures: bool,
    ibex_carrier: bool,
    tier2_stress_lab: bool,
    links: &Option<String>,
) -> Result<PathBuf> {
    let (_, library) = admit(options.development, selected.0, selected.1)?;
    let (cargo, args) = command_with_options(
        out,
        options,
        selected,
        images,
        worlds,
        tier2,
        gestures,
        ibex_carrier,
        tier2_stress_lab,
        links,
    )?;
    let messages = catalogue::run_recipe_command(&root(), cargo, "cargo", &args)?;
    artifact_archive(&messages, library)
        .ok_or_else(|| Failure::Internal(format!("Cargo reported no {library} archive")))
}

#[cfg(test)]
pub(super) fn command(
    out: &Path,
    options: Options,
    selected: (&str, &str),
    links: &Option<String>,
) -> Result<(std::process::Command, Vec<String>)> {
    command_with_options(
        out, options, selected, false, false, false, false, false, false, links,
    )
}

#[allow(clippy::too_many_arguments)]
fn command_with_options(
    out: &Path,
    options: Options,
    (catalogue, piece): (&str, &str),
    images: bool,
    worlds: bool,
    tier2: bool,
    gestures: bool,
    ibex_carrier: bool,
    tier2_stress_lab: bool,
    links: &Option<String>,
) -> Result<(std::process::Command, Vec<String>)> {
    admit(options.development, catalogue, piece)?;
    let text = |path: PathBuf| {
        path.into_os_string()
            .into_string()
            .map_err(|_| "the core product's output path is not UTF-8")
    };
    let generated = match links {
        Some(links) => {
            let generated = out.join("core-links.rs");
            fs::write(&generated, links).map_err(|e| e.to_string())?;
            Some(text(generated)?)
        }
        None => None,
    };
    let directory = out.join(if tier2 { DIRECTORY_TIER2 } else { DIRECTORY });
    let mut args = recipe_with_options(
        &text(directory.clone())?,
        catalogue::target(options.simulator),
        options.development,
        catalogue,
        piece,
        images,
        worlds,
        tier2,
        gestures,
        ibex_carrier,
        tier2_stress_lab,
        generated.as_deref(),
    );
    Ok((
        catalogue::device_cargo(&root(), &directory, &mut args)?,
        args,
    ))
}

/// Shared single-archive Apple Core-product recipe plan (`LLP 1252` D1.2, `P11`).
#[derive(Clone, Debug)]
pub struct CoreArchivePlan {
    pub target: String,
    pub deployment_target: Option<String>,
    pub development: bool,
    pub catalogue: String,
    pub piece: String,
    pub images: bool,
    pub worlds: bool,
    pub tier2: bool,
    pub gestures: bool,
    pub tier2_stress_lab: bool,
    pub literal_colours: bool,
}

/// Build the exact `cargo rustc` arguments for a single Apple Core-product staticlib
/// archive (`session`, `shown`, `inputs`, or `transport`), shared by iOS and macOS (`P11`).
pub fn core_archive_recipe(
    directory: &str,
    plan: &CoreArchivePlan,
    links_path: Option<&str>,
) -> Result<Vec<String>> {
    admit(plan.development, &plan.catalogue, &plan.piece)?;
    let mut args = recipe_with_options(
        directory,
        &plan.target,
        plan.development,
        &plan.catalogue,
        &plan.piece,
        plan.images,
        plan.worlds,
        plan.tier2,
        plan.gestures,
        false,
        plan.tier2_stress_lab,
        links_path,
    );
    if plan.literal_colours {
        if let Some(last) = args
            .last_mut()
            .filter(|a| a.starts_with("build.rustflags=["))
        {
            let trimmed = last.trim_end_matches(']');
            *last = format!("{trimmed},'--cfg','exact_no_scene_colours']");
        } else {
            args.push("--config".into());
            args.push("build.rustflags=['--cfg','exact_no_scene_colours']".into());
        }
    }
    Ok(args)
}

/// Build a stampable dynamic-core staticlib archive for a target (`aarch64-apple-darwin` on macOS)
/// supporting full scene admission, typography, native hints, images, and vectors (`LLP 1252` D1.3).
pub fn build_target_dynamic_core_archive(
    out: &Path,
    target: &str,
    deployment_target: Option<&str>,
) -> Result<PathBuf> {
    let piece = "inputs";
    let catalogue = "rust-vectors-admission-images";
    let (_, library) = admit(true, catalogue, piece)?;
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let directory = out.join(DYNAMIC_DIRECTORY);
    let dir_str = directory
        .clone()
        .into_os_string()
        .into_string()
        .map_err(|_| "the dynamic macOS archive output path is not UTF-8")?;
    let mut args = dynamic_recipe(&dir_str, target, catalogue, piece);
    if let Some(last) = args
        .last_mut()
        .filter(|a| a.starts_with("build.rustflags=["))
    {
        let trimmed = last.trim_end_matches(']');
        *last = format!(
            "{trimmed},'--cfg','exact_vectors','--cfg','exact_typography','--cfg','exact_native','--cfg','exact_scene_admission','--cfg','exact_canvas_images','--cfg','exact_vector_images','--cfg','exact_no_scene_colours']"
        );
    }
    let mut cargo = catalogue::device_cargo(&root(), &directory, &mut args)?;
    if let Some(deploy) = deployment_target {
        cargo.env("MACOSX_DEPLOYMENT_TARGET", deploy);
    }
    let messages = catalogue::run_recipe_command(&root(), cargo, "cargo", &args)?;
    artifact_archive(&messages, library)
        .ok_or_else(|| Failure::Internal(format!("Cargo reported no {library} archive")))
}

/// Compile one Apple Core-product staticlib archive for `plan` (e.g. `aarch64-apple-darwin`
/// on macOS) and return the path Cargo emitted (`LLP 1252` D1.2, `P11`).
pub fn build_target_core_archive(
    out: &Path,
    plan: &CoreArchivePlan,
    links_source: &str,
) -> Result<PathBuf> {
    let (_, library) = admit(plan.development, &plan.catalogue, &plan.piece)?;
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let generated = out.join("core-links.rs");
    fs::write(&generated, links_source).map_err(|e| e.to_string())?;
    let generated_str = generated
        .into_os_string()
        .into_string()
        .map_err(|_| "the core product's links path is not UTF-8")?;
    let directory = out.join(if plan.tier2 {
        DIRECTORY_TIER2
    } else {
        DIRECTORY
    });
    let dir_str = directory
        .clone()
        .into_os_string()
        .into_string()
        .map_err(|_| "the core product's output path is not UTF-8")?;
    let mut args = core_archive_recipe(&dir_str, plan, Some(&generated_str))?;
    let mut cargo = catalogue::device_cargo(&root(), &directory, &mut args)?;
    if let Some(deploy) = &plan.deployment_target {
        cargo.env("MACOSX_DEPLOYMENT_TARGET", deploy);
    }
    let messages = catalogue::run_recipe_command(&root(), cargo, "cargo", &args)?;
    artifact_archive(&messages, library)
        .ok_or_else(|| Failure::Internal(format!("Cargo reported no {library} archive")))
}

/// The chosen static library, where Cargo's own messages say it wrote it.
pub(super) fn artifact_archive(messages: &str, library: &str) -> Option<PathBuf> {
    let archives = messages
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|row| row["reason"] == "compiler-artifact" && row["target"]["name"] == library)
        .filter_map(|row| {
            let files = row["filenames"].as_array()?;
            let archive = |path: &&str| Path::new(path).extension().is_some_and(|e| e == "a");
            files
                .iter()
                .filter_map(|path| path.as_str())
                .find(archive)
                .map(PathBuf::from)
        });
    archives.last()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_products_admit_session_transport_shown_and_inputs_and_refuse_companions() {
        for development in [false, true] {
            for catalogue in [
                "rust",
                "rust-typography",
                "rust-native",
                "rust-admission",
                "rust-vectors",
                "rust-vectors-typography",
                "rust-vectors-native",
                "rust-vectors-admission",
                "rust-vectors-images",
                "rust-vectors-native-images",
            ] {
                for piece in ["session", "transport", "shown", "inputs"] {
                    assert!(
                        admit(development, catalogue, piece).is_ok(),
                        "development={development} catalogue={catalogue} piece={piece}"
                    );
                }
            }
        }
        for (development, catalogue, piece, lacks) in [
            (false, "rust-vectors", "vectors", "vectors archive"),
            (false, "rust", "images", "images archive"),
            (false, "rust", "images_shown", "images_shown archive"),
            (false, "rust-unknown", "session", "rust-unknown"),
        ] {
            let refusal = admit(development, catalogue, piece).unwrap_err();
            assert!(format!("{refusal:?}").contains(lacks), "{refusal:?}");
        }
        let hello = recipe(
            "out",
            "aarch64-apple-ios",
            false,
            "rust",
            "session",
            false,
            false,
            Some("links.rs"),
        );
        assert!(hello.iter().any(|a| a.contains(NO_STD)), "{hello:?}");
        let notes = recipe(
            "out",
            "aarch64-apple-ios",
            false,
            "rust",
            "shown",
            false,
            false,
            Some("links.rs"),
        );
        assert!(notes.iter().any(|a| a.contains(SELECTS)), "{notes:?}");
        assert!(!notes.iter().any(|a| a.contains(NO_STD)), "{notes:?}");
        assert!(notes.iter().any(|a| a == "exact-apple-shown"), "{notes:?}");
        let imaged = recipe(
            "out",
            "aarch64-apple-ios",
            false,
            "rust-native",
            "inputs",
            true,
            false,
            Some("links.rs"),
        );
        assert!(
            imaged
                .iter()
                .any(|a| a.contains("exact_native") && a.contains("exact_canvas_images")),
            "{imaged:?}"
        );
        let tier2 = recipe(
            "out",
            "aarch64-apple-ios",
            false,
            "rust-typography",
            "shown",
            false,
            true,
            Some("links.rs"),
        );
        assert!(
            tier2.iter().any(|a| a == "exact-apple-session/tier2-text"),
            "{tier2:?}"
        );
        assert!(
            !tier2.iter().any(|a| a.contains("tier2-stress-lab")),
            "auto-promoted Tier-2 recipe must not enable tier2-stress-lab: {tier2:?}"
        );
        assert!(tier2.iter().any(|a| a.contains(TIER2_TEXT)), "{tier2:?}");
        assert!(!tier2.iter().any(|a| a.contains(NO_STD)), "{tier2:?}");

        let stress = recipe_with_options(
            "out",
            "aarch64-apple-ios",
            false,
            "rust-typography",
            "session",
            false,
            false,
            true,
            false,
            false,
            true,
            Some("links.rs"),
        );
        assert!(
            stress.iter().any(|a| a == "tier2-stress-lab"),
            "explicit Tier-2 Stress Lab must enable tier2-stress-lab: {stress:?}"
        );
        let stress_shown = recipe_with_options(
            "out",
            "aarch64-apple-ios",
            false,
            "rust-typography",
            "shown",
            false,
            false,
            true,
            false,
            false,
            true,
            Some("links.rs"),
        );
        assert!(
            stress_shown
                .iter()
                .any(|a| a == "exact-apple-session/tier2-stress-lab"),
            "{stress_shown:?}"
        );

        let vec_tier2 = recipe_with_options(
            "out",
            "aarch64-apple-ios",
            false,
            "rust-vectors-native",
            "session",
            false,
            false,
            true,
            false,
            false,
            false,
            Some("links.rs"),
        );
        assert!(
            vec_tier2.iter().any(|a| {
                a.contains("exact_vectors")
                    && a.contains("exact_native")
                    && a.contains(TIER2_TEXT)
                    && !a.contains("exact_vector_images")
            }),
            "{vec_tier2:?}"
        );

        let vec_img_tier2 = recipe_with_options(
            "out",
            "aarch64-apple-ios",
            false,
            "rust-vectors-admission-images",
            "shown",
            true,
            false,
            true,
            false,
            false,
            false,
            Some("links.rs"),
        );
        assert!(
            vec_img_tier2.iter().any(|a| {
                a.contains("exact_vectors")
                    && a.contains("exact_vector_images")
                    && a.contains("exact_canvas_images")
                    && a.contains("exact_scene_admission")
                    && a.contains(TIER2_TEXT)
            }),
            "{vec_img_tier2:?}"
        );
    }

    #[test]
    fn auto_promoted_tier2_omits_stress_lab_while_explicit_tier2_includes_it() {
        let mut promoted = Selected::of(&BuildAction::LinkOwn(Own::Core));
        assert!(promoted.promote_tier2());
        assert!(promoted.is_tier2());
        assert!(!promoted.has_tier2_stress_lab());

        let explicit = Selected::of(&BuildAction::LinkOwn(Own::Tier2));
        assert!(explicit.is_tier2());
        assert!(explicit.has_tier2_stress_lab());

        let plan = contract::compile_path(&root().join("apps/hello/app.contract")).unwrap();
        let (mut h_promoted, mut r_promoted) = (String::new(), String::new());
        promoted
            .register(
                &plan,
                false,
                false,
                false,
                false,
                &mut h_promoted,
                &mut r_promoted,
            )
            .unwrap();
        assert!(h_promoted.contains("exact_session_font_ref"));
        assert!(!h_promoted.contains("exact_session_stress_prepare"));

        let mut explicit = Selected::of(&BuildAction::LinkOwn(Own::Tier2));
        let (mut h_explicit, mut r_explicit) = (String::new(), String::new());
        explicit
            .register(
                &plan,
                false,
                false,
                false,
                false,
                &mut h_explicit,
                &mut r_explicit,
            )
            .unwrap();
        assert!(h_explicit.contains("exact_session_font_ref"));
        assert!(h_explicit.contains("exact_session_stress_prepare"));
    }

    #[test]
    fn dynamic_recipe_is_isolated_from_per_app_core_products() {
        let hello = recipe(
            "out",
            "aarch64-apple-ios",
            false,
            "rust",
            "session",
            false,
            false,
            Some("links.rs"),
        );
        let notes = recipe(
            "out",
            "aarch64-apple-ios",
            false,
            "rust",
            "shown",
            false,
            false,
            Some("links.rs"),
        );
        assert!(!hello.iter().any(|a| a.contains(DYNAMIC)), "{hello:?}");
        assert!(!notes.iter().any(|a| a.contains(DYNAMIC)), "{notes:?}");
        let dev = dynamic_recipe("out", "aarch64-apple-ios", "rust-typography", "inputs");
        assert!(dev.iter().any(|a| a.contains(SELECTS)), "{dev:?}");
        assert!(dev.iter().any(|a| a.contains(DYNAMIC)), "{dev:?}");
        assert!(
            dev.iter().any(|a| a.contains("exact_typography")),
            "{dev:?}"
        );
        assert!(!dev.iter().any(|a| a.contains(NO_STD)), "{dev:?}");
        assert!(dev.iter().any(|a| a == "exact-apple-inputs"), "{dev:?}");
    }

    /// The reference app links no engine, so neither build of the pair exists for it.
    #[test]
    fn the_reference_app_has_no_engine_to_choose() {
        for (build, named) in [
            (build_core as fn(Options) -> Result<Product>, "core"),
            (build_core_seed, "core-seed"),
        ] {
            let refusal = build(Options {
                simulator: false,
                development: false,
                reference: true,
            })
            .map(|product| product.identifier)
            .unwrap_err();
            let refusal = format!("{refusal:?}");
            assert!(
                refusal.contains("reference") && refusal.contains(named),
                "{refusal}"
            );
        }
    }

    #[test]
    fn the_archive_is_the_one_cargo_reports_for_the_session() {
        let artifact = |name: &str, file: &str| {
            serde_json::json!({"reason": "compiler-artifact", "target": {"name": name},
                "filenames": [file]})
            .to_string()
        };
        let messages = [
            artifact("exact_kernel", "/t/libexact_kernel.rlib"),
            "not a message".to_owned(),
            artifact("exact_apple_session", "/t/libexact_apple_session.rlib"),
            artifact("exact_apple_session", "/t/libexact_apple_session.a"),
        ]
        .join("\n");
        let archive = artifact_archive(&messages, "exact_apple_session").unwrap();
        assert_eq!(archive, Path::new("/t/libexact_apple_session.a"));
        assert_eq!(
            artifact_archive(
                &artifact("exact_kernel", "/t/libexact_kernel.a"),
                "exact_apple_session"
            ),
            None
        );
    }

    #[test]
    fn only_a_core_product_trades_its_registry_for_generated_links() {
        let source = root().join("apps/hello/app.contract");
        let plan = contract::compile_path_mapped(&source).unwrap().0;
        for own in [None, Some(Own::Seed), Some(Own::Core)] {
            let (mut header, mut registry) = ("header".to_owned(), "registry".to_owned());
            let mut selected = Selected {
                own,
                observed: false,
                stress_lab: false,
                images: false,
                worlds: false,
                gestures: false,
                ibex_carrier: false,
                links: None,
            };
            selected
                .register(
                    &plan,
                    false,
                    false,
                    false,
                    false,
                    &mut header,
                    &mut registry,
                )
                .unwrap();
            let core = own == Some(Own::Core);
            assert_eq!(selected.links.is_some(), core, "{}", selected.suffix());
            assert_eq!(selected.is_some(), own.is_some());
            assert_eq!(header.is_empty(), core);
            assert_eq!(registry.contains("exact_links_"), false);
            assert_eq!(registry.contains(OPENS), core);
        }
    }

    /// The core product's archive is its product's alone (LLP 1190 C8): neither publisher
    /// of prebuilt archives has a recipe with its cfg or its directory, so its flag
    /// multiplies nothing they build. The two SDK catalogues declare fifty archives each
    /// and the resident host four, as before. The seed is the product's own recipe.
    #[test]
    fn neither_publisher_of_prebuilt_archives_builds_the_core_product() {
        let names = |recipe: &[String]| {
            recipe
                .iter()
                .any(|arg| arg.contains(SELECTS) || arg.contains(NO_STD) || arg.contains(DIRECTORY))
        };
        let own = "target/skelios/device-hello-core-release/rust-core";
        assert!(names(&recipe(
            own,
            "aarch64-apple-ios",
            false,
            "rust",
            "session",
            false,
            false,
            Some("links.rs")
        )));
        assert!(names(&recipe(
            own,
            "aarch64-apple-ios",
            false,
            "rust",
            "session",
            false,
            false,
            None
        )));
        for simulator in [true, false] {
            let catalogue = archive_recipes(simulator);
            assert_eq!(catalogue.len(), 50);
            assert_eq!(catalogue.iter().find(|recipe| names(recipe)), None);
        }
        let resident = [
            ResidentKind::Core,
            ResidentKind::Calls,
            ResidentKind::Canvas,
            ResidentKind::CanvasCalls,
        ];
        for kind in resident {
            let recipe = prebuilt::Recipe::new(kind);
            for measure in [false, true] {
                let flags = [recipe.rust_flags(measure), recipe.archive().to_owned()];
                assert!(!names(&flags), "{flags:?}");
            }
        }
    }

    /// A product without an archive of its own links the catalogue's, where it always was.
    #[test]
    fn every_other_product_links_the_catalogue_archive() {
        let selected = Selected::of(&BuildAction::Link);
        assert_eq!((selected.is_some(), selected.suffix()), (false, ""));
        let options = Options {
            simulator: false,
            development: true,
            reference: false,
        };
        let archive = selected
            .archive(
                Path::new("/out"),
                options,
                Path::new("/catalogue"),
                ("rust-typography", "aarch64-apple-ios", "transport"),
            )
            .unwrap();
        assert_eq!(
            archive,
            Path::new(
                "/catalogue/rust-typography/aarch64-apple-ios/release/libexact_apple_transport.a"
            )
        );
        let own = Selected::of(&BuildAction::LinkOwn(Own::Seed));
        assert_eq!((own.is_some(), own.suffix()), (true, "-core-seed"));
    }

    /// The observed link is a product of its own beside the shipping one, and it alone is
    /// observed and named on a device.
    #[test]
    fn only_the_observed_link_reports_a_mark() {
        let list = || plist("id", false);
        let marks = |selected: &Selected| {
            let mut sources = vec![];
            selected.mark(&mut sources);
            !sources.is_empty()
        };
        for (own, name) in [(Own::Core, "core"), (Own::Seed, "core-seed")] {
            let shipping = Selected::of(&BuildAction::LinkOwn(own));
            assert!(!shipping.observed());
            assert_eq!(shipping.suffix(), format!("-{name}"));
            assert_eq!(shipping.named(list()), list());
            assert!(!marks(&shipping));
            let observed = Selected::of(&BuildAction::LinkObserved(own));
            assert!(observed.observed() && observed.is_some());
            assert_eq!(observed.suffix(), format!("-{name}-observed"));
            assert!(marks(&observed));
            let named = observed.named(list());
            let key = format!("<key>ExactObserved</key><string>{name}</string></dict></plist>");
            assert!(named.contains(&key), "{named}");
        }
        let every_other = Selected::of(&BuildAction::Link);
        assert_eq!(every_other.named(list()), list());
        assert!(!marks(&every_other));
    }

    /// Worlds combined with gestures or Tier-2 keep `--cfg exact_apple_world` (never
    /// bypassed to a non-world archive) and require `_exact_snapshot_admits_canvas` at
    /// link time while non-canvas products emit zero canvas linker flags (`P9`).
    #[test]
    fn worlds_with_gestures_preserve_world_cfg_and_canvas_link_guard() {
        let world_gestures = recipe_with_options(
            "out",
            "aarch64-apple-ios",
            false,
            "rust-native",
            "inputs",
            false,
            true,
            false,
            true,
            false,
            false,
            Some("links.rs"),
        );
        assert!(
            world_gestures
                .iter()
                .any(|a| a.contains("exact_apple_world")),
            "{world_gestures:?}"
        );
        assert!(
            world_gestures
                .windows(2)
                .any(|w| w[0] == "--features" && w[1] == "exact-apple-session/gestures"),
            "{world_gestures:?}"
        );
        assert!(!world_gestures.iter().any(|a| a.contains(NO_STD)));

        let world_tier2_gestures = recipe_with_options(
            "out",
            "aarch64-apple-ios",
            false,
            "rust-native",
            "session",
            false,
            true,
            true,
            true,
            false,
            false,
            Some("links.rs"),
        );
        assert!(
            world_tier2_gestures
                .iter()
                .any(|a| a.contains("exact_apple_world") && a.contains(TIER2_TEXT)),
            "{world_tier2_gestures:?}"
        );
        assert!(
            world_tier2_gestures
                .windows(2)
                .any(|w| w[0] == "--features" && w[1] == "tier2-text,gestures"),
            "{world_tier2_gestures:?}"
        );

        let mut hello_args = Vec::new();
        Selected::of(&BuildAction::Link).link_frameworks(false, true, &mut hello_args);
        assert!(
            !hello_args.iter().any(|a| a.contains("admits_canvas")),
            "{hello_args:?}"
        );

        let mut world_sel = Selected::of(&BuildAction::Link);
        world_sel.set_worlds(true);
        let mut world_args = Vec::new();
        world_sel.link_frameworks(false, true, &mut world_args);
        assert!(
            world_args
                .windows(2)
                .any(|w| w[0] == "-u" && w[1] == "_exact_snapshot_admits_canvas")
                || world_args
                    .windows(4)
                    .any(|w| w[1] == "-u" && w[3] == "_exact_snapshot_admits_canvas"),
            "{world_args:?}"
        );

        // Seeded (W1): a Canvas/World executable missing `exact_snapshot_admits_canvas`
        // must fail verification, and a non-canvas executable carrying it must fail too.
        let seeded_missing = publication::verify_executable_markers(
            "T _exact_snapshot_create\n",
            b"",
            publication::MarkerExpectations {
                flavor: "release",
                platform: "device",
                development: false,
                reference: false,
                resident: false,
                launch_marks: false,
                notes_checks: false,
                observed: false,
                own_observed: false,
                admits_canvas: true,
                sites_symbol: "exact_session_development_sites",
            },
        );
        assert!(
            seeded_missing
                .unwrap_err()
                .to_string()
                .contains("exact_snapshot_admits_canvas"),
            "seeded non-canvas archive for a world build must be refused"
        );
        let seeded_leaked = publication::verify_executable_markers(
            "T _exact_snapshot_admits_canvas\n",
            b"",
            publication::MarkerExpectations {
                flavor: "release",
                platform: "device",
                development: false,
                reference: false,
                resident: false,
                launch_marks: false,
                notes_checks: false,
                observed: false,
                own_observed: false,
                admits_canvas: false,
                sites_symbol: "exact_session_development_sites",
            },
        );
        assert!(
            seeded_leaked
                .unwrap_err()
                .to_string()
                .contains("exact_snapshot_admits_canvas"),
            "non-canvas build must not carry exact_snapshot_admits_canvas"
        );
    }
}
