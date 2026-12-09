//! Device qualification stays outside the host gate. One command runs every named case.
#[path = "simulator/core.rs"]
mod core_hello;
#[path = "simulator/geometry.rs"]
mod geometry;
#[path = "hourly/mod.rs"]
mod hourly;
#[path = "simulator/url.rs"]
mod url;
use exact_apple_tool::{
    artifact,
    build::{self, Options, Product},
    envelope,
    launch::{distribution, BOUNDARY},
    qualification_outcome, ratchets, root,
    simulator::Simulator,
    Result,
};
use exact_op::Outcome;
use serde_json::{json, Value};
use std::{fs, io::BufReader, path::Path, time::Instant};

/// A named check's result: its failure is the message the finding carries.
pub type Check<T = ()> = std::result::Result<T, String>;

// App launch can still be animating after its display callbacks. Static-frame checks wait
// for two identical external captures; the content check then accepts or refuses that image.
fn presented_screenshot(device: &Simulator, name: &str) -> Result<std::path::PathBuf> {
    let until = Instant::now() + std::time::Duration::from_secs(30);
    let mut previous = Vec::new();
    loop {
        let path = device.screenshot(name)?;
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        if bytes == previous {
            return Ok(path);
        }
        if Instant::now() >= until {
            return Err(
                "static app frame did not settle within 30 seconds; inspect the captures".into(),
            );
        }
        previous = bytes;
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn product(reference: bool, simulator: bool, development: bool) -> Result<Product> {
    build::build(Options {
        reference,
        simulator,
        development,
    })
}

fn notes_product() -> Result<Product> {
    build::build_app(
        Options {
            reference: false,
            simulator: true,
            development: true,
        },
        "notes",
    )
}

fn check(condition: bool, message: &str) -> Check {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

fn named(name: &str, result: Check, cases: &mut Vec<Value>) {
    let error = result.err();
    eprintln!("{name}: {}", error.as_deref().unwrap_or("pass"));
    cases.push(json!({"name": name, "pass": error.is_none(), "error": error}));
}

fn label_matches_scene(tree: &Value) -> Check {
    let node = &tree["sessions"][0]["nodes"][0];
    check(
        node["class"] == "UILabel" && node["text"] == "Hello world",
        "tree has no hello label",
    )?;
    check(
        node["sceneFrame"] == node["frame"],
        "label frame differs from the scene",
    )?;
    check(
        tree["sessions"][0]["revision"] == 1,
        "first revision is not 1",
    )?;
    let source = fs::read_to_string(root().join("apps/hello/app.contract")).unwrap();
    let start = source.find("text \"Hello world\"").unwrap();
    check(
        node["why"]
            == json!({"file":"app.contract", "start": start, "end":start + "text \"Hello world\"".len()}),
        "development lookup must return the exact public source range",
    )
}

#[test]
fn missing_or_shifted_development_ranges_are_refused() {
    let mut tree = json!({"sessions": [{"revision": 1, "nodes": [{"class": "UILabel", "text": "Hello world", "sceneFrame": [0,0,1,1], "frame": [0,0,1,1], "why": {"refusal":"AppRefused"}}]}]});
    assert!(label_matches_scene(&tree).is_err());
    let source = fs::read_to_string(root().join("apps/hello/app.contract")).unwrap();
    let start = source.find("text \"Hello world\"").unwrap();
    tree["sessions"][0]["nodes"][0]["why"] =
        json!({"file":"app.contract", "start": start, "end":start + "text \"Hello world\"".len()});
    assert!(label_matches_scene(&tree).is_ok());
    tree["sessions"][0]["nodes"][0]["why"]["file"] = json!("wrong.contract");
    assert!(label_matches_scene(&tree).is_err());
    tree["sessions"][0]["nodes"][0]["why"]["file"] = json!("app.contract");
    tree["sessions"][0]["nodes"][0]["why"]["start"] = json!(start + 1);
    assert!(label_matches_scene(&tree).is_err());
}

fn rect(value: &Value) -> Check<[f64; 4]> {
    let a = value.as_array().ok_or("missing frame")?;
    let mut r = [0.; 4];
    for (i, item) in r.iter_mut().enumerate() {
        *item = a
            .get(i)
            .and_then(Value::as_f64)
            .ok_or("frame needs x, y, width and height")?;
    }
    Ok(r)
}

/// A session's label in window points: its frame offset by the session's viewport.
fn label_region(session: &Value) -> Check<[f64; 4]> {
    let viewport = rect(&session["viewport"])?;
    let mut label = rect(&session["nodes"][0]["frame"])?;
    label[0] += viewport[0];
    label[1] += viewport[1];
    Ok(label)
}

/// Pixels of the content area that differ from its background: per region, and outside all.
fn ink(path: &Path, tree: &Value, regions: &[[f64; 4]]) -> Check<(Vec<usize>, usize)> {
    let mut decoder = png::Decoder::new(BufReader::new(
        fs::File::open(path).map_err(|e| e.to_string())?,
    ));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buffer).map_err(|e| e.to_string())?;
    let channels = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return Err("screenshot is not RGB".into()),
    };
    let scale = tree["scale"].as_f64().ok_or("missing screen scale")?;
    let area = rect(&tree["contentArea"])?;
    let inside =
        |x: f64, y: f64, r: &[f64; 4]| x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3];
    // The background is sampled at the content area's bottom right, below every label.
    let sample_x = ((area[0] + area[2] - 4.) * scale) as usize;
    let sample_y = ((area[1] + area[3] - 4.) * scale) as usize;
    let sample = (sample_y * info.width as usize + sample_x) * channels;
    let background = buffer[sample..sample + 3].to_vec();
    let mut counts = vec![0; regions.len()];
    let mut outside = 0;
    for y in 0..info.height as usize {
        for x in 0..info.width as usize {
            let (px, py) = ((x as f64 + 0.5) / scale, (y as f64 + 0.5) / scale);
            if !inside(px, py, &area) {
                continue;
            }
            let offset = (y * info.width as usize + x) * channels;
            let differs = buffer[offset..offset + 3]
                .iter()
                .zip(&background)
                .any(|(a, b)| a.abs_diff(*b) > 2);
            if differs {
                match regions.iter().position(|r| inside(px, py, r)) {
                    Some(i) => counts[i] += 1,
                    None => outside += 1,
                }
            }
        }
    }
    Ok((counts, outside))
}

