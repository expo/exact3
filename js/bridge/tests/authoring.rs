#![forbid(unsafe_code)]
use exact_js_bridge::Manifest;
use exact_js_syntax::modules::Source;
use exact_js_vm_api::*;

#[allow(dead_code)]
#[path = "../examples/authoring.rs"]
mod example;

#[test]
fn guide_blocks_are_the_executable_example() {
    let guide = include_str!("../../AUTHORING.md");
    let mut rust = String::new();
    let mut ts = String::new();
    let mut blocks = guide.split("\n```");
    blocks.next();
    while let Some(block) = blocks.next() {
        let (language, source) = block.split_once('\n').unwrap();
        match language {
            "rust" => rust.push_str(source),
            "typescript" => ts.push_str(source),
            other => panic!("untested example language {other}"),
        }
        rust.push('\n');
        blocks.next().expect("unterminated code block");
    }
    let code_lines = |s: &str| {
        s.lines()
            .filter(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        code_lines(&rust),
        code_lines(include_str!("../examples/authoring.rs"))
    );
    assert_eq!(
        code_lines(&ts),
        code_lines(include_str!("../examples/notes.ts"))
    );
    example::replay();
}

#[test]
fn initialization_can_await_a_host_request_and_restore_its_providers() {
    use exact_js_vm::{Providers, Realm};
    use exact_js_vm_api::platform::DeclaredHostEntry;
    #[derive(Default)]
    struct Log(Vec<RequestId>);
    impl Host for Log {
        fn post(&mut self, id: RequestId, _: u32, _: Vec<HostArg>) {
            self.0.push(id);
        }
        fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            unreachable!()
        }
    }
    let manifest = Manifest {
        units: BuiltinUnit::Intl as u32,
        providers: Providers {
            intl: Some(&exact_js_intl::EN_AND_GB),
            typed: Some(&exact_js_typed_arrays::TypedArrays),
            ..Default::default()
        },
        entries: &[DeclaredHostEntry {
            module: "storage",
            name: "load",
            operation: 42,
            parameters: &[],
            asynchronous: true,
        }],
    };
    let entry=Source{name:"app.ts".into(),text:"import { load } from 'storage'; const name = await load(); export function read(){return name + new Intl.Collator('en-GB').resolvedOptions().locale}".into()};
    let mut host = Log::default();
    let started = exact_js_authoring::start(
        &manifest,
        &entry,
        |_, _| None,
        Limits::default(),
        Default::default(),
        &mut host,
    )
    .unwrap();
    assert!(started.realm.providers().typed.is_none());
    let pending = started.initializing.expect("module must await load");
    let image = Realm::encode_snapshot(&started.realm.snapshot().unwrap());
    drop(started);
    let mut realm = manifest
        .restore_checkpoint(&image, Limits::default())
        .unwrap();
    assert!(
        realm.providers().typed.is_none(),
        "restore attached an unused provider"
    );
    let delivered = realm.deliver(
        realm.generation(),
        host.0[0],
        Completion::Ok(HostValue::String("saved:".into())),
        &mut host,
    );
    assert_eq!(delivered.settled, [(pending, Ok(Value::Unit))]);
    assert_eq!(
        realm.start_call("read", &[], &[], &Shape::String, &mut host),
        CallOutcome::Settled(Ok(Value::str("saved:en-GB")))
    );
}

#[test]
fn checkpoint_admission_names_each_insufficient_fuel_limit() {
    use exact_js_vm::Realm;
    let manifest = Manifest::default();
    let code = exact_js_authoring::bundle(
        &manifest,
        &Source {
            name: "app.ts".into(),
            text: "export function f(){return 2}".into(),
        },
        |_, _| None,
    )
    .unwrap();
    let limits = Limits {
        call_fuel: 700,
        task_fuel: 400,
        ..Limits::default()
    };
    let mut realm = Realm::new(limits, Default::default());
    realm.load(Realm::verify_bytecode(&code).unwrap()).unwrap();
    let image = Realm::encode_snapshot(&realm.snapshot().unwrap());
    let small = Limits {
        call_fuel: 699,
        task_fuel: 100,
        ..limits
    };
    let refusal = manifest.restore_checkpoint(&image, small).err().unwrap();
    assert_eq!(refusal.code, "CheckpointLimits");
    for needle in [
        "Limits::call_fuel",
        "700",
        "699",
        "Limits::task_fuel",
        "400",
        "100",
    ] {
        assert!(refusal.message.contains(needle), "{refusal:?}");
    }
}

#[test]
fn encoded_and_suspended_modules_require_their_host_declarations() {
    use exact_js_vm::Realm;
    use platform::DeclaredHostEntry;
    struct Sink;
    impl Host for Sink {
        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {}
        fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            unreachable!()
        }
    }
    let signature = DeclaredHostEntry {
        module: "store",
        name: "write",
        operation: 5,
        asynchronous: true,
        parameters: &[("title", Shape::String)],
    };
    let contract = Manifest {
        entries: &[signature],
        ..Default::default()
    };
    let entry = Source { name: "app.ts".into(), text: "import {write} from 'store'; await write('draft'); export function ready(){return true}".into() };
    let bytes = exact_js_authoring::bundle(&contract, &entry, |_, _| None).unwrap();
    let started = contract
        .load(&bytes, Limits::default(), Default::default(), &mut Sink)
        .unwrap();
    assert!(started.initializing.is_some());
    let image = Realm::encode_snapshot(&started.realm.snapshot().unwrap());
    let changed = DeclaredHostEntry {
        parameters: &[("title", Shape::Number)],
        ..signature
    };
    for target in [
        Manifest::default(),
        Manifest {
            entries: &[changed],
            ..Default::default()
        },
    ] {
        let errors = target
            .load(&bytes, Limits::default(), Default::default(), &mut Sink)
            .err()
            .expect("shape required at load");
        assert!(errors[0].message.contains("write"), "{errors:?}");
        let refusal = target
            .restore_checkpoint(&image, Limits::default())
            .err()
            .expect("shape required at restore");
        assert!(refusal.message.contains("write"), "{refusal:?}");
    }
}

#[test]
#[ignore = "requires the wasm32-unknown-unknown target and a WebAssembly host"]
fn guide_blocks_run_on_wasm32() {
    use std::{path::Path, process::Command};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let built = Command::new(env!("CARGO"))
        .current_dir(root)
        .args([
            "build",
            "--release",
            "-p",
            "exact-js-bridge",
            "--example",
            "authoring",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .env("RUSTFLAGS", "-C link-arg=-zstack-size=67108864")
        .status()
        .unwrap();
    assert!(built.success());
    let target = root.join(std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()));
    let ran = Command::new("node").args(["-e", "const fs = require('node:fs'); const m = new WebAssembly.Module(fs.readFileSync(process.argv[1])); process.exit(new WebAssembly.Instance(m).exports.main(0, 0));"])
        .arg(target.join("wasm32-unknown-unknown/release/examples/authoring.wasm"))
        .status().unwrap();
    assert!(ran.success());
}
