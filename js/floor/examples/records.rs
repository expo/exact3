//! One Test262 verdict per requested path. The parent can restart a worker
//! after a native fault without changing the suite's verdict on other files.
use exact_js_floor::{
    heap::{kind_of, ptr, Vm, K_STR},
    value::is_str,
    Config, Stop,
};
use exact_js_test262::{
    cli,
    run::{self, End, Files, Run},
    rust_vm::{verified_program_with_host, RustVm},
    suite::Dir,
    Engine, Program,
};
use std::io::{BufRead, Write};

unsafe fn outcome(vm: &Vm, result: Result<u64, (Stop, String)>) -> End {
    match result {
        Ok(_) => End::Completed,
        Err((Stop::Fuel, _)) => End::Trapped("fuel limit".into()),
        Err((Stop::Heap, _)) => End::Trapped("heap limit".into()),
        Err((Stop::Thrown, text)) => {
            if is_str(vm.thrown) && kind_of(ptr(vm.thrown)) == K_STR {
                let s = String::from_utf8_lossy(vm.bytes(vm.thrown));
                if let Some((name, msg)) =
                    s.strip_prefix('\u{1}').and_then(|s| s.split_once('\u{1}'))
                {
                    return End::Threw {
                        name: Some(name.into()),
                        message: msg.into(),
                    };
                }
            }
            End::Threw {
                name: None,
                message: text,
            }
        }
        Err((_, why)) => End::RunRefused("floor".into(), why),
    }
}
/// The host object, as the suite's own engine gives it, except that what
/// detaching a buffer needs is read when a test detaches one: the floor has
/// no buffers, and a test that never detaches one runs as it does there.
const HOST: &str = "
globalThis.$262 = {
  global: globalThis,
  detachArrayBuffer(buffer) {
    const transfer = ArrayBuffer.prototype.transferToFixedLength;
    const detached = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'detached').get;
    if (!detached.call(buffer)) transfer.call(buffer, 0);
  }
};
";
fn record(files: &Dir, path: &str) -> (String, bool) {
    let source = std::fs::read_to_string(files.0.join(path)).unwrap();
    let fixture = |from: &str, spec: &str| files.fixture(from, spec);
    let mut executed = false;
    let runs = run::execute_with(
        RustVm.profile(),
        files,
        &source,
        |text, kind, test_start| {
            let p = Program {
                text,
                kind,
                path,
                prelude_len: test_start,
                fixture: &fixture,
            };
            let mut r = Run {
                end: End::Completed,
                printed: None,
                test_start,
            };
            let (artifact, _) = match verified_program_with_host(&p, HOST) {
                Ok(unit) => unit,
                Err(err) => {
                    r.end = End::Refused(err);
                    return r;
                }
            };
            executed = true;
            unsafe {
                let config = Config {
                    fuel: 2,
                    mem: true,
                    roots: 2,
                    ..Default::default()
                };
                let mut vm = Vm::new(2 * (run::LIMITS.heap_bytes / 8 + exact_js_floor::gc::SLACK));
                config.install(&mut vm);
                vm.load(&artifact, config.options());
                vm.fuel = run::LIMITS.call_fuel as i64;
                // The compiled export calls the guarded initializer itself.
                let result = vm.run_export("run", &[]);
                r.end = outcome(&vm, result);
                if matches!(r.end, End::Completed | End::Threw { .. }) {
                    vm.fuel = run::LIMITS.call_fuel as i64;
                    if let Ok(v) = vm.run_export("printed", &[]) {
                        if is_str(v) && kind_of(ptr(v)) == K_STR {
                            r.printed = Some(String::from_utf8_lossy(vm.bytes(v)).into_owned());
                        }
                    }
                }
            }
            r
        },
    );
    (cli::encode(&run::verdict(runs, run::judge)), executed)
}
fn main() {
    let dir = Dir(std::env::args_os().nth(1).expect("suite directory").into());
    let mut stdout = std::io::stdout().lock();
    for path in std::io::stdin().lock().lines().map_while(Result::ok) {
        let (line, executed) = record(&dir, &path);
        writeln!(stdout, "{path}\t{}\t{line}", u8::from(executed)).unwrap();
        stdout.flush().unwrap();
    }
}
