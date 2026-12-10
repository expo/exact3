use super::*;
use std::io::BufReader;

fn check_list_mount(device: &mut Simulator) -> Result<()> {
    let server = network::Server::start();
    let source = root().join("target/image-mount-source");
    fs::create_dir_all(&source).unwrap();
    fs::copy(
        root().join("apps/apple-images/app.json"),
        source.join("app.json"),
    )
    .unwrap();
    let fixture = include_str!("mount.contract");
    fs::write(
        source.join("app.contract"),
        fixture.replace("http://127.0.0.1:1", &server.base),
    )
    .unwrap();
    let product = build::build_app_from(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "apple-images",
        &source.join("app.contract"),
    )?;
    {
        device.install(&product)?;
        let report = device.documents(&product)?.join("image-mount.json");
        for seed in ["control", "image-requests-before-frame"] {
            let _ = fs::remove_file(&report);
            let pid = device.start(
                &product,
                &["--image-suite", "--image-mount", "--applier-seed", seed],
            )?;
            let row = image_report(device, pid, &report, seed)?;
            let count = server.counts.lock().unwrap().clone();
            server.counts.lock().unwrap().clear();
            let evidence = root().join(format!("target/image-mount-{seed}.json"));
            fs::write(
                evidence,
                serde_json::to_vec_pretty(&serde_json::json!({"observation":row,"requests":count}))
                    .unwrap(),
            )
            .unwrap();
            assert!(row["error"].is_null(), "{seed}: {row}");
            let first = &row["first"];
            let scroll = &row["scroll"];
            let first_rows = first["mounted"].as_array().unwrap();
            assert_eq!(first_rows.len(), 20, "{seed} mounted rows");
            assert_eq!(first["created"], 20, "{seed} created views");
            assert_eq!(first["removed"], 0, "{seed} retired views on first mount");
            assert!(scroll["created"].as_u64().unwrap() > 0, "{seed}: {row}");
            let first_visible = first["visible"].as_array().unwrap();
            let scroll_visible = scroll["visible"].as_array().unwrap();
            assert_eq!(first_visible.len(), 10);
            assert_eq!(scroll_visible.len(), 10);
            assert!(scroll_visible
                .iter()
                .all(|url| !first_visible.contains(url)));
            for (name, leg) in [("first", first), ("scroll", scroll)] {
                eprintln!(
                    "{seed} {name}: {} created, {} removed, {} demands, {} cancellations, {} ms",
                    leg["created"],
                    leg["removed"],
                    leg["demands"],
                    leg["cancelled"],
                    leg["elapsedMs"]
                );
                let created = leg["created"].as_u64().unwrap();
                if seed == "control" {
                    assert_eq!(leg["demands"], created, "{name}: redundant demand");
                    assert_eq!(leg["cancelled"], 0, "{name}: cancelled a sized demand");
                } else {
                    assert_eq!(leg["demands"], created * 2, "{name}: seed escaped");
                    assert_eq!(leg["cancelled"], created, "{name}: seed escaped");
                    let replacements = leg["replacements"].as_array().unwrap();
                    assert_eq!(replacements.len() as u64, created);
                    for demand in replacements {
                        let pair = |field: &str| {
                            let values = &demand[field];
                            [values[0].as_f64().unwrap(), values[1].as_f64().unwrap()]
                        };
                        let to = pair("to");
                        let scale = to[0] / 40.;
                        assert_eq!(pair("from"), [512. * scale; 2]);
                        assert_eq!(to, [40. * scale, 20. * scale]);
                    }
                }
            }
            if seed == "control" {
                for url in first_rows
                    .iter()
                    .chain(scroll["mounted"].as_array().unwrap())
                {
                    let path = url.as_str().unwrap().strip_prefix(&server.base).unwrap();
                    assert_eq!(count[path], 1, "request count at {path}");
                }
            }
        }
    }
    let release = build::build_app_from(
        Options {
            simulator: true,
            development: false,
            reference: false,
        },
        "apple-images",
        &source.join("app.contract"),
    )?;
    device.install(&release)?;
    let pid = device.start(&release, &[])?;
    let result = release_mount(device, &server);
    device.stop(pid)?;
    result
}

