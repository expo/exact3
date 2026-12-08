//! The host controller's signed-update journey over Notes and Shop as a machine without Rust
//! built them (LLP 1172.014 E1, E3, E5; LLP 1207 D5).
//!
//! `toolchain/tests/clean_machine_test.py` builds each app with the installed prebuilt CLI, signs
//! its releases, serves them on a loopback origin and runs these tests with
//! `EXACT_CLEAN_MACHINE_VECTORS` naming what it wrote. Without it, each test says so and returns.
//! The host launches with the app's published `delivery.json` (the bootstrap a host embeds) and
//! its embedded site (sequence 1). Each step publishes one signed release as the origin's
//! `update.json`, which the host fetches from the URL the bootstrap names, with each blob it
//! lacks fetched beside it: an edited copy's site (sequence 2), a forged targets signature, the
//! signed sequence 1, a timestamp at sequence 1 bound to sequence 2's targets, one at sequence 3
//! bound to sequence 1's targets, and sequence 3, whose first page runs a script truncated to
//! half that its integrity still matches. A boot loads the selected release's first page as its
//! route table names it: every module its import map lists must match its integrity, and every
//! script must parse. The same signed bytes drive the published `delivery.js` in
//! `toolchain/tests/clean_machine_web.test.mjs`.
use exact_delivery::host::HostSession;
use exact_delivery::{decode_hex, ActiveRelease, Blob, Error, PriorTermination, ReleaseId};
use exact_trust::TrustError;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const STABILITY_MS: u64 = 30_000;

struct App {
    name: String,
    bootstrap: Vec<u8>,
    /// The URL the bootstrap names for the release metadata.
    origin_url: String,
    /// The directory the loopback origin serves at `origin_url`'s parent.
    origin: PathBuf,
    embedded: PathBuf,
    updated: PathBuf,
    marker: String,
    shown: String,
    releases: BTreeMap<String, Release>,
}

struct Release {
    sequence: u64,
    manifest_sha256: String,
    metadata: PathBuf,
}

/// How the journey's host treats one of its inputs; each seed breaks one claimed behaviour.
#[derive(Clone, Copy, PartialEq)]
enum Seed {
    None,
    /// One byte of sequence 2's first downloaded blob changes on the way.
    TamperedBlob,
    /// The host reports first pixel before the plan boots, so a failure before any pixel is
    /// not counted as one.
    UncountedFailure,
}

fn apps() -> Option<Vec<App>> {
    let Some(path) = std::env::var_os("EXACT_CLEAN_MACHINE_VECTORS") else {
        eprintln!(
            "skipped: toolchain/tests/clean_machine_test.py sets EXACT_CLEAN_MACHINE_VECTORS"
        );
        return None;
    };
    let vectors: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let text = |value: &serde_json::Value| value.as_str().unwrap().to_string();
    let apps = vectors["apps"].as_object().unwrap();
    assert_eq!(apps.len(), 2, "the journey covers Notes and Shop");
    let apps = apps
        .iter()
        .map(|(name, app)| {
            let bootstrap = std::fs::read(text(&app["bootstrap"])).unwrap();
            let parsed: serde_json::Value = serde_json::from_slice(&bootstrap).unwrap();
            App {
                name: name.clone(),
                origin_url: text(&parsed["origin"]),
                bootstrap,
                origin: text(&app["origin"]).into(),
                embedded: text(&app["embedded"]).into(),
                updated: text(&app["updated"]).into(),
                marker: text(&app["marker"]),
                shown: text(&app["shown"]),
                releases: app["releases"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(label, release)| {
                        let release = Release {
                            sequence: release["sequence"].as_u64().unwrap(),
                            manifest_sha256: text(&release["manifest_sha256"]),
                            metadata: text(&release["metadata"]).into(),
                        };
                        (label.clone(), release)
                    })
                    .collect(),
            }
        })
        .collect();
    Some(apps)
}

fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                out.insert(name.to_string(), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// GETs `url` from the literal loopback origin and returns the body of its 200 reply, whose
/// length must be the one the reply declares.
fn get(url: &str) -> Vec<u8> {
    let rest = url
        .strip_prefix("http://127.0.0.1:")
        .expect("a loopback HTTP origin");
    let (port, path) = rest.split_once('/').unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
    write!(
        stream,
        "GET /{path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    let end = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&reply[..end]).to_ascii_lowercase();
    assert!(head.starts_with("http/1.0 200 "), "{url}: {head}");
    let body = reply.split_off(end + 4);
    let declared = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .map(|value| value.trim().parse::<usize>().unwrap());
    assert_eq!(
        declared,
        Some(body.len()),
        "{url}: the body's declared length"
    );
    body
}

/// Makes the release under `label` the one the origin serves as the app's `update.json`.
fn publish(app: &App, label: &str) {
    let name = app.origin_url.rsplit('/').next().unwrap();
    std::fs::copy(&app.releases[label].metadata, app.origin.join(name)).unwrap();
}

/// Launches the app as its binary would: the published bootstrap, and the embedded site's
/// files, each declared by digest and length.
fn launch(app: &App, store: &Path) -> HostSession {
    let assets: BTreeMap<String, Blob> = files(&app.embedded)
        .into_iter()
        .map(|(name, data)| {
            let sha256 = Sha256::digest(&data).into();
            let bytes = data.len() as u64;
            (name, Blob { sha256, bytes })
        })
        .collect();
    HostSession::launch_bootstrap_assets_json(
        &app.bootstrap,
        store.to_path_buf(),
        app.embedded.clone(),
        &serde_json::to_vec(&assets).unwrap(),
        PriorTermination::Unknown,
    )
    .unwrap_or_else(|error| panic!("{}: launch: {error}", app.name))
}

/// `sha256-` and the unpadded URL-safe Base64 of the digest, as the build names integrity.
fn integrity(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let digest = Sha256::digest(data);
    let mut out = String::from("sha256-");
    for chunk in digest.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for index in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * index) & 63) as usize] as char);
        }
    }
    out
}

/// Parses `source` as JavaScript of `kind`, as a browser does before it runs it.
fn parses(source: &str, kind: oxc_span::SourceType, name: &str) -> Result<(), String> {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, kind).parse();
    match parsed.diagnostics.first() {
        Some(error) => Err(format!("{name}: script does not parse: {error:?}")),
        None if parsed.fatal_error => Err(format!("{name}: script does not parse")),
        None => Ok(()),
    }
}

/// The `<script>` elements of a page: each one's opening tag and its text.
fn scripts(page: &str, name: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let mut rest = page;
    while let Some(start) = rest.find("<script") {
        let open = rest[start..]
            .find('>')
            .ok_or(format!("{name}: unclosed <script> tag"))?;
        let tag = &rest[start..start + open + 1];
        let body = &rest[start + open + 1..];
        let close = body
            .find("</script>")
            .ok_or(format!("{name}: unclosed <script>"))?;
        out.push((tag.to_string(), body[..close].to_string()));
        rest = &body[close + "</script>".len()..];
    }
    Ok(out)
}

/// Boots the selected release: its route table names the document for `/`; each module the
/// document's import map lists must match its integrity, and each script must parse. Returns
/// the document with the text of every module it loaded.
fn boot(session: &HostSession, app: &App) -> Result<String, String> {
    let open = |name: &str| session.open_asset(name).map_err(|e| format!("{name}: {e}"));
    let routes: serde_json::Value =
        serde_json::from_slice(&open("routes.json")?).map_err(|e| format!("routes.json: {e}"))?;
    let document = routes
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["pattern"] == "/"))
        .and_then(|row| row["document"].as_str())
        .ok_or("routes.json names no document for /")?
        .to_string();
    let page = String::from_utf8(open(&document)?).map_err(|e| format!("{document}: {e}"))?;
    let mut loaded = page.clone();
    let mut ran = 0;
    for (tag, text) in scripts(&page, &document)? {
        if tag.contains(r#"type="importmap""#) {
            let map: serde_json::Value =
                serde_json::from_str(&text).map_err(|e| format!("{document}: import map: {e}"))?;
            let listed = map["integrity"]
                .as_object()
                .ok_or("import map lists no integrity")?;
            for (path, expected) in listed {
                let name = path.trim_start_matches('/');
                let module = open(name)?;
                if expected.as_str() != Some(integrity(&module).as_str()) {
                    return Err(format!("{name}: integrity mismatch"));
                }
                let source = String::from_utf8(module).map_err(|e| format!("{name}: {e}"))?;
                parses(&source, oxc_span::SourceType::mjs(), name)?;
                loaded.push_str(&source);
                ran += 1;
            }
        } else if tag.contains(r#"type="module""#) {
            parses(&text, oxc_span::SourceType::mjs(), &document)?;
            ran += 1;
        } else {
            parses(&text, oxc_span::SourceType::script(), &document)?;
            ran += 1;
        }
    }
    if ran == 0 {
        return Err(format!("{}: {document} runs no script", app.name));
    }
    if !loaded.contains(&app.marker) {
        return Err(format!("{}: {document} lacks {:?}", app.name, app.marker));
    }
    Ok(loaded)
}

