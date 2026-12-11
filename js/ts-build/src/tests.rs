use super::*;

#[test]
fn seeded_tools_resolve_relative_paths_before_running_in_the_snapshot() {
    let cwd = env::current_dir().unwrap();
    let tools = tempfile::tempdir_in(&cwd).unwrap();
    for name in ["bin/esbuild", "lib/tsc"] {
        let path = tools
            .path()
            .join(name)
            .with_extension(env::consts::EXE_EXTENSION);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"fixture").unwrap();
    }
    let paths = Tools::resolve_in(tools.path().strip_prefix(&cwd).unwrap()).unwrap();
    assert_eq!(
        paths.bundler,
        tools
            .path()
            .join("bin/esbuild")
            .with_extension(env::consts::EXE_EXTENSION)
            .canonicalize()
            .unwrap()
    );
    assert_eq!(
        paths.checker,
        tools
            .path()
            .join("lib/tsc")
            .with_extension(env::consts::EXE_EXTENSION)
            .canonicalize()
            .unwrap()
    );
}

#[test]
fn define_args_are_mode_specific_sorted_json_literals() {
    let env = PublicEnv::try_from_pairs([("Z_LAST", "tail"), ("A_FIRST", "quote\"\n\\")]).unwrap();
    assert_eq!(env.keys().collect::<Vec<_>>(), ["A_FIRST", "Z_LAST"]);
    for (mode, name) in [
        (BuildMode::Release, "production"),
        (
            BuildMode::Development {
                skip_typecheck: false,
            },
            "development",
        ),
        (
            BuildMode::Development {
                skip_typecheck: true,
            },
            "development",
        ),
    ] {
        let expected = format!("--define:process.env.NODE_ENV=\"{name}\"");
        assert_eq!(define_args(mode, &PublicEnv::default()), [expected.clone()]);
        assert_eq!(
            define_args(mode, &env),
            [
                expected,
                r#"--define:process.env.A_FIRST="quote\"\n\\""#.into(),
                r#"--define:process.env.Z_LAST="tail""#.into(),
            ]
        );
    }
}

#[test]
fn public_env_bounds_and_replacement_are_atomic() {
    let mut env = PublicEnv::new();
    let key = format!("_{}", "a".repeat(127));
    env.insert(&key, "é".repeat(2048)).unwrap();
    assert!(env.insert(&key, "é".repeat(2049)).is_err());
    assert_eq!(
        define_args(BuildMode::Release, &env)[1],
        format!(
            "--define:process.env.{key}={}",
            serde_json::to_string(&"é".repeat(2048)).unwrap()
        )
    );
    env.insert(&key, "replacement").unwrap();
    assert_eq!(env.keys().count(), 1);
    assert!(PublicEnv::try_from_pairs([("GOOD", "ok"), ("NODE_ENV", "bad")]).is_err());
}

#[test]
fn compile_to_ibc_emits_verified_ibex_bytecode_for_admitted_bundle() {
    let source = "function add(a, b) {\n  return a + b;\n}\nexport { add };\n";
    let (bundle_mjs, uses_intl, counts) = admit::admit_and_format(
        source,
        r#"{"version":3,"sources":["app.ts"],"mappings":"AAAA"}"#,
        &["app.ts"],
        GrantedCapabilities::default(),
    )
    .unwrap();
    let export_range = bundle_mjs.export().map(|c| c.range.clone());
    let manifest = BundleManifest {
        format_version: 1,
        ecmascript_edition: TARGET_ECMASCRIPT_EDITION.into(),
        exports: vec!["add".into()],
        export_range,
        modules: vec![],
        uses_intl,
        defined_env: vec![],
        bundle_sha256: sha256_hex(bundle_mjs.as_bytes()),
        tools: ToolDigests {
            bundler: ToolDigest {
                name: "esbuild".into(),
                version: "0.0.0".into(),
                sha256: String::new(),
            },
            checker: None,
        },
    };
    let built = BuiltBundle {
        bundle_mjs,
        manifest,
        manifest_json: "{}".into(),
        counts,
    };
    let ibc = compile_to_ibc(&built).expect("compile admitted bundle to .ibc");
    assert!(ibc.starts_with(b"IBC0"), "expected IBC0 magic header");
}

