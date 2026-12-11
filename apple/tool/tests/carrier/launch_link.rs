use exact_apple_tool::{
    build::{self, Options},
    root, run, strings, Result,
};
use serde_json::json;
use std::{fs, path::Path};

fn observe(path: &Path, linked: bool, bytes: u64) -> Result<Vec<String>> {
    let commands = run("xcrun", &strings(&["otool", "-L", path.to_str().unwrap()]))?;
    let found = commands.contains("/SafariServices.framework/SafariServices ");
    let mut failures = Vec::new();
    // dyld refuses a launched executable without LC_UUID, on a phone as in the simulator.
    let uuid = run("xcrun", &strings(&["otool", "-l", path.to_str().unwrap()]))?;
    if !uuid.lines().any(|line| line.trim() == "cmd LC_UUID") {
        failures.push("no LC_UUID, so dyld refuses to launch it; link without -no_uuid".into());
    }
    if found != linked {
        failures.push(format!("SafariServices load command: expected {linked}, found {found}; correct apple.launchLink"));
    }
    let now = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if now > bytes {
        failures.push(format!(
            "executable grew by {} bytes; remove the launch link's file-byte cost",
            now - bytes
        ));
    }
    Ok(failures)
}
/// The same executable with its LC_UUID load command removed, as `-no_uuid` links it.
/// An executable that already lacks one is returned unchanged.
fn without_uuid(bytes: &[u8]) -> Vec<u8> {
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let mut out = bytes.to_vec();
    let (count, size) = (word(bytes, 16), command_bytes(bytes) as usize);
    let mut at = 32;
    for _ in 0..count {
        let length = word(bytes, at + 4) as usize;
        if word(bytes, at) == 0x1b {
            out.copy_within(at + length..32 + size, at);
            out[32 + size - length..32 + size].fill(0);
            out[16..20].copy_from_slice(&(count - 1).to_le_bytes());
            out[20..24].copy_from_slice(&((size - length) as u32).to_le_bytes());
            return out;
        }
        at += length;
    }
    out
}
fn command_bytes(bytes: &[u8]) -> u32 {
    assert_eq!(
        &bytes[..4],
        &[0xcf, 0xfa, 0xed, 0xfe],
        "expected arm64 Mach-O"
    );
    u32::from_le_bytes(bytes[20..24].try_into().unwrap())
}

fn message_send_binding_error(path: &Path) -> Result<Option<String>> {
    let fixups = run(
        "xcrun",
        &strings(&["dyld_info", "-fixups", path.to_str().unwrap()]),
    )?;
    let slots = fixups
        .lines()
        .filter(|line| {
            let mut columns = line.split_whitespace();
            columns.next() == Some("__DATA_CONST")
                && columns.next() == Some("__got")
                && columns.last() == Some("libobjc/_objc_msgSend")
        })
        .count();
    Ok((slots != 1).then(|| format!("expected one _objc_msgSend GOT slot, found {slots}")))
}

fn refuse_duplicate_message_send_binding(out: &Path) -> Result<()> {
    // This arm64 simulator Mach-O binds _objc_msgSend in two distinct __got slots.
    let fixture = root().join("apple/tool/tests/carrier/duplicate-message-send.macho.zip");
    run(
        "/usr/bin/unzip",
        &strings(&["-o", fixture.to_str().unwrap(), "-d", out.to_str().unwrap()]),
    )?;
    let seed = out.join("duplicate-message-send.macho");
    let error =
        message_send_binding_error(&seed)?.expect("duplicate _objc_msgSend bind must be refused");
    assert_eq!(error, "expected one _objc_msgSend GOT slot, found 2");
    eprintln!("selector seed refused: {error}");
    Ok(())
}

