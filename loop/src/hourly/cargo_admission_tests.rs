use super::super::{artifacts::Guard, commands_for, Dispatch};
use crate::{
    tests::Repo,
    units::{Platform, Units},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const CARRIER_PACKAGE: &str =
    "[package]\nname = \"exact-carrier\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n";

#[test]
fn verifier_can_build_the_carrier_for_an_app_outside_the_checkout() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(workspace, None).unwrap();
    let commands = commands_for(&units, Platform::Macos);
    let layout = Dispatch::new(&units, &commands);
    let row = commands
        .iter()
        .position(|command| command.units.iter().any(|id| id == "session-verify-ignored"))
        .expect("the hourly verifier");
    assert!(layout.jobs[row].exclusive.iter().any(|r| r == "cache:carrier"));
    assert!(layout.targets[row].is_some());

    let repo = Repo::new();
    let app = Repo::new();
    let carrier = ".exact/carrier/0123456789abcdef";
    let manifest = app.directory.path().join(carrier).join("Cargo.toml");
    app.write(&format!("{carrier}/Cargo.toml"), &format!("{CARRIER_PACKAGE}\n[workspace]\n"));
    app.write(&format!("{carrier}/src/main.rs"), "fn main() {}\n");
    let mut guard = Guard::new(repo.directory.path(), repo.cache.path(), true, 1).unwrap();
    guard.own_target(&repo.directory.path().join("target/hourly/verify"));
    let target = app.directory.path().join(".exact/carrier/target");
    let sibling = app.directory.path().join(".exact/carrier/other");
    let wrong_manifest = repo.directory.path().join("Cargo.toml");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut failures = Vec::new();
    for (reserved, manifest, target, admitted) in [
        (true, &manifest, &target, true),
        (false, &manifest, &target, false),
        (true, &wrong_manifest, &target, false),
        (true, &manifest, &sibling, false),
    ] {
        let resources = if reserved { layout.jobs[row].exclusive.as_slice() } else { &[] };
        guard.reserve_caches(None, resources);
        let output = guard.shell(
            &format!(
                "env -u CARGO_TARGET_DIR cargo build --offline --quiet --manifest-path '{}' --target-dir '{}'",
                manifest.display(), target.display(),
            ),
            deadline,
        ).unwrap();
        if if admitted {
            !output.success
        } else {
            output.code != Some(125) || !output.log.contains("private-target-override")
        } {
            failures.push(format!(
                "reserved={reserved} manifest={manifest:?} target={target:?}: {}",
                output.log
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// Each row uses its loaded declarations and the dispatcher target decision. Cargo help
// keeps the check on argument admission while the catalogue and carrier tests compile.
#[test]
fn cargo_output_selectors_used_by_hourly_rows_are_admitted() {
    use super::super::{artifacts, unit_for};

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(workspace, None).unwrap();
    let schedules = [Platform::Macos, Platform::Linux].map(|platform| {
        let commands = commands_for(&units, platform);
        let layout = Dispatch::new(&units, &commands);
        (commands, layout)
    });
    let repo = Repo::new();
    let external = Repo::new();
    let external_root = external.directory.path().canonicalize().unwrap();
    for fixture in [&repo, &external] {
        fixture.write("apple/tool/release.toml", "[profile.release]\nopt-level = 1\n");
        for kind in ["carrier", "drawing"] {
            fixture.write(&format!(".exact/{kind}/0123456789abcdef/Cargo.toml"), CARRIER_PACKAGE);
            fixture.write(&format!(".exact/{kind}/1123456789abcdef/Cargo.toml"), "");
            fixture.write(
                &format!(".exact/{kind}/2123456789abcdef/Cargo.toml"),
                "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\n[[bin]]\nname = \"exact-carrier\"\n",
            );
        }
    }
    repo.write("override.toml", "[build]\ntarget-dir = 'other'\n");
    repo.write("target/toolchain-seeds/src/.keep", "");
    repo.write("target/linking-control/.keep", "");
    repo.write("trials/vectors/.keep", "");
    let cases: &[(&[&str], &str, i32)] = &[
        (
            &["apple-tool-publish-device", "apple-tool-publish-simulator", "apple-tool-catalogue-inputs-ignored", "apple-tool-compile-products-ignored-subset"],
            r#"cargo rustc --help --target-dir target/skelios/catalogue-build/device/key/rust --config apple/tool/release.toml --config "build.rustflags=['--cfg','exact_vectors']""#,
            0,
        ),
        (
            &["apple-tool-catalogue-inputs-ignored"],
            r#"cargo rustc --help --target-dir target/skelios/catalogue-loader-probe/build/key/rust --config apple/tool/release.toml --config 'build.build-dir="target/skelios/catalogue-loader-probe/build/key/rust"'"#,
            0,
        ),
        (
            &["apple-tool-publish-resident", "apple-tool-build-record", "apple-tool-resident-sources-lib-ignored", "session-ios-app-calls"],
            r#"cargo rustc --help --target-dir target/skelios/rust --config apple/tool/release.toml --config "build.rustflags=['--cfg','exact_resident']""#,
            0,
        ),
        (
            &["apple-tool-catalogue-reuse-ignored", "apple-tool-product-paths-ignored"],
            r#"cd "$fixture" && CARGO_TARGET_DIR="$fixture/target" EXACT_HOURLY_PRIVATE_TARGET="$fixture/target" cargo test --help --no-run"#,
            0,
        ),
        (
            &["apple-tool-catalogue-reuse-ignored", "apple-tool-product-paths-ignored"],
            r#"cd "$fixture" && CARGO_TARGET_DIR="$fixture/target" EXACT_HOURLY_PRIVATE_TARGET="$fixture/target" EXACT_HOURLY_NATIVE_CACHE=1 cargo rustc --help --target-dir=target/skelios/catalogue-build/device/key/rust --config apple/tool/release.toml"#,
            0,
        ),
        (
            &["apple-tool-full", "apple-tool-subset", "apple-tool-catalogue-inputs-ignored"],
            r#"cargo rustc --help --manifest-path "$CARGO_TARGET_DIR/catalogue-fixture/Cargo.toml" --target-dir "$CARGO_TARGET_DIR/catalogue-fixture/own" --config "build.build-dir='$CARGO_TARGET_DIR/catalogue-fixture/outside'""#,
            0,
        ),
        (
            &["apple-tool-full", "apple-tool-subset"],
            r#"cargo metadata --help --config override.toml"#,
            125,
        ),
        (
            &["apple-tool-ratchets-ignored", "target-release-examples-input-check"],
            r#"cargo rustc --help --config apple/tool/release.toml"#,
            0,
        ),
        (
            &["apple-tool-carrier-ignored", "apple-tool-publish-device"],
            r#"cargo rustc --help --target-dir target/carrier/host"#,
            0,
        ),
        (
            &["apple-tool-publish-device"],
            r#"cargo build --help --target-dir .exact/carrier/target"#,
            0,
        ),
        (
            &["session-verify-ignored", "engine-carrier-built-ignored", "session-calls-cli-ignored", "session-calls-cli-lib-ignored"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --manifest-path "$fixture/.exact/carrier/0123456789abcdef/Cargo.toml" --target-dir "$fixture/.exact/carrier/target""#,
            0,
        ),
        (
            &["apple-tool-publish-device"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --manifest-path "$fixture/.exact/carrier/0123456789abcdef/Cargo.toml" --target-dir "$fixture/.exact/carrier/target""#,
            125,
        ),
        (
            &["session-verify-ignored"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --manifest-path "$fixture/.exact/carrier/1123456789abcdef/Cargo.toml" --target-dir "$fixture/.exact/carrier/target""#,
            125,
        ),
        (
            &["session-verify-ignored"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --manifest-path "$fixture/.exact/carrier/2123456789abcdef/Cargo.toml" --target-dir "$fixture/.exact/carrier/target""#,
            125,
        ),
        (
            &["session-ios-app-calls"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --target-dir .exact/carrier/target --manifest-path .exact/carrier/0123456789abcdef/Cargo.toml"#,
            0,
        ),
        (
            &["session-ios-resident-canvas", "session-ios-canvas-accent", "session-ios-canvas-composition", "session-ios-caltrain-home-coverage", "apple-tool-recorded-canvas"],
            r#"cargo build --help --target-dir "${EXACT_HOURLY_PRODUCTS%/*}/rust-canvas-product" --config apple/tool/release.toml --config "build.rustflags=['--cfg','exact_canvas_draw']""#,
            0,
        ),
        (
            &["session-verify-ignored", "session-ios-resident-canvas", "session-ios-canvas-composition", "apple-tool-recorded-canvas"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --config "build.rustflags=['--cfg','exact_canvas_draw']" --manifest-path "$fixture/.exact/drawing/0123456789abcdef/Cargo.toml" --target-dir "$fixture/.exact/drawing/target""#,
            0,
        ),
        (
            &["apple-tool-publish-device"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --manifest-path "$fixture/.exact/drawing/0123456789abcdef/Cargo.toml" --target-dir "$fixture/.exact/drawing/target""#,
            125,
        ),
        (
            &["session-verify-ignored"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --manifest-path "$fixture/.exact/drawing/1123456789abcdef/Cargo.toml" --target-dir "$fixture/.exact/drawing/target""#,
            125,
        ),
        (
            &["session-verify-ignored"],
            r#"env -u CARGO_TARGET_DIR cargo build --help --manifest-path "$fixture/.exact/drawing/2123456789abcdef/Cargo.toml" --target-dir "$fixture/.exact/drawing/target""#,
            125,
        ),
        (
            &["engine-interim-linking-ignored"],
            r#"cargo build --help --release --config 'profile.release.lto="fat"' --config 'profile.release.opt-level="z"' --config profile.release.strip=false --config profile.release.package.exact-kernel.opt-level=3"#,
            0,
        ),
        (
            &["engine-interim-linking-ignored"],
            r#"cd target/linking-control && CARGO_TARGET_DIR="$EXACT_HOURLY_PRIVATE_TARGET" cargo build --help --release --config 'profile.release.lto="fat"'"#,
            0,
        ),
        (
            &["engine-interim-linking-ignored"],
            r#"cd target/linking-control && CARGO_TARGET_DIR="$PWD/target" cargo build --help --release --config 'profile.release.lto="fat"'"#,
            125,
        ),
        (
            &["copied/contract.toml#copy[10]"],
            "cargo test --help --locked --config profile.dev.package.exact-forma.opt-level=3",
            0,
        ),
        (
            &["store-files", "store-web"],
            "cargo test --help --config profile.dev.package.exact-store-files.opt-level=2 --config profile.dev.package.exact-store-faults.opt-level=2",
            0,
        ),
        (
            &["session-build-why-standalone"],
            "cargo build --help --target-dir target",
            0,
        ),
        (
            &["web-caltrain-home", "static-web-lib-ignored-subset", "session-build-why-style-selection"],
            r#"CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target/web-bake}" cargo build --help --target wasm32-unknown-unknown --manifest-path "$fixture/Cargo.toml""#,
            0,
        ),
        (
            &["copied/web.toml#copy[0]", "copied/web.toml#copy[11]", "copied/web.toml#copy[12]", "copied/web.toml#copy[14]", "copied/web.toml#copy[15]", "copied/web.toml#copy[17]", "copied/web.toml#copy[21]", "copied/web.toml#copy[24]", "copied/web.toml#copy[25]", "copied/web.toml#copy[26]"],
            r#"CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/web-js-modules/target-motion" cargo build --help --manifest-path "$fixture/Cargo.toml" --config 'target.wasm32-unknown-unknown.rustflags=["--remap-path-prefix=.=exact3"]'"#,
            0,
        ),
        (
            &["copied/web.toml#copy[0]", "copied/web.toml#copy[11]", "copied/web.toml#copy[21]"],
            r#"CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/web-js-modules/target" cargo build --help --manifest-path "$fixture/Cargo.toml" --config 'target.wasm32-unknown-unknown.rustflags=["--remap-path-prefix=.=exact3"]'"#,
            0,
        ),
        (
            &["tools", "copied/web.toml#copy[11]"],
            "cargo build --help --target-dir target/exact-filesystem-tool",
            0,
        ),
        (
            &["web-caltrain-home"],
            r#"export CARGO_TARGET_DIR="$PWD/target/caltrain-drawers/app"; cd "$fixture" && cargo build --help --release --target wasm32-unknown-unknown"#,
            0,
        ),
        (
            &["web-route-requests-launch"],
            r#"CARGO_TARGET_DIR="$PWD/target/route-requests-control" cargo test --help"#,
            0,
        ),
        (
            &["web-route-model-hourly"],
            r#"CARGO_TARGET_DIR="$PWD/target" cargo test --help"#,
            0,
        ),
        (
            &["web-route-model-hourly"],
            r#"cd "$fixture" && CARGO_TARGET_DIR="$fixture/build" cargo test --help"#,
            0,
        ),
        (
            &["copied/runner.toml#copy[5].verification[1]", "copied/semantics.toml#copy[0]", "copied/semantics.toml#check[1]"],
            r#"CARGO_TARGET_DIR="$PWD/target/vm-extract.fixture/target" cargo build --help"#,
            0,
        ),
        (
            &["toolchain-seeds"],
            r#"cd target/toolchain-seeds/src && cargo build --help --target-dir ../target"#,
            0,
        ),
        (
            &["python3-toolchain-pack-py-hourly"],
            r#"cargo build --help --locked --release --target-dir "$PWD/target" --config 'target.x86_64-unknown-linux-musl.linker="rust-lld"'"#,
            0,
        ),
        (
            &["vectors-trial", "cd-trials-vectors-bun-simulator-mjs"],
            r#"cd trials/vectors && CARGO_TARGET_DIR="$PWD/target" cargo build --help --manifest-path "$PWD/Cargo.toml" --target-dir "$PWD/target""#,
            0,
        ),
    ];
    let mut failures = Vec::new();
    let mut checked = 0;
    for &(rows, invocation, expected) in cases {
        for &row in rows {
            checked += 1;
            let Some((command, job, target)) = schedules.iter().find_map(|(commands, layout)| {
                let i =
                    commands.iter().position(|command| command.units.iter().any(|id| id == row))?;
                Some((&commands[i], &layout.jobs[i], &layout.targets[i]))
            }) else {
                failures.push((row, "missing hourly row".into()));
                continue;
            };
            let unit = unit_for(&units, command).unwrap();
            let declared = unit.builds.is_some() && !artifacts::undeclared(unit);
            let root = repo.directory.path();
            let output = Guard::new(root, repo.cache.path(), declared, 1).and_then(|mut guard| {
                if let Some(target) = target {
                    guard.own_target(&root.join("target/hourly").join(target));
                }
                guard.shared_build_directory = job.exclusive.iter().any(|r| r == "build-directory");
                guard.reserve_caches(Some(unit), &job.exclusive);
                guard.shell(
                    &format!("fixture='{}'; {invocation}", external_root.display()),
                    Instant::now() + Duration::from_secs(30),
                )
            });
            let problem = match output {
                Ok(output) if output.timed_out => "command timed out after 30 s".into(),
                Ok(output)
                    if output.code == Some(expected)
                        && (expected != 125 || output.log.contains("private-target-override")) =>
                {
                    continue;
                }
                Ok(output) if output.code == Some(expected) => {
                    "exit 125 did not report private-target-override".into()
                }
                Ok(output) => {
                    let mut problem = format!("expected exit {expected}, got {:?}", output.code);
                    if !output.success {
                        if let Some(line) = output.log.lines().find(|line| !line.is_empty()) {
                            problem.push_str(": ");
                            problem.push_str(line);
                        }
                    }
                    problem
                }
                Err(error) => error,
            };
            failures.push((row, format!("{problem}\n  {invocation}")));
        }
    }
    if !failures.is_empty() {
        let details = failures
            .iter()
            .map(|(row, problem)| format!("{row}: {problem}"))
            .collect::<Vec<_>>()
            .join("\n");
        let details = if details.chars().count() > 6000 {
            let rows = failures.iter().map(|&(row, _)| row).collect::<Vec<_>>().join(", ");
            format!("Failing rows: {rows}\n{}", crate::process::tail(&details, 1500))
        } else {
            details
        };
        panic!("{} of {checked} Cargo admissions failed\n{details}", failures.len());
    }
    println!("{checked} resolved Cargo admissions");
}