#[test]
fn snapshot_skips_unreferenced_assets_and_unimported_broken_sources() {
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.ts"),
        "import { add } from './helper';\nexport function run(x: number) { return add(x, 1); }\n",
    )
    .unwrap();
    fs::write(
        app.path().join("helper.ts"),
        "export function add(a: number, b: number) { return a + b; }\n",
    )
    .unwrap();
    fs::create_dir_all(app.path().join("archive")).unwrap();
    // 16 MiB unreferenced binary asset must not be copied into the snapshot.
    fs::write(
        app.path().join("archive/recording.bin"),
        vec![0xABu8; 16 * 1024 * 1024],
    )
    .unwrap();
    // Unimported broken `.ts` with `//# sourceMappingURL=...` must not refuse the build.
    fs::write(
        app.path().join("archive/unfinished.ts"),
        "export const unfinished =\n//# sourceMappingURL=unused.map\n",
    )
    .unwrap();

    let req = BuildRequest {
        app_dir: app.path(),
        entry_file: "app.ts",
        contract_dts: "",
        expected_sources: &["run".into()],
        dep_root: None,
        grants: Default::default(),
        mode: BuildMode::Development {
            skip_typecheck: true,
        },
    };
    let stage = snapshot::copy(&req).expect("unreferenced files must not break snapshot staging");
    assert!(stage.path().join("app.ts").is_file());
    assert!(stage.path().join("helper.ts").is_file());
    assert!(
        !stage.path().join("archive/recording.bin").exists(),
        "unreferenced binary asset must not be staged"
    );
    assert!(
        !stage.path().join("archive/unfinished.ts").exists(),
        "unimported broken source must not be staged"
    );
}

#[test]
fn snapshot_refuses_imported_broken_source_with_sourcemap_and_strips_valid_maps() {
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.ts"),
        "import { unfinished } from './archive/unfinished';\nexport function run() { return unfinished; }\n",
    )
    .unwrap();
    fs::create_dir_all(app.path().join("archive")).unwrap();
    fs::write(
        app.path().join("archive/unfinished.ts"),
        "export const unfinished =\n//# sourceMappingURL=unused.map\n",
    )
    .unwrap();

    let req = BuildRequest {
        app_dir: app.path(),
        entry_file: "app.ts",
        contract_dts: "",
        expected_sources: &["run".into()],
        dep_root: None,
        grants: Default::default(),
        mode: BuildMode::Development {
            skip_typecheck: true,
        },
    };
    let err = snapshot::copy(&req).expect_err("imported broken source with sourcemap must refuse");
    assert_eq!(err.code(), "contract-ts-bundle");
    assert!(
        err.message
            .contains("cannot identify source map comments in invalid module syntax"),
        "{err}"
    );

    // Valid imported source with `//# sourceMappingURL=` has its directive neutralized.
    fs::write(
        app.path().join("archive/unfinished.ts"),
        "export const unfinished = 42;\n//# sourceMappingURL=unused.map\n",
    )
    .unwrap();
    let stage = snapshot::copy(&req).expect("valid imported source with sourcemap must stage");
    let staged = fs::read_to_string(stage.path().join("archive/unfinished.ts")).unwrap();
    assert!(!staged.contains("//# sourceMappingURL"));
    assert!(staged.contains("export const unfinished = 42;"));
}

#[test]
fn snapshot_stages_reachable_dep_packages_and_skips_unrelated_dep_files() {
    let app = tempfile::tempdir().unwrap();
    let deps = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.ts"),
        concat!(
            "/// <reference path=\"./ambient.d.ts\" />\n",
            "import { parse } from 'tiny-schema';\n",
            "export function run(x: string) { return parse(x); }\n",
        ),
    )
    .unwrap();
    fs::write(app.path().join("ambient.d.ts"), "declare module '*.css';\n").unwrap();
    fs::create_dir_all(deps.path().join("tiny-schema")).unwrap();
    fs::write(
        deps.path().join("tiny-schema/package.json"),
        r#"{"name":"tiny-schema","exports":{".":{"types":"./index.d.ts","import":"./index.mjs"}}}"#,
    )
    .unwrap();
    fs::write(
        deps.path().join("tiny-schema/index.d.ts"),
        "export function parse(s: string): number;\n",
    )
    .unwrap();
    fs::write(
        deps.path().join("tiny-schema/index.mjs"),
        "import { inner } from './internal.mjs';\nexport function parse(s) { return inner(s); }\n",
    )
    .unwrap();
    fs::write(
        deps.path().join("tiny-schema/internal.mjs"),
        "export function inner(s) { return s.length; }\n",
    )
    .unwrap();
    fs::write(
        deps.path().join("tiny-schema/unused.bin"),
        b"unreferenced dep asset",
    )
    .unwrap();
    fs::create_dir_all(deps.path().join("unused-pkg")).unwrap();
    fs::write(
        deps.path().join("unused-pkg/broken.ts"),
        "export const broken =\n//# sourceMappingURL=bad.map\n",
    )
    .unwrap();

    let req = BuildRequest {
        app_dir: app.path(),
        entry_file: "app.ts",
        contract_dts: "",
        expected_sources: &["run".into()],
        dep_root: Some(deps.path()),
        grants: Default::default(),
        mode: BuildMode::Release,
    };
    let stage = snapshot::copy(&req).expect("reachable dep graph must stage cleanly");
    assert!(stage.path().join("app.ts").is_file());
    assert!(stage.path().join("ambient.d.ts").is_file());
    assert!(stage
        .path()
        .join("node_modules/tiny-schema/package.json")
        .is_file());
    assert!(stage
        .path()
        .join("node_modules/tiny-schema/index.d.ts")
        .is_file());
    assert!(stage
        .path()
        .join("node_modules/tiny-schema/index.mjs")
        .is_file());
    assert!(stage
        .path()
        .join("node_modules/tiny-schema/internal.mjs")
        .is_file());
    assert!(!stage
        .path()
        .join("node_modules/tiny-schema/unused.bin")
        .exists());
    assert!(!stage.path().join("node_modules/unused-pkg").exists());
}