fn release_mount(device: &Simulator, server: &network::Server) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    let name = "image-mount-release.png";
    fs::create_dir_all(root().join("target/skelios/evidence")).unwrap();
    while Instant::now() < until {
        let arrived = {
            let counts = server.counts.lock().unwrap();
            (0..20).all(|i| counts.contains_key(&format!("/mount/{i}/fast")))
        };
        if arrived {
            let screenshot = device.screenshot(name)?;
            if presented_image_scanlines(&screenshot)? >= 600 {
                let counts = server.counts.lock().unwrap();
                let requests = (0..20)
                    .map(|i| counts[&format!("/mount/{i}/fast")])
                    .collect::<Vec<_>>();
                assert_eq!(requests, [1; 20], "release initial requests");
                eprintln!("release first mount: 10 visible rows, requests={requests:?}");
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("the release image list did not present ten 20-point rows at 3x".into())
}

fn presented_image_scanlines(path: &std::path::Path) -> Result<usize> {
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader
        .next_frame(&mut pixels)
        .map_err(|error| error.to_string())?;
    let channels = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return Err("the screenshot must have RGB pixels".into()),
    };
    Ok(pixels[..info.buffer_size()]
        .chunks_exact(info.line_size)
        .filter(|line| {
            line.chunks_exact(channels)
                .filter(|pixel| pixel[0] >= 220 && pixel[1] <= 20 && pixel[2] <= 20)
                .count()
                >= 30
        })
        .count())
}

#[test]
#[ignore = "builds and presents the image product on a dedicated simulator"]
fn image_product_compares_uikit_data_replacement_retirement_and_cached_revision() -> Result<()> {
    crate::hourly::catalogue(true)?;
    let server = network::Server::start();
    let source = root().join("target/image-product-source");
    fs::create_dir_all(source.join("assets")).unwrap();
    let template = fs::read_to_string(root().join("apps/apple-images/app.contract")).unwrap();
    assert_eq!(
        template.matches("http://127.0.0.1:1").count(),
        4,
        "restore the fixture's four image/data endpoints"
    );
    fs::write(
        source.join("app.contract"),
        template.replace("http://127.0.0.1:1", &server.base),
    )
    .unwrap();
    fs::copy(
        root().join("apps/apple-images/app.json"),
        source.join("app.json"),
    )
    .unwrap();
    fs::copy(
        root().join("apps/apple-images/assets/sample.png"),
        source.join("assets/sample.png"),
    )
    .unwrap();
    fs::write(
        source.join("assets/reference-large.png"),
        network::png(4000, 2000),
    )
    .unwrap();
    fs::write(
        source.join("assets/reference-small.png"),
        network::png(40, 20),
    )
    .unwrap();
    fs::write(
        source.join("assets/image-schema.json"),
        serde_json::to_vec(&super::schema::cases()).unwrap(),
    )
    .unwrap();
    let product = build::build_app_from(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "apple-images",
        &source.join("app.contract"),
    )?;
    let mut device = Simulator::named(&format!("image-product-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        device.install(&product)?;
        let mut observations = vec![];
        for (seed, refusal) in [
            ("control", ""),
            ("image-retired-view", "retired-image-view"),
            ("image-stale-response", "product-stale-reply"),
            ("image-cache-over-budget", "decoded-cache-bound"),
        ] {
            let docs = device.documents(&product)?;
            let report = docs.join("image-product.json");
            if report.exists() {
                fs::remove_file(&report).unwrap();
            }
            let pid = device.start(&product, &["--image-suite", "--applier-seed", seed])?;
            let row = device.tree(&product, "image-product.json", pid)?;
            device.stop(pid)?;
            let out = root().join("target/image-product");
            fs::create_dir_all(&out).unwrap();
            fs::write(out.join(format!("{seed}.json")), serde_json::to_vec_pretty(&serde_json::json!({"observation":row,"requests":*server.counts.lock().unwrap()})).unwrap()).unwrap();
            let failures = row["failures"]
                .as_array()
                .ok_or("product report has no failures array")?;
            if refusal.is_empty() {
                assert!(
                    failures.is_empty(),
                    "product failures: {failures:?}; cached {}",
                    row["cached"]
                );
                assert_eq!(row["comparisons"], 12);
                assert!(row["schemaComparisons"].as_u64().unwrap() >= 44);
                assert_eq!(row["cached"]["configured"].as_array().unwrap().len(), 12);
                assert!(
                    row["refusal"].as_str().unwrap().is_empty(),
                    "product failures: {failures:?}; cached {}",
                    row["cached"]
                );
            } else {
                assert!(
                    failures
                        .iter()
                        .any(|f| f.as_str().is_some_and(|f| f.contains(refusal))),
                    "seed {seed} escaped: {row}"
                );
            }
            eprintln!(
                "image product {seed}: {} comparisons, failures {failures:?}, cached {} ms",
                row["comparisons"], row["cached"]["milliseconds"]
            );
            observations.push(serde_json::json!({"seed":seed,"observation":row}));
        }
        assert!(
            server
                .counts
                .lock()
                .unwrap()
                .get("/rows")
                .copied()
                .unwrap_or(0)
                > 0,
            "the product must receive real row data"
        );
        fs::create_dir_all(root().join("target/image-product")).unwrap();
        fs::write(
            root().join("target/image-product/readbacks.json"),
            serde_json::to_vec_pretty(&observations).unwrap(),
        )
        .unwrap();
        check_list_mount(&mut device)
    })();
    let deleted = device.delete();
    result?;
    deleted
}