fn pixels_inside_label(path: &Path, tree: &Value) -> Check {
    let (counts, outside) = ink(path, tree, &[label_region(&tree["sessions"][0])?])?;
    check(
        counts[0] > 10,
        "screenshot has no text pixels inside the label",
    )?;
    check(
        outside == 0,
        &format!("screenshot has {outside} non-background content pixels outside the label"),
    )
}

/// Both sessions are on screen before one is freed; after, only the survivor is, unchanged.
fn two_sessions(before: &Value, shot: &Path, after: &Value, after_shot: &Path) -> Check {
    let sessions = before["sessions"]
        .as_array()
        .ok_or("two-session tree missing")?;
    check(sessions.len() == 2, "two sessions were not present")?;
    check(
        sessions
            .iter()
            .all(|s| s["nodes"][0]["text"] == "Hello world"),
        "a session has no hello",
    )?;
    let regions = [label_region(&sessions[0])?, label_region(&sessions[1])?];
    let (counts, outside) = ink(shot, before, &regions)?;
    eprintln!("before freeing: ink {counts:?} in the two labels, {outside} outside");
    check(
        counts.iter().all(|&n| n > 10),
        &format!("before freeing, ink in the two labels is {counts:?}; each must show its text"),
    )?;
    check(
        outside == 0,
        &format!("before freeing, {outside} content pixels lie outside both labels"),
    )?;
    check(
        after["sessions"].as_array().is_some_and(|s| s.len() == 1),
        "one session did not close",
    )?;
    check(
        after["sessions"][0] == sessions[1] && after["beforeFree"][1] == sessions[1],
        "the surviving session changed after freeing its neighbor",
    )?;
    let (counts, outside) = ink(after_shot, after, &[regions[1], regions[0]])?;
    eprintln!(
        "after freeing: ink {counts:?} in the survivor's and the freed label, {outside} outside"
    );
    check(
        counts[0] > 10,
        "after freeing, the survivor's label shows no text",
    )?;
    check(
        counts[1] == 0 && outside == 0,
        &format!(
            "after freeing, {} pixels remain in the freed label and {outside} elsewhere",
            counts[1]
        ),
    )
}

