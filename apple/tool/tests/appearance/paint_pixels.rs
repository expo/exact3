use super::source;
use exact_apple_tool::{
    build::{self, Options, Product},
    root, run,
    simulator::{simctl, Simulator},
    strings, Result,
};
use serde_json::Value;
use std::{
    fs,
    io::BufReader,
    path::Path,
    time::{Duration, Instant},
};

const SCREENSHOT_ATTEMPTS: usize = 16;
const OLD_PAINT_CUTOFF: Duration = Duration::from_secs(5);

struct Pixels {
    width: usize,
    height: usize,
    channels: usize,
    bytes: Vec<u8>,
}

impl Pixels {
    fn read(path: &Path) -> Result<Self> {
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut decoder = png::Decoder::new(BufReader::new(file));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut bytes).map_err(|e| e.to_string())?;
        let channels = match frame.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            other => return Err(format!("unexpected screenshot format {other:?}").into()),
        };
        Ok(Self {
            width: frame.width as usize,
            height: frame.height as usize,
            channels,
            bytes,
        })
    }

    fn rgb(&self, x: usize, y: usize) -> &[u8] {
        assert!(x < self.width && y < self.height);
        let offset = (y * self.width + x) * self.channels;
        &self.bytes[offset..offset + 3]
    }
}

