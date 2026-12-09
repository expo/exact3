//! Every slice of the Beta roster is what its schema declares on Android: a served slice
//! links through the closure solver, an adapter file of its own implements that slice's
//! generated Kotlin interface, the closure asks for exactly the permissions the adapter's
//! platform calls need, and each class its manifest fragments register is declared by
//! that adapter; a refused slice is refused by the solver with its declared reason, and
//! no adapter implements it. An app that reaches no slice gains nothing (LLP 1172.008 E3,
//! E7, E10, P9).
#![forbid(unsafe_code)]

use exact_module_receipts::BETA_ROSTER;
use exact_module_registry::all_roster_packages;
use exact_module_schema::android::assemble_android_manifest;
use exact_module_schema::closure::{
    solve_closure, AppModulePlan, ArtifactKind, ArtifactPlan, EmbedMode, ResolvedClosure,
};
use exact_module_schema::codegen::generate_kotlin;
use exact_module_schema::{
    BundleContribution, DistributionProfile, ModuleSchema, SupportPredicate, Target,
    SLICE_PREDICATE,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// What one Beta slice is on Android.
enum Android {
    /// Served by the adapter file (in the package's `android/`) that implements the slice's
    /// generated interface, whose platform calls need these permissions.
    Served(&'static str, &'static [&'static str]),
    /// Refused with a declared reason that carries this phrase.
    Refused(&'static str),
}

use Android::{Refused, Served};

const INTERNET: &str = "android.permission.INTERNET";
const NETWORK_STATE: &str = "android.permission.ACCESS_NETWORK_STATE";

/// Every slice of every Beta roster package, by package and slice.
const SLICES: [(&str, &str, Android); 20] = [
    (
        "@exact/auth-session",
        "core",
        Served("ExactAuthSession.kt", &[]),
    ),
    ("@exact/oauth", "protocol", Served("ExactOAuth.kt", &[])),
    (
        "@exact/sign-in",
        "apple",
        Refused("Sign in with Apple is not offered"),
    ),
    ("@exact/sign-in", "google", Served("ExactSignIn.kt", &[])),
    (
        "@exact/local-auth",
        "core",
        Served("ExactLocalAuth.kt", &["android.permission.USE_BIOMETRIC"]),
    ),
    (
        "@exact/local-server",
        "loopback",
        Served("ExactLocalServer.kt", &[INTERNET]),
    ),
    (
        "@exact/local-server",
        "ipc",
        Refused("local IPC sockets have no Android adapter"),
    ),
    (
        "@exact/notifications",
        "local",
        Served(
            "ExactNotifications.kt",
            &["android.permission.POST_NOTIFICATIONS"],
        ),
    ),
    (
        "@exact/notifications",
        "push",
        Refused("push delivery has no Android adapter"),
    ),
    (
        "@exact/background",
        "sync",
        Served(
            "ExactBackground.kt",
            &[NETWORK_STATE, "android.permission.RECEIVE_BOOT_COMPLETED"],
        ),
    ),
    (
        "@exact/background",
        "transfer",
        Refused("background transfers have no Android adapter"),
    ),
    (
        "@exact/webview",
        "embed",
        Served("ExactWebView.kt", &[INTERNET]),
    ),
    (
        "@exact/webview",
        "partitioned",
        Served("ExactWebViewPartitioned.kt", &[]),
    ),
    (
        "@exact/media",
        "audio",
        Served("ExactMedia.kt", &["android.permission.RECORD_AUDIO"]),
    ),
    (
        "@exact/media",
        "camera",
        Served("ExactMediaCamera.kt", &["android.permission.CAMERA"]),
    ),
    ("@exact/photos", "picker", Served("ExactPhotos.kt", &[])),
    (
        "@exact/photos",
        "library",
        Refused("library access has no Android adapter"),
    ),
    ("@exact/clipboard", "core", Served("ExactClipboard.kt", &[])),
    ("@exact/keyboard", "core", Served("ExactKeyboard.kt", &[])),
    (
        "@exact/device",
        "core",
        Served("ExactDevice.kt", &[NETWORK_STATE]),
    ),
];

const BASE: &str = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="app.example">
    <application android:label="App">
        <activity android:name=".MainActivity" android:exported="true" />
    </application>
</manifest>
"#;

/// One Beta package's schema and Android adapter sources, by file name.
struct Package {
    schema: ModuleSchema,
    sources: BTreeMap<String, String>,
}

/// The Beta roster's packages, in roster order.
fn beta_packages() -> Vec<Package> {
    let roster = all_roster_packages();
    let packages_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../packages");
    BETA_ROSTER
        .iter()
        .map(|spec| {
            let schema = (roster.iter())
                .find(|p| p.schema.package_id == spec.package_id)
                .unwrap_or_else(|| panic!("{} is not in the roster", spec.package_id))
                .schema
                .clone();
            let short = spec.package_id.trim_start_matches("@exact/");
            let mut sources = BTreeMap::new();
            if let Ok(dir) = std::fs::read_dir(packages_root.join(short).join("android")) {
                for path in dir.filter_map(|e| e.ok().map(|e| e.path())) {
                    if path.extension().is_some_and(|x| x == "kt") {
                        let name = path.file_name().unwrap().to_string_lossy().into_owned();
                        sources.insert(name, std::fs::read_to_string(&path).unwrap());
                    }
                }
            }
            Package { schema, sources }
        })
        .collect()
}

/// The closure of an Android app whose main executable links `slices`, each a
/// `(package, slice)`, with a placeholder value for every key the packages require.
fn android_closure(
    schemas: &[&ModuleSchema],
    slices: &[(&str, &str)],
) -> Result<ResolvedClosure, String> {
    let config_values = (schemas.iter())
        .map(|schema| {
            let keys = (schema.slices.iter().flat_map(|s| &s.required_config_keys)).chain(
                schema
                    .providers
                    .iter()
                    .flat_map(|p| &p.required_config_keys),
            );
            let config = keys.map(|k| (k.clone(), "example".into())).collect();
            (schema.package_id.clone(), config)
        })
        .collect();
    let plan = AppModulePlan {
        app_id: "app.example".into(),
        target: Target::Android,
        profile: DistributionProfile::AppStore,
        embed_mode: EmbedMode::Standalone,
        selected_providers: BTreeMap::new(),
        config_values,
        acknowledged_privileged: BTreeSet::new(),
        artifacts: vec![ArtifactPlan {
            kind: ArtifactKind::MainExecutable,
            id: "main".into(),
            reached_symbols: vec![],
            link_ahead_slices: (slices.iter())
                .map(|(p, s)| (p.to_string(), s.to_string()))
                .collect(),
            opted_in_activation_roots: vec![],
        }],
    };
    solve_closure(schemas, &plan).map_err(|errors| {
        let all: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
        all.join("; ")
    })
}

/// Each class `source` declares, with the supertypes its header lists after the primary
/// constructor (`class A(val x: X) : B, C() {` gives `("A", ["B", "C"])`). A header ends at
/// its body's `{`, or at a line end outside the constructor's parentheses.
fn class_headers(source: &str) -> Vec<(String, Vec<String>)> {
    let mut found = Vec::new();
    for (at, _) in source.match_indices("class ") {
        let before = source[..at].chars().last();
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &source[at + "class ".len()..];
        let name_end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        let (name, header) = rest.split_at(name_end);
        if name.is_empty() {
            continue;
        }
        let mut depth = 0i32;
        let mut list_start = None;
        let mut end = header.len();
        let mut previous = ' ';
        for (i, c) in header.char_indices() {
            let arrow = c == '>' && previous == '-';
            previous = c;
            match c {
                '(' | '<' => depth += 1,
                ')' | '>' if !arrow => depth -= 1,
                ':' if depth == 0 && list_start.is_none() => list_start = Some(i + 1),
                '{' | '\n' | '=' if depth == 0 => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        let supertypes = list_start.map_or_else(Vec::new, |start| {
            let mut names = Vec::new();
            let mut depth = 0i32;
            let mut item = String::new();
            let mut previous = ' ';
            for c in header[start..end].chars().chain([',']) {
                let arrow = c == '>' && previous == '-';
                previous = c;
                match c {
                    '(' | '<' => depth += 1,
                    ')' | '>' if !arrow => depth -= 1,
                    ',' if depth == 0 => {
                        let name = item.trim().to_string();
                        if !name.is_empty() {
                            names.push(name);
                        }
                        item.clear();
                    }
                    _ if depth == 0 => item.push(c),
                    _ => {}
                }
            }
            names
        });
        found.push((name.to_string(), supertypes));
    }
    found
}

/// The interface `generate_kotlin` emits for `slice`.
fn slice_interface(schema: &ModuleSchema, slice: &str) -> String {
    let generated = generate_kotlin(schema, slice).unwrap();
    let line = (generated.content.lines())
        .find_map(|l| l.strip_prefix("interface "))
        .unwrap();
    line.split_whitespace().next().unwrap().to_string()
}

/// The class names `<receiver>`, `<service>`, `<activity>` and `<provider>` elements in
/// `xml` register by `android:name`.
fn registered_classes(xml: &str) -> Vec<&str> {
    let mut classes = Vec::new();
    for element in ["<receiver", "<service", "<activity", "<provider"] {
        for (at, _) in xml.match_indices(element) {
            let rest = &xml[at..];
            let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
            if let Some(name) = tag.split("android:name=\"").nth(1) {
                classes.push(&name[..name.find('"').unwrap_or(name.len())]);
            }
        }
    }
    classes
}

/// What is wrong with a served slice: its closure, its adapter, its permissions and the
/// classes its manifest fragments register.
fn served_failures(
    package: &Package,
    slice: &str,
    adapter: &str,
    permissions: &[&str],
) -> Vec<String> {
    let schema = &package.schema;
    let subject = format!("{}:{slice}", schema.package_id);
    let mut failures = Vec::new();
    let interface = slice_interface(schema, slice);
    let selected_files: Vec<String> = match schema
        .slice(slice)
        .and_then(|s| s.adapter_sources(Target::Android))
    {
        Some(declared) => declared
            .iter()
            .map(|rel| rel.strip_prefix("android/").unwrap_or(rel).to_string())
            .collect(),
        None => vec![adapter.to_string()],
    };
    let selected_label = selected_files
        .iter()
        .map(|f| format!("android/{f}"))
        .collect::<Vec<_>>()
        .join(", ");
    let implements = selected_files.iter().any(|file| {
        (package.sources.get(file.as_str()).into_iter())
            .flat_map(|text| class_headers(text))
            .any(|(_, supertypes)| supertypes.contains(&interface))
    });
    if !implements {
        failures.push(format!(
            "{subject}: {selected_label} implements no {interface}"
        ));
    }
    let closure = match android_closure(&[schema], &[(&schema.package_id, slice)]) {
        Ok(closure) => closure,
        Err(refusal) => {
            failures.push(format!("{subject}: refused on Android: {refusal}"));
            return failures;
        }
    };
    let asked: BTreeSet<&str> = (closure.contributions.iter())
        .filter_map(|c| match c {
            BundleContribution::AndroidPermission { name } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let needed: BTreeSet<&str> = permissions.iter().copied().collect();
    if asked != needed {
        failures.push(format!(
            "{subject}: asks for {asked:?}, its adapter needs {needed:?}"
        ));
    }
    let manifest = match assemble_android_manifest(BASE, &closure.contributions) {
        Ok(manifest) => manifest,
        Err(e) => {
            failures.push(format!("{subject}: {e}"));
            return failures;
        }
    };
    for name in &needed {
        let wanted = format!("<uses-permission android:name=\"{name}\" />");
        if !manifest.contains(&wanted) {
            failures.push(format!("{subject}: manifest lacks {wanted}"));
        }
    }
    let kotlin_package = kotlin_package_of(schema);
    let declared: Vec<String> = selected_files
        .iter()
        .filter_map(|file| package.sources.get(file.as_str()))
        .flat_map(|text| class_headers(text))
        .map(|(name, _)| format!("{kotlin_package}.{name}"))
        .collect();
    for contribution in &closure.contributions {
        if let BundleContribution::AndroidManifestFragment { path, xml } = contribution {
            for class in registered_classes(xml) {
                if !declared.iter().any(|d| d == class) || !manifest.contains(class) {
                    failures.push(format!(
                        "{subject}: {path} registers {class}, which {selected_label} does not declare"
                    ));
                }
            }
        }
    }
    failures
}

fn kotlin_package_of(schema: &ModuleSchema) -> String {
    let id = &schema.package_id;
    format!(
        "exact.modules.{}",
        id.trim_start_matches('@').replace(['/', '-'], "_")
    )
}

/// What is wrong with a refused slice: the solver links it, refuses it for another reason,
/// or an adapter implements it.
fn refused_failures(package: &Package, slice: &str, phrase: &str) -> Vec<String> {
    let schema = &package.schema;
    let subject = format!("{}:{slice}", schema.package_id);
    let mut failures = Vec::new();
    let declared = (schema.providers.iter())
        .flat_map(|p| &p.targets)
        .filter(|t| t.target == Target::Android)
        .find_map(|t| t.refusal_for_slice(slice));
    match android_closure(&[schema], &[(&schema.package_id, slice)]) {
        Ok(_) => failures.push(format!("{subject}: links on Android, declared refused")),
        Err(refusal) => {
            let reason = declared.unwrap_or_default();
            let carried = refusal.contains("[module.closure.declared-refusal]")
                && !reason.is_empty()
                && refusal.contains(&reason);
            if !carried || !reason.contains(phrase) {
                failures.push(format!(
                    "{subject}: refused with `{refusal}`, not the declared `{phrase}`"
                ));
            }
        }
    }
    let interface = slice_interface(schema, slice);
    for (file, text) in &package.sources {
        if class_headers(text)
            .iter()
            .any(|(_, supertypes)| supertypes.contains(&interface))
        {
            failures.push(format!(
                "{subject}: android/{file} implements {interface}, so the slice is served"
            ));
        }
    }
    failures
}

/// What is wrong with the Beta roster on Android.
fn roster_failures(packages: &[Package]) -> Vec<String> {
    let mut failures = Vec::new();
    let declared: BTreeSet<(&str, &str)> = (packages.iter())
        .flat_map(|p| {
            (p.schema.slices.iter()).map(|s| (p.schema.package_id.as_str(), s.name.as_str()))
        })
        .collect();
    let listed: BTreeSet<(&str, &str)> = SLICES.iter().map(|(p, s, _)| (*p, *s)).collect();
    for (p, s) in declared.symmetric_difference(&listed) {
        failures.push(format!("{p}:{s} is declared or listed, not both"));
    }
    for package in packages {
        let kotlin_package = format!("package {}", kotlin_package_of(&package.schema));
        for (name, text) in &package.sources {
            if !text.lines().any(|l| l.trim() == kotlin_package) {
                failures.push(format!(
                    "{}: android/{name} is not in `{kotlin_package}`",
                    package.schema.package_id
                ));
            }
        }
    }
    for (id, slice, android) in &SLICES {
        let Some(package) = packages.iter().find(|p| p.schema.package_id == *id) else {
            continue;
        };
        failures.extend(match android {
            Served(adapter, permissions) => served_failures(package, slice, adapter, permissions),
            Refused(phrase) => refused_failures(package, slice, phrase),
        });
    }
    failures
}

#[test]
fn every_beta_slice_is_served_or_refused_on_android_as_declared() {
    let packages = beta_packages();
    assert_eq!(packages.len(), BETA_ROSTER.len());
    assert_eq!(roster_failures(&packages), Vec::<String>::new());
    let served = SLICES.iter().filter(|(_, _, a)| matches!(a, Served(..)));
    println!(
        "{} Beta slices: {} served, {} refused on Android",
        SLICES.len(),
        served.count(),
        SLICES
            .iter()
            .filter(|(_, _, a)| matches!(a, Refused(_)))
            .count()
    );

    // The notifications `local` slice registers its delivery receiver and asks to post.
    let notifications = &packages
        .iter()
        .find(|p| p.schema.package_id == "@exact/notifications")
        .unwrap()
        .schema;
    let local = android_closure(&[notifications], &[("@exact/notifications", "local")]).unwrap();
    let manifest = assemble_android_manifest(BASE, &local.contributions).unwrap();
    let application = &manifest[manifest.find("<application").unwrap()..];
    // Receivers are listed before activities.
    assert_eq!(
        registered_classes(application),
        [
            "exact.modules.exact_notifications.ExactNotificationDeliveryReceiver",
            ".MainActivity"
        ]
    );
}

/// An app with every Beta package available that reaches no symbol and links no slice
/// ahead links nothing, contributes nothing, and its manifest is its own (P9).
#[test]
fn an_app_that_reaches_no_slice_gains_nothing_on_android() {
    let packages = beta_packages();
    let schemas: Vec<&ModuleSchema> = packages.iter().map(|p| &p.schema).collect();
    let empty = android_closure(&schemas, &[]).unwrap();
    assert!(empty.linked_slices.is_empty(), "{:?}", empty.linked_slices);
    assert!(empty.grants.is_empty(), "{:?}", empty.grants);
    assert!(empty.contributions.is_empty(), "{:?}", empty.contributions);
    assert_eq!(
        assemble_android_manifest(BASE, &empty.contributions).unwrap(),
        BASE
    );
    // The same plan linking one slice gains that slice's permission.
    let loopback = android_closure(&schemas, &[("@exact/local-server", "loopback")]).unwrap();
    let manifest = assemble_android_manifest(BASE, &loopback.contributions).unwrap();
    assert!(manifest.contains(&format!("<uses-permission android:name=\"{INTERNET}\" />")));
}

#[test]
fn class_headers_read_supertypes_after_a_multiline_constructor() {
    let source = "/** [ExactXSlice] */\nclass A(\n    private val c: Context,\n) : ExactXSlice, AutoCloseable {\n}\nprivate class B : Base() {}\nclass C\ninternal data class D(val y: Int) : E<F>\n";
    let lambda = "class G internal constructor(\n    private val f: (Int) -> Unit,\n    private val g: ((File) -> Uri)? = null,\n) : H, I {\n";
    assert_eq!(
        class_headers(lambda),
        [("G".to_string(), vec!["H".to_string(), "I".to_string()])]
    );
    assert_eq!(
        class_headers(source),
        [
            (
                "A".to_string(),
                vec!["ExactXSlice".to_string(), "AutoCloseable".to_string()]
            ),
            ("B".to_string(), vec!["Base".to_string()]),
            ("C".to_string(), vec![]),
            ("D".to_string(), vec!["E".to_string()]),
        ]
    );
}

fn package_mut<'a>(packages: &'a mut [Package], id: &str) -> &'a mut Package {
    packages
        .iter_mut()
        .find(|p| p.schema.package_id == id)
        .unwrap()
}

/// Replaces the one occurrence of `from` in `text`; a seed whose anchor is absent or
/// repeated fails here rather than passing unseeded.
fn replace_once(text: &mut String, from: &str, to: &str) {
    assert_eq!(text.matches(from).count(), 1, "seed anchor `{from}`");
    *text = text.replace(from, to);
}

/// Seed (W1): each mutation is refused by the roster check, for its own reason.
#[test]
fn seeded_android_defects_are_each_refused() {
    let seeds: [(&str, fn(&mut [Package]), &[&str]); 6] = [
        (
            "an adapter implementing a sibling slice's interface",
            |packages| {
                let media = package_mut(packages, "@exact/media");
                let audio = media.sources.get_mut("ExactMedia.kt").unwrap();
                replace_once(audio, ") : ExactMediaAudioSlice,", ") : ExactMediaCameraSlice,");
            },
            &["@exact/media:audio: android/ExactMedia.kt implements no ExactMediaAudioSlice"],
        ),
        (
            "a listener without the INTERNET permission",
            |packages| {
                let server = package_mut(packages, "@exact/local-server");
                let loopback = (server.schema.slices.iter_mut())
                    .find(|s| s.name == "loopback")
                    .unwrap();
                loopback.contributions.clear();
            },
            &[
                "@exact/local-server:loopback: asks for {}, its adapter needs {\"android.permission.INTERNET\"}",
                "@exact/local-server:loopback: manifest lacks <uses-permission android:name=\"android.permission.INTERNET\" />",
            ],
        ),
        (
            "a slice served on Android that no adapter implements",
            |packages| {
                let photos = package_mut(packages, "@exact/photos");
                for target in &mut photos.schema.providers[0].targets {
                    if target.target == Target::Android {
                        target.predicates.clear();
                    }
                }
            },
            &["@exact/photos:library: links on Android, declared refused"],
        ),
        (
            "a refused slice that an adapter implements",
            |packages| {
                let photos = package_mut(packages, "@exact/photos");
                let picker = photos.sources.get_mut("ExactPhotos.kt").unwrap();
                replace_once(picker, ") : ExactPhotosPickerSlice", ") : ExactPhotosPickerSlice, ExactPhotosLibrarySlice");
                for target in &mut photos.schema.providers[0].targets {
                    if target.target == Target::Android {
                        target.predicates = vec![SupportPredicate {
                            field: SLICE_PREDICATE.into(),
                            allowed_values: vec!["picker".into()],
                        }];
                    }
                }
            },
            &["@exact/photos:library: android/ExactPhotos.kt implements ExactPhotosLibrarySlice, so the slice is served"],
        ),
        (
            "a refusal whose declared reason is not the expected one",
            |packages| {
                let sign_in = package_mut(packages, "@exact/sign-in");
                for target in &mut sign_in.schema.providers[0].targets {
                    if target.target == Target::Android {
                        target.refusal_reason = Some("Not available.".into());
                    }
                }
            },
            &["@exact/sign-in:apple: refused with `[module.closure.declared-refusal] @exact/sign-in:default:apple: provider \"default\" refuses target android: Not available. (fix: select a supported provider for this target or guard the call)`, not the declared `Sign in with Apple is not offered`"],
        ),
        (
            "an unknown receiver and an adapter outside its Kotlin package",
            |packages| {
                let notifications = package_mut(packages, "@exact/notifications");
                for slice in &mut notifications.schema.slices {
                    for contribution in &mut slice.contributions {
                        if let BundleContribution::AndroidManifestFragment { xml, .. } = contribution {
                            *xml = xml.replace(
                                "ExactNotificationDeliveryReceiver",
                                "ExactNotificationMissingReceiver",
                            );
                        }
                    }
                }
                let adapter = notifications.sources.get_mut("ExactNotifications.kt").unwrap();
                replace_once(
                    adapter,
                    "package exact.modules.exact_notifications\n",
                    "package exact.modules.notifications\n",
                );
            },
            &[
                "@exact/notifications: android/ExactNotifications.kt is not in `package exact.modules.exact_notifications`",
                "@exact/notifications:local: android/AndroidManifest.xml registers exact.modules.exact_notifications.ExactNotificationMissingReceiver, which android/ExactNotifications.kt does not declare",
            ],
        ),
    ];
    for (what, seed, want) in seeds {
        let mut packages = beta_packages();
        seed(&mut packages);
        let refused = roster_failures(&packages);
        println!("seed `{what}` refused: {refused:?}");
        assert_eq!(refused, want, "{what}");
    }
}