fn stage(session: &mut HostSession, app: &App, label: &str) -> Result<ReleaseId, Error> {
    stage_as(session, app, label, Seed::None).map(|(id, _)| id)
}

/// Publishes the release under `label`, fetches the origin's metadata, verifies it, fetches each
/// blob it lacks from beside the metadata and activates it. Returns the release and the bytes
/// it downloaded.
fn stage_as(
    session: &mut HostSession,
    app: &App,
    label: &str,
    seed: Seed,
) -> Result<(ReleaseId, u64), Error> {
    publish(app, label);
    let metadata = get(&app.origin_url);
    let (id, missing) = session.stage_metadata_json(&metadata, now_secs())?;
    assert_eq!(
        id.sequence, app.releases[label].sequence,
        "{}: {label}",
        app.name
    );
    let blobs = app.origin_url.rsplit_once('/').unwrap().0;
    let mut downloaded = 0;
    for (index, blob) in missing.iter().enumerate() {
        let hex = exact_delivery::encode_hex(blob.sha256);
        assert_eq!(decode_hex(&hex), Some(blob.sha256));
        let mut data = get(&format!("{blobs}/blobs/{hex}"));
        if seed == Seed::TamperedBlob && index == 0 {
            let middle = data.len() / 2;
            data[middle] ^= 1;
        }
        downloaded += data.len() as u64;
        session.stage_blob_reader(id, blob.sha256, data.as_slice())?;
    }
    session.activate(id, || Some(now_secs()))?;
    Ok((id, downloaded))
}

fn staged(app: &App, label: &str) -> ActiveRelease {
    let release = &app.releases[label];
    let manifest_sha256 = decode_hex(&release.manifest_sha256).unwrap();
    ActiveRelease::Staged(ReleaseId {
        sequence: release.sequence,
        manifest_sha256,
    })
}

fn trust_refusal(result: Result<ReleaseId, Error>) -> TrustError {
    match result {
        Err(Error::Trust(error)) => error,
        other => panic!("expected a trust refusal, got {other:?}"),
    }
}