#[test]
#[ignore = "links device and simulator products; runs with the hourly carrier byte checks"]
fn launch_link_products() -> Result<()> {
    let _build_lock = super::byte_build_lock();
    let out = root().join("target/launch-link");
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    refuse_duplicate_message_send_binding(&out)?;
    let mut failures = Vec::new();
    let mut readings = Vec::new();
    let simulator_only = std::env::var_os("EXACT_TEST_LAUNCH_LINK_SIMULATOR_ONLY").is_some();
    for simulator in [false, true]
        .into_iter()
        .filter(|simulator| *simulator || !simulator_only)
    {
        crate::hourly::catalogue(simulator)?;
        for app in ["hello", "notes"] {
            let options = Options {
                simulator,
                development: false,
                reference: false,
            };
            let name = format!("{}-{app}", if simulator { "simulator" } else { "device" });
            let linked = build::build_app(options, app)?;
            let linked_bytes = fs::read(&linked.executable).map_err(|e| e.to_string())?;
            let link_map = linked.bundle.parent().unwrap().join("link.map");
            let linked_map = fs::read(&link_map).map_err(|e| e.to_string())?;
            let linked_path = out.join(format!("{name}.linked"));
            fs::write(&linked_path, &linked_bytes).map_err(|e| e.to_string())?;
            let fixture = out.join(format!("fixture-{app}"));
            fs::create_dir_all(&fixture).map_err(|e| e.to_string())?;
            run(
                "/bin/cp",
                &strings(&[
                    "-R",
                    root().join(format!("apps/{app}/.")).to_str().unwrap(),
                    fixture.to_str().unwrap(),
                ]),
            )?;
            let manifest_path = fixture.join("app.json");
            let mut manifest: serde_json::Value =
                serde_json::from_slice(&fs::read(&manifest_path).map_err(|e| e.to_string())?)
                    .unwrap();
            manifest["apple"] = json!({"launchLink": false});
            fs::write(&manifest_path, manifest.to_string()).map_err(|e| e.to_string())?;
            let plain = build::build_app_from(options, app, &fixture.join("app.contract"))?;
            assert_eq!(
                linked.ledger, plain.ledger,
                "{name}: the launch link changes attributed code or resources"
            );
            let plain_bytes = fs::read(&plain.executable).map_err(|e| e.to_string())?;
            let plain_path = out.join(format!("{name}.opted-out"));
            fs::write(&plain_path, &plain_bytes).map_err(|e| e.to_string())?;
            let expected_linked = !simulator;
            for error in observe(&linked_path, expected_linked, plain.executable_bytes)?
                .into_iter()
                .chain(observe(&plain_path, false, plain.executable_bytes)?)
            {
                failures.push(format!("{name}: {error}"));
            }
            let header_delta =
                command_bytes(&linked_bytes) as i64 - command_bytes(&plain_bytes) as i64;
            let expected_delta = if expected_linked { 96 } else { 0 };
            if header_delta != expected_delta {
                failures.push(format!(
                    "{name}: load-command bytes changed by {header_delta}, expected {expected_delta}"
                ));
            }
            // The opted-out executable is a real omitted-default mutation, read by the same check.
            assert!(observe(&plain_path, true, plain.executable_bytes)?
                .iter()
                .any(|e| e.contains("load command")));
            if expected_linked {
                assert!(observe(&linked_path, false, linked.executable_bytes)?
                    .iter()
                    .any(|e| e.contains("load command")));
            }
            let unnamed = out.join(format!("{name}.uuid-free-seed"));
            fs::write(&unnamed, without_uuid(&linked_bytes)).map_err(|e| e.to_string())?;
            assert!(observe(&unnamed, true, linked.executable_bytes)?
                .iter()
                .any(|e| e.contains("LC_UUID")));
            let seed = out.join(format!("{name}.one-byte-seed"));
            let mut growth = linked_bytes.clone();
            growth.resize(plain_bytes.len() + 1, 0);
            fs::write(&seed, growth).map_err(|e| e.to_string())?;
            assert!(observe(&seed, true, plain.executable_bytes)?
                .iter()
                .any(|e| e.contains("grew by 1 bytes")));
            manifest["apple"]["launchLink"] = true.into();
            fs::write(&manifest_path, manifest.to_string()).map_err(|e| e.to_string())?;
            let explicit = build::build_app_from(options, app, &fixture.join("app.contract"))?;
            let explicit_bytes = fs::read(&explicit.executable).map_err(|e| e.to_string())?;
            if simulator && app == "notes" {
                for (selection, path) in [
                    ("default", linked_path.as_path()),
                    ("opt-out", plain_path.as_path()),
                    ("explicit true", explicit.executable.as_path()),
                ] {
                    if let Some(error) = message_send_binding_error(path)? {
                        failures.push(format!("{name} {selection}: {error}"));
                    }
                }
            }
            if explicit_bytes != linked_bytes {
                let offset = linked_bytes
                    .iter()
                    .zip(&explicit_bytes)
                    .position(|(default, explicit)| default != explicit)
                    .unwrap_or(linked_bytes.len().min(explicit_bytes.len()));
                fs::write(out.join(format!("{name}.explicit")), explicit_bytes)
                    .map_err(|e| e.to_string())?;
                fs::write(out.join(format!("{name}.linked.map")), linked_map)
                    .map_err(|e| e.to_string())?;
                fs::copy(link_map, out.join(format!("{name}.explicit.map")))
                    .map_err(|e| e.to_string())?;
                failures.push(format!(
                    "{name}: explicit true differs from the default at byte {offset:#x}. Compare the executables and maps in target/launch-link."
                ));
            }
            let reading = json!({"product":name,"linked":linked.executable_bytes,"opted_out":plain.executable_bytes,
                "file_delta":linked.executable_bytes as i64 - plain.executable_bytes as i64,"load_command_delta":header_delta,"linked_ledger":linked.ledger,"opted_out_ledger":plain.ledger});
            eprintln!(
                "{name}: linked {}, opted out {}, load commands +{header_delta}, file bytes {:+}",
                linked.executable_bytes,
                plain.executable_bytes,
                linked.executable_bytes as i64 - plain.executable_bytes as i64
            );
            readings.push(reading);
        }
    }
    fs::write(
        out.join("readings.json"),
        serde_json::to_vec_pretty(&readings).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}