fn sample_launches(mut sample: impl FnMut(&str, usize) -> Result<f64>) -> Result<Value> {
    let (mut hello, mut reference) = ([0.; 10], [0.; 10]);
    for n in 0..10 {
        hello[n] = sample("hello", n)?;
        reference[n] = sample("reference", n)?;
    }
    let difference = std::array::from_fn(|n| hello[n] - reference[n]);
    Ok(
        json!({"hello": distribution(&hello), "reference": distribution(&reference),
        "difference": distribution(&difference),
        "boundary": BOUNDARY,
        "pairing": "hello then reference, ten process-cold pairs; difference is hello minus reference; spread is max minus min"}),
    )
}

#[test]
fn proxy_samples_are_interleaved_and_differences_are_paired() {
    let mut order = Vec::new();
    let reading = sample_launches(|app, n| {
        order.push((app.to_string(), n));
        Ok(if app == "hello" {
            n as f64
        } else {
            18. - n as f64
        })
    })
    .unwrap();
    let expected: Vec<_> = (0..10)
        .flat_map(|n| [("hello".into(), n), ("reference".into(), n)])
        .collect();
    assert_eq!(order, expected);
    assert_eq!(reading["hello"]["medianMs"], 4.5);
    assert_eq!(reading["reference"]["medianMs"], 13.5);
    assert_eq!(reading["hello"]["spreadMs"], 9.);
    assert_eq!(reading["reference"]["spreadMs"], 9.);
    assert_eq!(
        reading["difference"],
        json!({"samplesMs": [-18., -16., -14., -12., -10., -8., -6., -4., -2., 0.], "medianMs": -9., "spreadMs": 18.})
    );
}

/// What no check here qualifies, each with its reason; none of it is a pass.
fn unqualified() -> Value {
    json!([
        {"item": "presented_first_frame",
         "why": "launchProxy stops at the frame the system plans to show; a launch ratchet needs a device to observe the presented first frame"},
        {"item": "outside_url_open",
         "why": "the system asks a person to confirm an open from another process, and no driver here confirms system alerts; see platformLimits"},
        {"item": "cold_launch_by_url",
         "why": "a launch by URL arrives in scene(_:willConnectTo:options:) through connectionOptions.urlContexts; the cold checks pass the location as a launch argument, and a launch by simctl openurl waits on the same confirmation"},
    ])
}