fn capture(
    simulator: &mut Simulator,
    product: &Product,
    label: &str,
    args: &[&str],
) -> Result<(Value, Pixels)> {
    let docs = simulator.documents(product)?;
    let delayed = args
        .iter()
        .any(|arg| matches!(*arg, "delays-paint-frame" | "releases-paint-early"));
    let release_frame = docs.join("release-paint-frame");
    for name in [
        "appearance.json",
        "paint-committed.json",
        "release-paint-frame",
    ] {
        let file = docs.join(name);
        if file.exists() {
            fs::remove_file(file).map_err(|e| e.to_string())?;
        }
    }
    let pid = simulator.start(
        product,
        &[
            &[
                "--appearance-suite",
                "--paint-census",
                "--tree",
                "paint-committed.json",
            ],
            args,
        ]
        .concat(),
    )?;
    let result = (|| -> Result<_> {
        let row = simulator.tree_in(&docs, "appearance.json", pid)?;
        if !row["kinds"]["Plain"]["frame"].is_array() {
            return Err(format!("expected the paint fixture's Plain frame, read {row}").into());
        }
        // The tree records the commit. The screenshot confirms the paint.
        simulator.tree_in(&docs, "paint-committed.json", pid)?;
        let plain = Region::read(&row, "Plain");
        let path = root()
            .join("target/skelios/evidence")
            .join(format!("paint-{label}.png"));
        let path_arg = path.to_str().ok_or("paint screenshot path is not UTF-8")?;
        let start = Instant::now();
        let mut slowest = Duration::ZERO;
        let mut blank_capture = None;
        for attempt in 1..=SCREENSHOT_ATTEMPTS {
            let before = Instant::now();
            simctl(&["io", &simulator.id, "screenshot", path_arg])
                .map_err(|error| format!("{label}: screenshot {attempt} failed: {error}"))?;
            slowest = slowest.max(before.elapsed());
            let pixels = Pixels::read(&path)?;
            if plain.is_presented(&pixels) {
                if delayed && blank_capture.is_none() {
                    return Err(format!("{label}: paint appeared before a completed blank capture beyond the old cutoff").into());
                }
                eprintln!(
                    "{label}: Plain paint in {attempt} screenshots after {:?}, slowest {slowest:?}",
                    start.elapsed()
                );
                return Ok((row, pixels));
            }
            let elapsed = start.elapsed();
            if delayed && blank_capture.is_none() && elapsed >= OLD_PAINT_CUTOFF {
                fs::write(&release_frame, []).map_err(|error| error.to_string())?;
                blank_capture = Some(attempt);
                eprintln!(
                    "{label}: capture {attempt} was blank at {elapsed:?}; released the frame"
                );
            }
            if attempt < SCREENSHOT_ATTEMPTS {
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        Err(format!(
            "{label}: screenshot never showed the Plain fixture paint after {SCREENSHOT_ATTEMPTS} completed captures in {:?}, slowest {slowest:?}",
            start.elapsed()
        ).into())
    })();
    simulator.stop(pid)?;
    result
}

struct Region {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Region {
    fn is_presented(&self, pixels: &Pixels) -> bool {
        pixels.rgb(self.x + self.w / 2, self.y + self.h / 2) == [0x15, 0x3f, 0x6a]
    }

    fn read(record: &Value, label: &str) -> Self {
        let scale = record["scale"]
            .as_f64()
            .expect("no screen scale from fixture");
        let points = &record["kinds"][label]["frame"];
        let [x, y, w, h] = [0, 1, 2, 3].map(|i| {
            let p = points[i].as_f64().expect("no frame coordinate") * scale;
            assert!(
                p >= 1.0 && (p - p.round()).abs() < 0.001,
                "{label}: {points}"
            );
            p.round() as usize
        });
        Self { x, y, w, h }
    }
}

#[test]
fn a_blank_capture_has_no_plain_paint() {
    let plain = Region {
        x: 0,
        y: 0,
        w: 1,
        h: 1,
    };
    let mut pixels = Pixels {
        width: 1,
        height: 1,
        channels: 3,
        bytes: vec![0; 3],
    };
    assert!(
        !plain.is_presented(&pixels),
        "the blank launch frame escaped"
    );
    pixels.bytes.copy_from_slice(&[0x15, 0x3f, 0x6a]);
    assert!(plain.is_presented(&pixels));
}

fn on_corner_aa(
    x: f64,
    y: f64,
    region: &Region,
    radius: f64,
    border: f64,
    corner_bits: u8,
) -> bool {
    if radius == 0.0 {
        return false;
    }
    let right = x > region.w as f64 / 2.0;
    let bottom = y > region.h as f64 / 2.0;
    let bit = u8::from(right) + 2 * u8::from(bottom);
    if corner_bits & (1 << bit) == 0 {
        return false;
    }
    let x = if right { region.w as f64 - x } else { x };
    let y = if bottom { region.h as f64 - y } else { y };
    let curve = (x - radius).hypot(y - radius);
    // The masked border antialiases each side's diagonal cut separately.
    let join = border > 0.0
        && (radius - border..radius).contains(&curve)
        && (x - y).abs() <= std::f64::consts::FRAC_1_SQRT_2;
    x <= radius
        && y <= radius
        && (join
            || (curve - radius).abs() <= 1.0
            || (border > 0.0 && (curve - (radius - border)).abs() <= 1.0))
}

fn compare(masked: &(Value, Pixels), actual: &(Value, Pixels), publication: &str) -> Vec<String> {
    let mut failures = Vec::new();
    assert_eq!(masked.0["scale"], actual.0["scale"]);
    let scale = masked.0["scale"].as_f64().unwrap();
    for (label, radius, border, corners) in [
        ("Plain", 0.0, 0.0, 0),
        ("Circular", 12.0, 0.0, 15),
        ("Uniform border", 12.0, 2.0, 15),
        ("Two corners", 12.0, 0.0, 9),
        ("Separator", 0.0, 0.0, 0),
        ("Scaled radius", 24.0, 0.0, 15),
        ("Scaled uneven ring", 24.0, 0.0, 15),
        ("Rounded pill", 25.0, 0.0, 15),
        ("Bordered rounded pill", 25.0, 2.0, 15),
        ("Short pill", 16.0, 0.0, 15),
        ("Bordered short pill", 16.0, 2.0, 15),
        ("Circle", 22.0, 0.0, 15),
        ("Bordered circle", 22.0, 2.0, 15),
        ("Scaled circle", 22.0, 0.0, 15),
        ("Bordered scaled circle", 22.0, 2.0, 15),
        ("Overlapping square bands", 0.0, 0.0, 0),
    ] {
        let record = &masked.0["kinds"][label]["frame"];
        assert_eq!(record, &actual.0["kinds"][label]["frame"], "{label}");
        let region = Region::read(&masked.0, label);
        if label == "Overlapping square bands" {
            assert_eq!(region.h, (10.0 * scale) as usize, "{record}");
        }
        let centre = masked
            .1
            .rgb(region.x + region.w / 2, region.y + region.h / 2);
        assert_ne!(
            centre,
            masked.1.rgb(region.x - 1, region.y + region.h / 2),
            "{label} paint missing"
        );
        let mut max = 0;
        let mut different = 0;
        let mut defect = 0;
        // The short pill's outer curve meets the flat border nearly tangent to a pixel row.
        // UIKit and the masked path use different coverage there.
        let corner_delta = match (label, border > 0.0) {
            ("Bordered short pill", _) => 88,
            (_, true) => 80,
            (_, false) => 64,
        };
        for y in region.y - 1..=region.y + region.h {
            for x in region.x - 1..=region.x + region.w {
                let delta = masked
                    .1
                    .rgb(x, y)
                    .iter()
                    .zip(actual.1.rgb(x, y))
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                if delta == 0 {
                    continue;
                }
                max = max.max(delta);
                different += 1;
                let local_x = x as f64 + 0.5 - region.x as f64;
                let local_y = y as f64 + 0.5 - region.y as f64;
                if !on_corner_aa(
                    local_x,
                    local_y,
                    &region,
                    radius * scale,
                    border * scale,
                    corners,
                ) || delta > corner_delta
                {
                    defect += 1;
                }
            }
        }
        let result = format!("{publication} {label}: max channel delta {max}, {different} differing pixels, {defect} outside corner anti-aliasing tolerance");
        eprintln!("{result}");
        if defect > 0 {
            failures.push(result);
        }
    }
    failures
}

#[test]
#[ignore = "compares rendered native and masked box pixels on an owned simulator"]
fn simple_box_pixels_match_the_masked_path() -> Result<()> {
    let _lease = super::super::appearance_lease()?;
    super::super::hourly::catalogue(true)?;
    let mut device =
        Simulator::named_for_automation(&format!("paint-pixels-{}", std::process::id()))?;
    run(
        "xcrun",
        &strings(&["simctl", "ui", &device.id, "appearance", "light"]),
    )?;
    let source = source()?;
    let development = Options {
        simulator: true,
        development: true,
        reference: false,
    };
    let dev = build::build_app_from(development, "apple-appearance", &source)?;
    device.install(&dev)?;
    // A fresh simulator cannot show pixels from an earlier launch of this app.
    let Err(refusal) = capture(
        &mut device,
        &dev,
        "withheld-frame",
        &["--applier-seed", "withholds-paint-frame"],
    ) else {
        panic!("the withheld-frame fixture supplied Plain paint");
    };
    let refusal = refusal.to_string();
    assert!(
        refusal.starts_with(&format!(
            "withheld-frame: screenshot never showed the Plain fixture paint after {SCREENSHOT_ATTEMPTS} completed captures"
        )),
        "{refusal}"
    );
    eprintln!("{refusal}");
    let Err(refusal) = capture(
        &mut device,
        &dev,
        "early-frame",
        &["--applier-seed", "releases-paint-early"],
    ) else {
        panic!("the early frame escaped the completed-blank assertion");
    };
    assert!(
        refusal
            .to_string()
            .starts_with("early-frame: paint appeared before a completed blank capture"),
        "{refusal}"
    );
    eprintln!("{refusal}");
    capture(
        &mut device,
        &dev,
        "delayed-frame",
        &["--applier-seed", "delays-paint-frame"],
    )?;
    let masked = capture(
        &mut device,
        &dev,
        "masked",
        &["--applier-seed", "always-masks-paint"],
    )?;
    let actual = capture(&mut device, &dev, "development", &[])?;
    let flattened = capture(
        &mut device,
        &dev,
        "flattened",
        &["--applier-seed", "flattens-corners"],
    )?;
    let rejected = compare(&masked, &flattened, "flattened");
    let escaped_ring = capture(
        &mut device,
        &dev,
        "unmasked-scaled-ring",
        &["--applier-seed", "unmasks-scaled-ring"],
    )?;
    let overlapping_bands = capture(
        &mut device,
        &dev,
        "overlapping-bands",
        &["--applier-seed", "overlaps-opposite-border"],
    )?;
    let release = build::build_app_from(
        Options {
            development: false,
            ..development
        },
        "apple-appearance",
        &source,
    )?;
    device.install(&release)?;
    let published = capture(&mut device, &release, "release", &[])?;
    // Overwrite the paint product as a competing build could without the lease.
    let hover = build::build_app_from(
        development,
        "apple-appearance",
        &super::super::styled_hover_source()?,
    )?;
    assert_eq!(dev.bundle, hover.bundle);
    device.install(&dev)?;
    let Err(refusal) = capture(&mut device, &dev, "overwritten", &[]) else {
        panic!("the overwritten paint product supplied a paint census");
    };
    let refusal = refusal.to_string();
    assert!(
        refusal.contains("expected the paint fixture's Plain frame")
            && refusal.contains(r#""kinds":{}"#),
        "{refusal}"
    );
    eprintln!("hover overwrote the paint bundle: {refusal}");
    let mut failures = compare(&masked, &actual, "development");
    failures.extend(compare(&masked, &published, "release"));
    device.delete()?;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(rejected.len(), 13, "{rejected:?}");
    let rejected = compare(&masked, &escaped_ring, "unmasked ring");
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert!(rejected[0].starts_with("unmasked ring Scaled uneven ring:"));
    let rejected = compare(&masked, &overlapping_bands, "overlapping bands");
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert!(rejected[0].starts_with("overlapping bands Overlapping square bands:"));
    Ok(())
}

#[test]
#[ignore = "compares blurred and sharp Core Text glyphs on an owned simulator"]
fn foreground_blur_reaches_the_core_text_renderer() -> Result<()> {
    let source = root().join("apple/tool/tests/appearance/blur.contract");
    let options = Options {
        simulator: true,
        development: false,
        reference: false,
    };
    let product = build::build_app_from(options, "glyph-blur", &source)?;
    let mut device =
        Simulator::named_for_automation(&format!("glyph-blur-{}", std::process::id()))?;
    device.install(&product)?;
    let pid = device.start(&product, &[])?;
    let capture = tempfile::tempdir().map_err(|err| err.to_string())?;
    let path = capture.path().join("screen.png");
    let mut tones = [[0usize; 2]; 2];
    for _ in 0..SCREENSHOT_ATTEMPTS {
        simctl(&["io", &device.id, "screenshot", &path.to_string_lossy()])?;
        let image = Pixels::read(&path)?;
        tones = [[0; 2]; 2];
        for y in image.height / 3..image.height * 2 / 3 {
            for x in 0..image.width {
                let shade = image.rgb(x, y)[0];
                if shade < 224 {
                    tones[usize::from(x >= image.width / 2)][usize::from(shade >= 32)] += 1;
                }
            }
        }
        if tones[1][0] > 100 && tones[0][1] > 100 {
            break;
        }
    }
    device.stop(pid)?;
    let [blur, reference] = tones;
    assert!(reference[0] > 100, "sharp glyphs never appeared: {tones:?}");
    assert!(blur[1] > reference[1] * 2, "blurred edges: {tones:?}");
    Ok(())
}