/// The whole journey for one app, in a store of its own under `store`.
fn journey(app: &App, store: &Path, seed: Seed) {
    let name = &app.name;
    // (1) A cold launch runs the embedded build, then stages and activates sequence 2.
    let mut session = launch(app, store);
    assert_eq!(session.active_release(), ActiveRelease::Embedded, "{name}");
    let page = boot(&session, app).unwrap();
    assert!(
        !page.contains(&app.shown),
        "{name}: the embedded build shows no update"
    );
    let (_, downloaded) = stage_as(&mut session, app, "v2", seed)
        .unwrap_or_else(|error| panic!("{name}: stage sequence 2 before activation: {error}"));
    assert_eq!(session.active_release(), ActiveRelease::Embedded, "{name}");
    drop(session);

    // (2) The next launch boots sequence 2 by its verified digest, and blesses it after the window.
    let mut session = launch(app, store);
    assert_eq!(session.active_release(), staged(app, "v2"), "{name}");
    let page = boot(&session, app).unwrap();
    assert!(
        page.contains(&app.shown),
        "{name}: sequence 2 runs its edited plan"
    );
    for (file, data) in files(&app.updated) {
        let read = session.open_asset(&file).unwrap();
        assert!(read == data, "{name}: {file} differs from the clean build");
    }
    session.mark_first_pixel(1_000).unwrap();
    session.mark_healthy(1_000 + STABILITY_MS).unwrap();
    session.mark_clean_exit().unwrap();
    drop(session);

    // (3) A forged targets signature, the signed sequence 1, a timestamp at sequence 1 bound to
    // sequence 2's targets and one at sequence 3 bound to sequence 1's are refused; 2 stays
    // selected.
    let mut session = launch(app, store);
    assert_eq!(session.active_release(), staged(app, "v2"), "{name}");
    session.mark_first_pixel(1_000).unwrap();
    let forged = trust_refusal(stage(&mut session, app, "forged"));
    assert!(
        matches!(forged, TrustError::InsufficientSignatures { .. }),
        "{name}: a forged targets signature: {forged:?}"
    );
    // The host checks the timestamp floor before the targets floor, so the signed sequence 1
    // is refused by its timestamp; `delivery.js` names the targets floor.
    let older = trust_refusal(stage(&mut session, app, "v1"));
    assert!(
        matches!(older, TrustError::TimestampRollback { seq: 1, floor: 2 }),
        "{name}: a signed sequence 1: {older:?}"
    );
    let rolled = trust_refusal(stage(&mut session, app, "ts-rollback"));
    assert!(
        matches!(rolled, TrustError::TimestampRollback { seq: 1, floor: 2 }),
        "{name}: a timestamp at sequence 1 for sequence 2's targets: {rolled:?}"
    );
    // Above the timestamp floor, only the targets floor refuses sequence 1.
    let targets = trust_refusal(stage(&mut session, app, "targets-rollback"));
    assert!(
        matches!(targets, TrustError::TargetsRollback { seq: 1, floor: 2 }),
        "{name}: a timestamp at sequence 3 for sequence 1's targets: {targets:?}"
    );
    assert_eq!(session.active_release(), staged(app, "v2"), "{name}");
    session.mark_clean_exit().unwrap();
    drop(session);

    // (4) Sequence 3 is staged and fails twice before first pixel; the next launch runs 2 again.
    // Its activation ends the running boot's epoch, so the host exits without another mark.
    let mut session = launch(app, store);
    assert_eq!(session.active_release(), staged(app, "v2"), "{name}");
    session.mark_first_pixel(1_000).unwrap();
    stage(&mut session, app, "v3").unwrap();
    drop(session);
    for attempt in 1..=2 {
        let mut session = launch(app, store);
        assert_eq!(
            session.active_release(),
            staged(app, "v3"),
            "{name}: attempt {attempt}"
        );
        if seed == Seed::UncountedFailure {
            session.mark_first_pixel(1_000).unwrap();
        }
        let failure = boot(&session, app).unwrap_err();
        assert!(failure.contains("script does not parse"), "{failure}");
        drop(session);
    }
    let mut session = launch(app, store);
    assert_eq!(
        session.active_release(),
        staged(app, "v2"),
        "{name}: two failures before first pixel roll back to sequence 2"
    );
    let page = boot(&session, app).unwrap();
    assert!(page.contains(&app.shown), "{name}: sequence 2 runs again");
    assert!(
        matches!(stage(&mut session, app, "v3"), Err(Error::Quarantined)),
        "{name}: sequence 3 is quarantined"
    );
    assert_eq!(session.active_release(), staged(app, "v2"), "{name}");
    println!("{name}: journey passed: embedded, staged sequence 2 ({downloaded} bytes fetched), refused forged, sequence 1, timestamp rollback and targets rollback, rolled back from 3");
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

#[test]
fn notes_and_shop_stage_refuse_and_roll_back_their_clean_builds() {
    let Some(apps) = apps() else { return };
    for app in apps {
        let store = tempfile::tempdir().unwrap();
        journey(&app, store.path(), Seed::None);
    }
}

#[test]
fn seeded_tampered_release_byte_is_refused_before_activation() {
    let Some(apps) = apps() else { return };
    for app in apps {
        let store = tempfile::tempdir().unwrap();
        let refused = catch_unwind(AssertUnwindSafe(|| {
            journey(&app, store.path(), Seed::TamperedBlob)
        }))
        .map_err(panic_text)
        .expect_err("a tampered blob must stop the journey");
        assert!(
            refused.contains("stage sequence 2 before activation") && refused.contains("SHA-256"),
            "{}: the journey stopped for another reason: {refused}",
            app.name
        );
        let session = launch(&app, store.path());
        assert_eq!(session.active_release(), ActiveRelease::Embedded);
        assert!(!boot(&session, &app).unwrap().contains(&app.shown));
        println!("{}: seed refused: tampered blob", app.name);
    }
}

#[test]
fn seeded_uncounted_pre_pixel_failure_is_refused() {
    let Some(apps) = apps() else { return };
    for app in apps {
        let store = tempfile::tempdir().unwrap();
        let refused = catch_unwind(AssertUnwindSafe(|| {
            journey(&app, store.path(), Seed::UncountedFailure)
        }))
        .map_err(panic_text)
        .expect_err("an uncounted failure must stop the journey");
        assert!(
            refused.contains("two failures before first pixel roll back to sequence 2"),
            "{}: the journey stopped for another reason: {refused}",
            app.name
        );
        assert_eq!(
            launch(&app, store.path()).active_release(),
            staged(&app, "v3")
        );
        println!("{}: seed refused: uncounted failure", app.name);
    }
}