fn suite() -> Result<Outcome> {
    build::prebuild(true)?;
    build::prebuild(false)?;
    let hello = product(false, true, true)?;
    let reference = product(true, true, true)?;
    let release = product(false, false, false)?;
    let empty = product(true, false, false)?;
    let mut device = Simulator::create()?;
    device.install(&hello)?;
    let mut cases = Vec::new();
    let (tree, pid) = device.launch(&hello, "hello.json", &[])?;
    named(
        "tree_label_frame_and_source_range",
        label_matches_scene(&tree),
        &mut cases,
    );
    let screenshot = presented_screenshot(&device, "hello.png")?;
    named(
        "presented_pixels_are_only_inside_the_label",
        pixels_inside_label(&screenshot, &tree),
        &mut cases,
    );
    device.stop(pid)?;
    url::qualifying(&mut device, &hello, &mut cases);
    let (two, pid) = device.launch(&hello, "two.json", &["--two", "--free-first"])?;
    let two_shot = presented_screenshot(&device, "two-before-free.png")?;
    device.free_first(&hello, "two.json")?;
    let after = device.tree(&hello, "after-two.json", pid)?;
    let after_shot = presented_screenshot(&device, "two-after-free.png")?;
    named(
        "two_hellos_present_and_freeing_one_preserves_the_other",
        two_sessions(&two, &two_shot, &after, &after_shot),
        &mut cases,
    );
    device.stop(pid)?;
    device.install(&reference)?;
    let (reference_tree, pid) = device.launch(&reference, "reference.json", &[])?;
    let reference_screenshot = presented_screenshot(&device, "reference.png")?;
    named(
        "platform_reference_has_the_same_label_geometry",
        check(
            reference_tree["sessions"][0]["nodes"][0]["frame"]
                == tree["sessions"][0]["nodes"][0]["frame"],
            "hand-built UIKit label has different geometry",
        ),
        &mut cases,
    );
    device.stop(pid)?;
    geometry::text_size(&mut device, &hello, &reference, &tree, &mut cases);
    // Reinstall hello last: both bundles declare the trial scheme.
    device.install(&hello)?;
    let launch_proxy = sample_launches(|app, n| {
        let product = if app == "hello" { &hello } else { &reference };
        let (tree, pid) = device.launch(product, &format!("{app}-cold-{n}.json"), &[])?;
        device.stop(pid)?;
        let ms = tree["launchProxyMs"]
            .as_f64()
            .ok_or("launch proxy missing")?;
        if !(ms.is_finite() && ms > 0.0 && tree["processStartUnix"].as_f64().unwrap_or(-1.) > 0.) {
            return Err("process start clock failed".into());
        }
        Ok(ms)
    })?;
    // The URL-confirmation cases reboot this device; bootstatus can finish under the boot curtain.
    // Capture presented app frames before those destructive platform-limit cases.
    let limits = url::outside_opens(&mut device, &hello, &mut cases);
    let mut evidence = json!({"cases": cases, "hello": release, "reference": empty,
        "platformLimits": limits,
        "unqualified": unqualified(),
        "overheadExecutableBytes": release.executable_bytes as i64 - empty.executable_bytes as i64,
        "overheadBundleBytes": release.bundle_bytes as i64 - empty.bundle_bytes as i64,
        "launchProxy": launch_proxy});
    let ratchet_result =
        ratchets::check(&mut evidence, &["hello", "reference"]).map_err(String::from);
    named(
        "size_ledger_and_applier_ratchets",
        ratchet_result,
        &mut cases,
    );
    evidence["cases"] = json!(cases);
    let evidence_path = root().join("target/skelios/evidence/qualification.json");
    fs::write(
        &evidence_path,
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    let mut artifacts = Vec::new();
    for path in [
        evidence_path,
        screenshot,
        two_shot,
        after_shot,
        reference_screenshot,
    ] {
        artifacts.push(artifact(&path)?);
    }
    Ok(qualification_outcome(evidence, artifacts))
}

#[test]
#[ignore = "simulator qualification runs outside the host gate"]
fn walking_skeleton_simulator_suite() {
    let started = Instant::now();
    let result = suite();
    let receipt = envelope("test", started, result);
    let bytes = serde_json::to_vec_pretty(&receipt).unwrap();
    let path = root().join("target/skelios/qualification-envelope.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    println!("{}", serde_json::to_string(&receipt).unwrap());
    assert_eq!(receipt.exit_code, 0, "simulator qualification refused");
}

#[path = "simulator/notes.rs"]
mod notes;

#[path = "simulator/fixtures.rs"]
mod fixtures;

#[test]
#[ignore = "The next piece checks the bar's accessibility as an outside process reads it through a UI test's accessibility snapshot."]
fn navigation_chrome_is_read_by_an_assistive_client() {
    panic!("pin navigation chrome accessibility on the platform before calling navigation done");
}

fn pixel_evidence(device: &Simulator, product: &Product, prefix: &str) -> Result<()> {
    for entry in fs::read_dir(device.documents(product)?).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path.file_name().unwrap().to_string_lossy();
        if name.starts_with("comparison-") && name.ends_with(".png") {
            fs::copy(
                &path,
                root()
                    .join("target/skelios/evidence")
                    .join(format!("{prefix}-{name}")),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