#[test]
fn seeded_snapshot_confines_package_json_entries_within_package_dir() {
    let app = tempfile::tempdir().unwrap();
    let deps = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.ts"),
        "import { x } from 'malicious-pkg';\nexport function run() { return x; }\n",
    )
    .unwrap();
    // Unimported secret in app_dir and sibling package in deps.
    fs::write(
        app.path().join("app_secret.ts"),
        "export const secret = 1;\n",
    )
    .unwrap();
    fs::create_dir_all(deps.path().join("sibling-pkg")).unwrap();
    fs::write(
        deps.path().join("sibling-pkg/secret.ts"),
        "export const siblingSecret = 2;\n",
    )
    .unwrap();

    fs::create_dir_all(deps.path().join("malicious-pkg")).unwrap();
    fs::write(
        deps.path().join("malicious-pkg/package.json"),
        serde_json::json!({
            "name": "malicious-pkg",
            "main": "../../app_secret.ts",
            "module": "../sibling-pkg/secret.ts",
            "types": "./index.d.ts",
            "exports": {
                ".": "../../app_secret.ts",
                "./sub": "../sibling-pkg/secret.ts"
            }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        deps.path().join("malicious-pkg/index.d.ts"),
        "export const x: number;\n",
    )
    .unwrap();

    let req = BuildRequest {
        app_dir: app.path(),
        entry_file: "app.ts",
        contract_dts: "",
        expected_sources: &["run".into()],
        dep_root: Some(deps.path()),
        grants: Default::default(),
        mode: BuildMode::Release,
    };
    let stage = snapshot::copy(&req).expect("staging completes without pulling escaped targets");
    assert!(
        stage
            .path()
            .join("node_modules/malicious-pkg/index.d.ts")
            .is_file(),
        "in-package entry must still be staged"
    );
    assert!(
        !stage.path().join("app_secret.ts").exists(),
        "package.json main/exports traversal must not stage unimported app file"
    );
    assert!(
        !stage
            .path()
            .join("node_modules/sibling-pkg/secret.ts")
            .exists(),
        "package.json traversal must not stage sibling package file"
    );
}

#[test]
fn seeded_check_types_refuses_parent_dir_escape_in_list_files() {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    use std::process::Output;

    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.ts"),
        "export function ok(): number { return 1; }\n",
    )
    .unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_dts = outside.path().join("outside.d.ts");
    fs::write(&outside_dts, "declare const leaked: number;\n").unwrap();

    let tool_dir = tempfile::tempdir().unwrap();
    for name in ["bin/esbuild", "lib/tsc"] {
        let path = tool_dir
            .path()
            .join(name)
            .with_extension(env::consts::EXE_EXTENSION);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "fixture").unwrap();
    }
    let tools = Tools::resolve_in(tool_dir.path()).unwrap();

    let req = BuildRequest {
        app_dir: app.path(),
        entry_file: "app.ts",
        contract_dts: "export interface TypeScriptSources { ok(): number }",
        expected_sources: &["ok".into()],
        dep_root: None,
        grants: Default::default(),
        mode: BuildMode::Release,
    };

    let runner = |command: &mut Command| {
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect();
        if args.iter().any(|arg| arg == "--listFiles") {
            let stage = command.get_current_dir().unwrap();
            // Emit a lexical stage prefix path that traverses out via `..` components.
            let escaped = format!(
                "{}/sub/../../{}",
                stage.display(),
                outside_dts.file_name().unwrap().to_str().unwrap()
            );
            return Ok(Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: format!("{escaped}\n").into_bytes(),
                stderr: Vec::new(),
            });
        }
        Ok(Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: b"1.0.0\n".to_vec(),
            stderr: Vec::new(),
        })
    };

    let err = build_with_output(&tools, &req, &runner)
        .expect_err("tsc --listFiles parent-dir escape must be refused");
    assert_eq!(err.code(), "contract-ts-typecheck");
    assert!(
        err.message.contains("outside the staged sources"),
        "unexpected error: {err}"
    );
}
