# Reproduce the LLP 1189 G1 reading

This procedure builds out-of-tree runners for the checked-in workloads. All times use a monotonic clock in the runner process. Source loading and AOT compilation happen before timing. For warm timings each sample comes from the eleventh call to a fresh realm. J8 times a fresh runtime from resident input bytes to the checked answer, across fresh processes. The scripts default to eleven samples per timing group. Set `BENCH_SAMPLES=5` for the five-sample remeasurement. The range is the minimum and maximum, and the one-minute load comes from `/proc/loadavg` just before each timed call. [Benchmark](src/main.rs), [seam fixture](src/seam.rs), [LLP 1189](../../llp/1189-exact-rust-js-vm-and-aot-ts-compiler.rfc.md#9-gates)

| Workload | Inputs and checks |
|---|---|
| J1 | 8,192 dot products over 1, 2 and 4 instance shapes. Every call checks the sum. |
| J2 | 512 and 4,096 rows of six fields. The callee measurement prepares JS-resident rows outside the timer, stores the transformed result inside it, and checks every answer field after it. The paired seam run checks the round trip, the full transform and the JSON comparison. It warms each VM leg ten times and also times one standalone host JSON encode and decode per sample. The Hermes HostObject example wraps the input rows individually and reads every output field through JSI. |
| J3 | The same 1,048,576-byte reply, in and out. Each native runner supplies the string and checks the returned bytes during the measured round trip. |
| J7 | A new 16 MiB `Uint8Array`, its fill, one changed byte and the checksum of all 16,777,216 elements. Every call checks 50,331,652. |
| J8 | The same 512-string module and first answer of 64,000. Exact verifies 74,477 bytecode bytes on evaluation and decodes its launch snapshot on restore. QuickJS-NG runs source and cached bytecode. Hermes runs source and optimized HBC. Exact separately checks the two caught-refusal cases with the benchmark's host-call and session-read fixtures. |

QuickJS-NG runs the unchanged modules with a host binding appended. Hermes's script compiler refuses the ES module export declaration in script mode. The Hermes adapter uses strict script mode, removes the export prefix, and publishes the same functions to the host. All function bodies and workload inputs are identical. J2 adds the same entry points for the callee leg. J3 and J8 use the checked-in fixture sizes recorded above. The full SDK bundles for J4–J6 were unavailable offline. The `refusals` command runs their module import, generator, async and RegExp feature probes.

## Build and run

Start at the repository root on x86-64 Linux with Rust 1.97.0, GCC/G++ 13.3.0, CMake 3.28.3, Ninja, Python 3, Brotli, binutils and an offline Hermes bundle. The shell commands extract the source blocks below to a scratch directory. Use one logical CPU available to the process for `BENCH_CPU`. Keep it fixed over the comparison. Select `PROFILE_CPU` on another physical core if profiling while the timing run is still in progress.

```sh
repo=$(pwd -P)
: "${BENCH_CPU:?Choose a logical CPU available to the process}"
PROFILE_CPU=${PROFILE_CPU:-$BENCH_CPU}
export CARGO_BUILD_JOBS=16 CARGO_INCREMENTAL=0 CARGO_NET_OFFLINE=true
export HERMES_LEAN_SYS_OFFLINE=1
scratch=$(mktemp -d "${TMPDIR:-/tmp}/exact-js-g1.XXXXXX")
mkdir -p "$scratch"/{probe/src,input,results}
python3 - "$repo/js/bench/README.md" "$scratch" <<'PY'
import pathlib, re, sys
readme, scratch = map(pathlib.Path, sys.argv[1:])
for name, code in re.findall(r'^\x60{3}\w+ file=([\w./-]+)\n(.*?)^\x60{3}$',
                             readme.read_text(), re.M | re.S):
    target = scratch / name
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(code)
PY
df -h "$scratch"
cargo test --offline --locked --manifest-path vendor/ibex/crates/hermes-lean-sys/Cargo.toml \
    --target-dir "$scratch/vendor-target" --no-fail-fast
cargo build --release --offline --locked -p exact-js-bench --bins \
    --target-dir "$scratch/exact-target"
cargo test --release --offline --locked -p exact-js-vm --test s1_core --test overhead_bound \
    --target-dir "$scratch/exact-target" -- --nocapture
cargo test --release --offline --locked -p exact-js-typed-arrays --test heap --test compiled \
    --target-dir "$scratch/exact-target"
python3 "$scratch/setup.py" "$repo" "$scratch"
cargo +1.97.0 build --release --offline --manifest-path "$scratch/probe/Cargo.toml" \
    --target-dir "$scratch/exact-target"
cd "$scratch"
curl -fLsS https://codeload.github.com/quickjs-ng/quickjs/tar.gz/refs/tags/v0.10.1 \
    -o quickjs-v0.10.1.tar.gz
printf '%s\n' '4e917eea3bb6051a0551fdd3aac45199ff705fa08920c15b824a08c5fbb032e4  quickjs-v0.10.1.tar.gz' \
    | sha256sum -c -
tar xzf quickjs-v0.10.1.tar.gz
cmake -S quickjs-0.10.1 -B qjs-build -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=/usr/bin/cc
cmake --build qjs-build --target qjs_exe -j16
bash native.sh
./exact-target/release/g1-exact generate
python3 native_prepare.py
info=$(find vendor-target/debug -path '*/build/hermes-lean-sys-*/output' -print -quit)
hc=$(sed -n 's/^cargo:rustc-env=HERMES_LEAN_HERMESC_PATH=//p' "$info")
"$hc" -version
for src in input/*.hermes.js; do
    "$hc" -O -emit-binary -out "${src%.hermes.js}.hbc" "$src" || exit
done
./g1-quickjs compile input/j8.quick.mjs input/j8.qbc
./exact-target/release/g1-exact refusals
python3 measure.py "$BENCH_CPU" > results/run.log
python3 pair.py "$BENCH_CPU"
python3 summarize.py
stat -c '%s %n' exact-target/release/{core_only,core_plus_typed} input/j8.{snapshot,hbc,qbc}
./exact-target/release/core_only
./exact-target/release/core_plus_typed
brotli -q 11 -c input/j8.snapshot | wc -c
for i in 1 2 3; do
    ./exact-target/release/g1-exact j8 1 >/dev/null
    sha256sum input/j8.snapshot
done
```

The QuickJS-NG version is 0.10.1, built with default CMake options and release `-O3 -DNDEBUG`. The command-line interpreter and static embedding library come from the same source archive. The Hermes release bundle resolves to `hermes-v260318099.0.4`, source commit `d412d3bd851278712c20cca25d094e32641a0465`. Its compiler reports release 1.0.0 and HBC 99. The full VM archive SHA-256 is `db1b30f07b7fcbf91f67b512144ecffee092944bb02305eda95e09292d808bdc`. Its receipt lists these build flags.

```text
-DHERMESVM_EXCEPTION_ON_OOM=true
-DHERMES_ENABLE_RTTI=true
-DHERMES_ENABLE_DEBUGGER=false
-DHERMES_BUILD_SHARED_JSI=false
-DHERMES_ENABLE_TEST_SUITE=false
-DHERMES_ENABLE_INTL=false
-DHERMES_UNICODE_LITE=false
-DHERMES_USE_STATIC_ICU=true
-DCMAKE_BUILD_TYPE=Release
-DHERMES_BUILD_APPLE_FRAMEWORK=false
-DCMAKE_POSITION_INDEPENDENT_CODE=ON
```

The Exact reading uses the workspace release profile with optimization level 3, thin LTO, one codegen unit, stripped symbols and aborting panics. The input VM source tree was `a1a7e3e59dc6821445e86570cd5fb6f880e14113`. The core and typed fixture sizes are whole stripped Linux ELF files. Resident memory uses `VmHWM` in KiB, taking the largest sample for each workload. The `empty` runs record the process just before and just after creating a realm. For Exact, the CSV's last column records `charged_bytes()` at the end of the operation, in bytes. The separate allocator test gives in-operation allocation peaks and the bound.

For throughput, divide each baseline median by the Exact median. Give J1 one vote in G1 by taking the geometric mean of its three shape ratios, then take the geometric mean of J1, J3 and J7. J2 and J8 are separate legs. Use full precision for the bars and round the displayed throughput ratios down. Use the `*-paired.csv` files for the HostObject comparison. The runners append to their CSVs, so use a fresh `results` directory for a new series. The checked-in benchmark also reports J1 cache counters and J2 visits and fuel. Read them with `taskset -c "$BENCH_CPU" ./exact-target/release/exact-js-bench` after building.

## Profile and check allocation attribution

Linux refused the task-clock performance event and the fallback uses a 1.003 ms CPU-time signal with a frame-pointer walk. Symbolize the sampled PCs with the executable and library ELF mappings and retain inline frames. The top sites group each sample by its first symbolized VM frame or inlined source site. The cause groups count any matching frame in the stack and overlap. The allocator attribution in `profile_shares.py` includes a local glibc 2.39 free path at address offset `0xab2b1`. Check that address with `objdump -d` on a different glibc build.

```sh
cargo +1.97.0 build --release --offline --manifest-path "$scratch/probe/Cargo.toml" \
    --target-dir "$scratch/profile-target" --config profile.release.strip=false \
    --config 'profile.release.debug="line-tables-only"' \
    --config 'build.rustflags=["-Cforce-frame-pointers=yes"]'
cc -O2 -fPIC -shared sample.c -pthread -o sample.so
for run in 'j1-1 3000 j1' 'j7 5 j7' 'j3 700 j3'; do
    read -r job calls name <<< "$run"
    G1_SAMPLE_OUT="$scratch/results/profile-$name.raw" LD_PRELOAD="$scratch/sample.so" \
        taskset -c "$PROFILE_CPU" ./profile-target/release/g1-exact "$job" "$calls" 0 profile
done
python3 symbols.py results/profile-{j1,j7,j3}.raw
python3 profile_shares.py results/profile-{j1,j7,j3}.raw.json
```

The tag probe checks the cause of allocator samples with a safe, temporary copy of the two dispatch files and their module tree. It skips creating discarded errors for mismatched tags. Values with the expected tag still go through the existing handle validation. It runs a paired five-sample comparison with ten warm-ups on J1 and one on J7. The G1 timings use the unmodified VM.

```sh
cp -a "$repo/js/vm/src" "$scratch/tag-probe/src"
python3 tag-probe/patch.py
chmod +x tag-probe/rustc-wrapper
cargo +1.97.0 build --release --offline --manifest-path "$scratch/probe/Cargo.toml" \
    --target-dir "$scratch/tag-target" \
    --config "build.rustc-wrapper='$scratch/tag-probe/rustc-wrapper'"
python3 tag_pair.py "$PROFILE_CPU"
python3 summarize.py
```

## Runner sources

The Rust setup copies the fixture builders and checks directly from the benchmark. The native runners embed each release library in its own process. The adapters, sampler and source probe are extracted for a measurement only.

<details>
<summary>Workload and native adapters</summary>

```python file=setup.py
import json
import pathlib
import re
import shutil
import sys

repo, scratch = map(pathlib.Path, sys.argv[1:3])
bench = (repo / "js/bench/src/main.rs").read_text()
seam = (repo / "js/bench/src/seam.rs").read_text()
profile = (repo / "Cargo.toml").read_text().split("[profile.release]",1)[1].split("[profile.web]",1)[0]
manifest = (repo / "js/bench/Cargo.toml").read_text().split("[dependencies]",1)[1]
manifest = re.sub(r'path = "([^"]+)"', lambda m: 'path = '+json.dumps(str((repo/'js/bench'/m[1]).resolve())),manifest)
(scratch/'probe/Cargo.toml').write_text('[package]\nname = "exact-js-bench"\nversion = "0.1.0"\nedition = "2024"\n[[bin]]\nname = "g1-exact"\npath = "src/main.rs"\n[dependencies]'+manifest+'\n[profile.release]'+profile)
shutil.copyfile(repo/'Cargo.lock',scratch/'probe/Cargo.lock')
def only(pattern, src):
    matches = re.findall(pattern, src, re.S)
    assert len(matches) == 1, pattern
    return matches[0]

prelude = bench.split("fn median",1)[0].replace('mod seam;\n','')
j1 = only(r'let src = format!\(\s*r#"(.*?)"#',bench)
j2 = only(r'program\(\s*r#"(.*?)"#',seam)
j3 = only(r'program\("(export function main\(text\).*?)"\)',bench)
j7 = only(r'program\("(export function main\(\)\{const n=16777216.*?)"\)',bench)
j8 = bench.split('fn launch_module()',1)[1].split('fn j8()',1)[0]
for n in (1,2,4):
    (scratch/'input'/f'j1-{n}.mjs').write_text(j1.replace('{shapes}',str(n)).replace('{{','{').replace('}}','}'))
for name,src in [('j2',j2),('j3',j3),('j7',j7)]:
    (scratch/'input'/f'{name}.mjs').write_text(src)
with (scratch/'probe/src/main.rs').open('w') as out:
    out.write(prelude)
    out.write(seam[seam.index('fn data('):seam.index('pub(super) fn j2')])
    out.write('fn j3_input() -> String {\n'+bench.split('fn j3() {\n',1)[1].split('    let input =',1)[0]+'reply\n}\n')
    out.write('fn launch_module()'+j8)
    out.write((scratch/'probe-tail.rs').read_text())
```

```rust file=probe-tail.rs
use std::{fs, hint::black_box, time::Duration};

fn text(v: &Value, shape: &Shape) -> String {
    exact_js_value::to_json(v, shape).unwrap().to_string()
}
fn usage(field: &str) -> usize {
    fs::read_to_string("/proc/self/status").unwrap().lines()
        .find(|line| line.starts_with(field)).unwrap()
        .split_whitespace().nth(1).unwrap().parse().unwrap()
}
fn loadavg() -> String {
    fs::read_to_string("/proc/loadavg").unwrap()
        .split_whitespace().next().unwrap().to_owned()
}
fn row(key: &str, elapsed: Duration, load: &str, charge: usize) {
    println!("{key},{:.9},{load},{},{charge}", elapsed.as_secs_f64()*1000., usage("VmHWM:"));
}
fn warm(p: &VerifiedBytecode, typed: bool, mut prepare: impl FnMut(&mut Realm),
        mut run: impl FnMut(&mut Realm), mut check: impl FnMut(&mut Realm),
        trials: usize, warmups: usize) {
    for _ in 0..trials {
        let mut r = load(p, typed);
        prepare(&mut r);
        for _ in 0..warmups { run(&mut r); }
        let l = loadavg();
        let t = Instant::now();
        run(&mut r);
        let elapsed = t.elapsed();
        check(&mut r);
        row("warm", elapsed, &l, r.charged_bytes());
    }
}
const J2_WRAPPER: &str = "
let benchResult;
export function benchPrep(text){saved=JSON.parse(text)}
export function benchRun(){benchResult=transform(saved)}
export function benchAnswer(){return benchResult}
";
fn j2_measure(n: usize, trials: usize, mode: &str) {
    let (shape, input, expected) = data(n);
    let input_text = text(&input, &shape);
    let (sh, ins) = (std::slice::from_ref(&shape), std::slice::from_ref(&input));
    let mut src = fs::read_to_string("input/j2.mjs").unwrap();
    if mode == "callee" {
        src.push_str(J2_WRAPPER);
        let (_, p) = program(&src);
        warm(&p, false,
            |r| {assert_eq!(call(r, "benchPrep", &[Value::str(&input_text)], &[Shape::String], &Shape::Unit), Value::Unit);},
            |r| {assert_eq!(call(r, "benchRun", &[], &[], &Shape::Unit), Value::Unit);},
            |r| {assert_eq!(call(r, "benchAnswer", &[], &[], &shape), expected);}, trials, 10);
        return;
    }
    assert_eq!(mode, "seam");
    let (_, p) = program(&src);
    let parse = |s: &str| exact_js_value::from_json(&serde_json::from_str(s).unwrap(), &shape).unwrap();
    for _ in 0..trials {
        let mut r = load(&p, false);
        exact_js_bridge::Bridge::register_shape(&mut r, &shape).unwrap();
        let mut incoming = || assert_eq!(call(&mut r, "incoming", ins, sh, &Shape::Unit), Value::Unit);
        for _ in 0..10 { incoming(); }
        let l = loadavg(); let t = Instant::now();
        incoming();
        row("in", t.elapsed(), &l, r.charged_bytes());

        let mut outgoing = || assert_eq!(call(&mut r, "outgoing", &[], &[], &shape), input);
        for _ in 0..10 { outgoing(); }
        let l = loadavg(); let t = Instant::now();
        outgoing();
        row("out", t.elapsed(), &l, r.charged_bytes());

        let l = loadavg(); let t = Instant::now(); assert_eq!(text(&input,&shape),input_text);
        row("json_in",t.elapsed(),&l,0);
        let l = loadavg(); let t = Instant::now(); assert_eq!(parse(&input_text),input);
        row("json_out",t.elapsed(),&l,0);

        let mut transform = || assert_eq!(call(&mut r, "transform", ins, sh, &shape), expected);
        for _ in 0..10 { transform(); }
        let l = loadavg(); let t = Instant::now();
        transform();
        row("bridge_total", t.elapsed(), &l, r.charged_bytes());

        let mut json_r = load(&p, false);
        let mut wire = || {
            let res = call(&mut json_r, "wire", &[Value::str(&text(&input, &shape))],
                           &[Shape::String], &Shape::String);
            assert_eq!(parse(res.text()), expected);
        };
        for _ in 0..10 { wire(); }
        let l = loadavg(); let t = Instant::now();
        wire();
        row("json_total", t.elapsed(), &l, json_r.charged_bytes());
    }
}
fn j8_measure(trials: usize) {
    let (a, p) = program(&launch_module());
    let bytes = a.encode();
    assert_eq!(bytes.len(),74_477);
    let snap = Realm::build_launch_snapshot(p, limits()).unwrap();
    fs::write("input/j8.snapshot",&snap.bytes).unwrap();
    launch_refusal();
    for _ in 0..trials {
        let l = loadavg(); let t = Instant::now();
        let mut r = load(&Realm::verify_bytecode(&bytes).unwrap(), false);
        assert_eq!(call(&mut r,"main",&[],&[],&Shape::Number),Value::Number(64_000.));
        row("eval",t.elapsed(),&l,r.charged_bytes());
        let l = loadavg(); let t = Instant::now();
        let mut r = Realm::from_launch_snapshot(&snap,limits(),Default::default()).unwrap();
        assert_eq!(call(&mut r,"main",&[],&[],&Shape::Number),Value::Number(64_000.));
        row("snapshot",t.elapsed(),&l,r.charged_bytes());
    }
}
fn main() {
    let a = std::env::args().collect::<Vec<_>>();
    let job = a[1].as_str();
    match job {
        "generate" => {
            fs::write("input/j8.mjs",launch_module()).unwrap();
            fs::write("input/j3.json",j3_input()).unwrap();
            for n in [512,4096] {
                let (s,i,o)=data(n);
                let input = text(&i,&s);
                if n == 4096 {assert_eq!(input.len(),1<<20);}
                fs::write(format!("input/j2-{n}.json"),input).unwrap();
                fs::write(format!("input/j2-{n}-answer.json"),text(&o,&s)).unwrap();
            }
            fs::write("input/j2-wrapper.mjs",J2_WRAPPER).unwrap();
        }
        "empty" => {
            let l=loadavg();
            row("process",Duration::ZERO,&l,0);
            let r=black_box(Realm::new(limits(),Default::default()));
            row("realm",Duration::ZERO,&l,r.charged_bytes());
        }
        "refusals" => {
            for (id,src) in [
                ("J4 zod entry", "import {z} from 'zod'; export function main(){return z.string().parse('line')}"),
                ("J4 dynamic schema", "export function main(){return new Function('return 1')()}"),
                ("J5 generator", "export function* main(){yield 1}"),
                ("J5 async", "export async function main(){return await 1}"),
                ("J6 regexp", "export function main(){return /x/.test('x')}"),
            ] {
                match compile_and_verify::<Realm>(src,Mode::Module,&Default::default()) {
                    Err(d)=> println!("{id}: {:?}",d[0]),
                    Ok((_,p)) => {
                        let mut r=Realm::new(limits(),Default::default());
                        match r.load(p) {
                            Err(e)=> println!("{id}: {e:?}"),
                            Ok(())=> println!("{id}: {:?}",r.start_call("main",&[],&[],&Shape::Number,&mut Local)),
                        }
                    }
                }
            }
        }
        "j8" => j8_measure(a[2].parse().unwrap()),
        _ => {
            let trials = a[2].parse().unwrap();
            let warmups = a.get(3).and_then(|s|s.parse().ok()).unwrap_or(10);
            if let Some(n) = job.strip_prefix("j2-") {
                j2_measure(n.parse().unwrap(),trials,a.get(3).map(String::as_str).unwrap_or("callee"));
                return;
            }
            let src = fs::read_to_string(format!("input/{job}.mjs")).unwrap();
            let (_, p) = program(&src);
            let typed = job=="j7";
            let (answer, args, shapes, expected) = if job=="j3" {
                let text=Value::str(&fs::read_to_string("input/j3.json").unwrap());
                (Shape::String,vec![text.clone()],vec![Shape::String],text)
            } else {
                let expected = if typed {3.*16777216.+4.} else {
                    (8192*(19+job.strip_prefix("j1-").unwrap().parse::<i32>().unwrap())) as f64
                };
                (Shape::Number,vec![],vec![],Value::Number(expected))
            };
            if a.get(4).map(String::as_str)==Some("profile") {
                let mut r = load(&p,typed);
                let l = loadavg();
                let t = Instant::now();
                for _ in 0..trials {assert_eq!(call(&mut r,"main",&args,&shapes,&answer),expected);}
                row("profile",t.elapsed(),&l,r.charged_bytes());
            } else {
                warm(&p,typed,|_|{},|r|{assert_eq!(call(r,"main",&args,&shapes,&answer),expected);},|_|{},trials,warmups);
            }
        }
    }
}
```

```cpp file=native.cc
#include <algorithm>
#include <cassert>
#include <chrono>
#include <cstdlib>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <iterator>
#include <memory>
#include <string>
#include <vector>
#ifdef HERMES
#include <hermes/hermes.h>
#include <jsi/jsi.h>
using namespace facebook;
#else
#include <quickjs.h>
#endif
using Clock = std::chrono::steady_clock;
using namespace std::string_literals;

std::string read(std::string path) {
    std::ifstream file(path, std::ios::binary);
    if (!file) throw std::runtime_error("open " + path);
    return {std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>()};
}
std::string loadavg() {
    std::ifstream f("/proc/loadavg"); std::string s; f >> s; return s;
}
int peak() {
    std::ifstream f("/proc/self/status"); std::string s;
    while (std::getline(f,s)) if (s.starts_with("VmHWM:")) return std::stoi(s.substr(6));
    throw std::runtime_error("no VmHWM");
}
void row(std::string kind, Clock::duration time, std::string load) {
    std::cout << kind << ',' << std::fixed << std::setprecision(9)
              << std::chrono::duration<double, std::milli>(time).count()
              << ',' << load << ',' << peak() << ",0\n";
}
void require(bool condition) { if (!condition) throw std::runtime_error("answer mismatch"); }

#ifdef HERMES
struct Hermes {
    using V = jsi::Value;
    std::unique_ptr<facebook::hermes::HermesRuntime> rt=facebook::hermes::makeHermesRuntime();
    void eval(std::shared_ptr<const jsi::Buffer> s) { rt->evaluateJavaScript(s,"input.js"); }
    V call(const char* fn, const std::string* arg=nullptr) {
        auto f=rt->global().getPropertyAsFunction(*rt,fn);
        if (arg) return f.call(*rt,jsi::String::createFromAscii(*rt,*arg));
        return f.call(*rt);
    }
    double number(const V& v) { return v.getNumber(); }
    std::string string(const V& v) { return v.getString(*rt).utf8(*rt); }
    bool truth(const V& v) { return v.isBool() && v.getBool(); }
    bool unit(const V& v) { return v.isUndefined(); }
};
using Engine=Hermes;
using Program=std::shared_ptr<const jsi::Buffer>;
Program program(std::string s) { return std::make_shared<jsi::StringBuffer>(std::move(s)); }
void eval(Engine& r, const Program& p, bool) { r.eval(p); }

struct HostRow final : jsi::HostObject {
    explicit HostRow(int index):i(index) {}
    int i;
    jsi::Value get(jsi::Runtime& rt, const jsi::PropNameID& name) override {
        const auto key=name.utf8(rt);
        if (key=="id") return jsi::Value(i);
        if (key=="platform") return jsi::Value(2);
        if (key=="minute") return jsi::Value(i%60);
        if (key=="line") return jsi::String::createFromAscii(rt,"local");
        if (key=="station") return jsi::String::createFromAscii(rt,"Central");
        if (key=="notice") return jsi::String::createFromAscii(rt,notice(i));
        return jsi::Value::undefined();
    }
    static const std::string& notice(int i) {
        static const std::string short_text=[]{
            std::string s;
            for (int j=0;j<14;j++) s+="Next stop. ";
            return s+"Check signs.";
        }();
        static const std::string long_text=short_text+" ";
        return i<1799 ? long_text : short_text;
    }
};
void check_rows(jsi::Runtime& rt, const jsi::Value& v, int count, int shift) {
    auto arr=v.asObject(rt).getArray(rt);
    require(arr.size(rt)==static_cast<size_t>(count));
    for (int i=0;i<count;i++) {
        auto o=arr.getValueAtIndex(rt,i).asObject(rt);
        require(o.getProperty(rt,"id").asNumber()==i);
        require(o.getProperty(rt,"platform").asNumber()==2);
        require(o.getProperty(rt,"minute").asNumber()==i%60+shift);
        require(o.getProperty(rt,"line").asString(rt).utf8(rt)=="local");
        require(o.getProperty(rt,"station").asString(rt).utf8(rt)=="Central");
        require(o.getProperty(rt,"notice").asString(rt).utf8(rt)==HostRow::notice(i));
    }
}
void host_seam(int n,const Program& p,int trials) {
    for (int trial=0;trial<trials;trial++) {
        Engine r; r.eval(p); auto& rt=*r.rt;
        auto fn=[&](const char* name){return rt.global().getPropertyAsFunction(rt,name);};
        auto in=fn("incoming"), out=fn("outgoing"), transform=fn("transform");
        auto rows=[&]{
            jsi::Array arr(rt,n);
            for (int i=0;i<n;i++)
                arr.setValueAtIndex(rt,i,jsi::Object::createFromHostObject(rt,std::make_shared<HostRow>(i)));
            return arr;
        };
        for (int j=0;j<10;j++) require(in.call(rt,rows()).isUndefined());
        auto load=loadavg(); auto t=Clock::now();
        require(in.call(rt,rows()).isUndefined());
        row("in",Clock::now()-t,load);
        for (int j=0;j<10;j++) check_rows(rt,out.call(rt),n,0);
        load=loadavg(); t=Clock::now();
        check_rows(rt,out.call(rt),n,0);
        row("out",Clock::now()-t,load);
        for (int j=0;j<10;j++) check_rows(rt,transform.call(rt,rows()),n,1);
        load=loadavg(); t=Clock::now();
        check_rows(rt,transform.call(rt,rows()),n,1);
        row("host_total",Clock::now()-t,load);
    }
}

#else
struct Quick {
    JSRuntime* rt=JS_NewRuntime();
    JSContext* cx=JS_NewContext(rt);
    ~Quick() { JS_FreeContext(cx); JS_FreeRuntime(rt); }
    JSValue checked(JSValue v) {
        if (JS_IsException(v)) {
            auto err=JS_GetException(cx);
            const char* msg=JS_ToCString(cx,err);
            throw std::runtime_error(msg ? msg : "JavaScript exception");
        }
        return v;
    }
    struct V {
        JSContext* cx; JSValue v;
        ~V() { JS_FreeValue(cx,v); }
    };
    V call(const char* f, const std::string* arg=nullptr) {
        V global{cx, JS_GetGlobalObject(cx)};
        V fn{cx, checked(JS_GetPropertyStr(cx,global.v,f))};
        V input{cx, arg ? checked(JS_NewStringLen(cx,arg->data(),arg->size())) : JS_UNDEFINED};
        return {cx,checked(JS_Call(cx,fn.v,JS_UNDEFINED,arg ? 1 : 0,&input.v))};
    }
    double number(const V& v) {
        double n; require(JS_IsNumber(v.v) && JS_ToFloat64(cx,&n,v.v)==0); return n;
    }
    std::string string(const V& v) {
        size_t n; require(JS_IsString(v.v));
        auto* s=JS_ToCStringLen(cx,&n,v.v); require(s); std::string answer(s,n);
        JS_FreeCString(cx,s); return answer;
    }
    bool truth(const V& v) { return JS_IsBool(v.v) && JS_ToBool(cx,v.v)==1; }
    bool unit(const V& v) { return JS_IsUndefined(v.v); }
};
using Engine=Quick;
using Program=std::string;
Program program(std::string s) { return s; }
void eval(Engine& r, const Program& p, bool binary) {
    auto v = binary ?
        JS_EvalFunction(r.cx,r.checked(JS_ReadObject(r.cx,(const uint8_t*)p.data(),
                      p.size(),JS_READ_OBJ_BYTECODE))) :
        JS_Eval(r.cx,p.data(),p.size(),"input.mjs",JS_EVAL_TYPE_MODULE);
    JS_FreeValue(r.cx,r.checked(v));
}
#endif

int main(int argc, char** argv) {
    if (argc<2) return 2;
    std::string job=argv[1];
    if (job=="empty") {
        row("process",Clock::duration::zero(),loadavg());
        Engine realm;
        row("realm",Clock::duration::zero(),loadavg());
        return 0;
    }
#ifndef HERMES
    if (job=="compile") {
        auto s=read(argv[2]); Engine r;
        auto v=r.checked(JS_Eval(r.cx,s.data(),s.size(),"input.mjs",
                                 JS_EVAL_TYPE_MODULE|JS_EVAL_FLAG_COMPILE_ONLY));
        size_t len; auto* data=JS_WriteObject(r.cx,&len,v,JS_WRITE_OBJ_BYTECODE);
        require(data);
        std::ofstream(argv[3],std::ios::binary).write((const char*)data,len);
        js_free(r.cx,data); JS_FreeValue(r.cx,v);
        return 0;
    }
#endif
#ifdef HERMES
    if (job=="host-seam") {
        int n=std::stoi(argv[2]); int trials=std::stoi(argv[3]);
        host_seam(n,program(read("input/j2-"+std::to_string(n)+".hbc")),trials);
        return 0;
    }
#endif
    bool j2=job.starts_with("j2-");
    bool j3=job=="j3", j7=job=="j7", j8=job=="j8";
    bool binary=std::string(argv[3])=="bytecode";
    auto p=program(read("input/" + job + argv[4]));
    std::string input=j2||j3 ? read("input/"+job+".json") : "";
    std::string answer=j2 ? read("input/"+job+"-answer.json") : "";
    double expected=j8 ? 64000 : j7 ? 3.*16777216.+4. :
        job.starts_with("j1-") ? 8192.*(19+std::stoi(job.substr(3))) : 0;
    auto run=[&](Engine& r) {
        if (j3) require(r.string(r.call("main",&input))==input);
        else if (j2) require(r.unit(r.call("benchRun")));
        else require(r.number(r.call("main"))==expected);
    };
    for (int i=0;i<std::stoi(argv[2]);i++) {
        if (j8) {
            const auto load=loadavg(); const auto t=Clock::now();
            { Engine r; eval(r,p,binary); run(r); row(binary?"bytecode":"eval",Clock::now()-t,load); }
        } else {
            Engine r; eval(r,p,binary);
            if (j2) require(r.unit(r.call("benchPrep",&input)));
            for (int j=0;j<10;j++) run(r);
            const auto load=loadavg(); const auto t=Clock::now();
            run(r);
            auto elapsed=Clock::now()-t;
            if (j2) require(r.truth(r.call("benchCheck",&answer)));
            row("warm",elapsed,load);
        }
    }
}
```

```sh file=native.sh
set -eu
info=$(find vendor-target/debug -path '*/build/hermes-lean-sys-*/output' -print -quit)
hc=$(sed -n 's/^cargo:rustc-env=HERMES_LEAN_HERMESC_PATH=//p' "$info")
inc=$(sed -n 's/^cargo::metadata=include_dir=//p' "$info")
lib=$(sed -n 's/^cargo::metadata=lib_root=//p' "$info")
c++ -std=c++20 -O3 -DNDEBUG -ffunction-sections -fdata-sections -Wl,--gc-sections -I quickjs-0.10.1     native.cc qjs-build/libqjs.a -lm -ldl -pthread -o g1-quickjs
c++ -std=c++20 -O3 -DNDEBUG -ffunction-sections -fdata-sections -Wl,--gc-sections -DHERMES     -I "$inc" native.cc -L "$lib" -Wl,-Bstatic,--start-group -lhermesvm_a -ljsi -lboost_context     -licui18n -licuuc -licudata -ltinfo -Wl,--end-group,-Bdynamic -ldl -pthread -lm -o g1-hermes
```

```python file=native_prepare.py
from pathlib import Path
import re
from subprocess import run

root=Path('input')
for job in ('j1-1','j1-2','j1-4','j2-512','j2-4096','j3','j7','j8'):
    if job.startswith('j2-'):
        src=(root/'j2.mjs').read_text()+(root/'j2-wrapper.mjs').read_text()
        src+="""
function benchCheck(text) {
  const expected=JSON.parse(text);
  if (benchResult.length !== expected.length) return false;
  for (let i=0;i<expected.length;i++) {
    const a=benchResult[i], b=expected[i];
    if (Object.keys(a).length !== 6) return false;
    for (const k of ['id','platform','minute','line','station','notice'])
      if (a[k] !== b[k]) return false;
  }
  return true;
}
globalThis.benchCheck=benchCheck;
globalThis.benchPrep=benchPrep;
globalThis.benchRun=benchRun;
globalThis.incoming=incoming;
globalThis.outgoing=outgoing;
globalThis.transform=transform;
"""
    else:
        src=(root/(job+'.mjs')).read_text()+'\nglobalThis.main=main;\n'
    (root/(job+'.quick.mjs')).write_text(src)
    script, exports = re.subn(r'\bexport (?=function )', '', src)
    assert exports == (7 if job.startswith('j2-') else 1), job
    (root/(job+'.hermes.js')).write_text('"use strict";\n'+script)
```

</details>

<details>
<summary>Sample collection and summaries</summary>

```python file=measure.py
import os
import pathlib
import subprocess
import sys

R=pathlib.Path('results')
JOBS=('j1-1','j1-2','j1-4','j2-512','j2-4096','j3','j7','j8','empty')
E=('exact','quickjs','hermes')
cpu=sys.argv[1]
samples=int(os.environ.get('BENCH_SAMPLES','11'))
assert samples > 0
def cmd(engine,job):
    if engine=='exact':
        return ['exact-target/release/g1-exact',job, '1']
    if job=='empty':
        return ['./g1-'+engine,'empty']
    if engine=='quickjs':
        return ['./g1-quickjs',job,'1','source','.quick.mjs']
    return ['./g1-hermes',job,'1','bytecode','.hbc']
def run(engine,job,argv):
    r=subprocess.run(['taskset','-c',cpu,*argv], text=True,check=True,capture_output=True)
    with (R/f'{engine}-{job}.csv').open('a') as f:
        f.write(r.stdout)
    print(engine,job,r.stdout.strip().replace('\n',' | '),flush=True)

for job in sys.argv[2:] or JOBS:
    for index in range(samples):
        for offset in range(3):
            engine=E[(index+offset)%3]
            run(engine,job,cmd(engine,job))
        if job=='j8':
            run('hermes','j8-source',['./g1-hermes','j8','1','source','.hermes.js'])
            run('quickjs','j8-bytecode',['./g1-quickjs','j8','1','bytecode','.qbc'])
```

```python file=pair.py
import os
from pathlib import Path
from subprocess import check_output
import sys

cpu=sys.argv[1]
samples=int(os.environ.get('BENCH_SAMPLES','11'))
assert samples > 0
exact=sys.argv[2] if len(sys.argv)>2 else "exact-target/release/g1-exact"
for n in (512,4096):
    pair=[('exact',[exact,f'j2-{n}','1','seam']),
          ('hermes',['./g1-hermes','host-seam',str(n),'1'])]
    for i in range(samples):
        for name,cmd in pair[i%2:]+pair[:i%2]:
            raw=check_output(['taskset','-c',cpu,*cmd],text=True)
            with Path(f'results/{name}-j2-{n}-paired.csv').open('a') as f:
                f.write(raw)
```

```python file=summarize.py
import csv
import math
import pathlib
import statistics
from collections import defaultdict

root=pathlib.Path('results')
data={}
for path in sorted(root.glob('*.csv')):
    if path.stem.startswith('preview-'): continue
    by_kind=defaultdict(list)
    for kind,time,load,rss,charge in csv.reader(path.open()):
        by_kind[kind].append((float(time),float(load),int(rss),int(charge)))
    for kind,rows in by_kind.items():
        t,loads,rss,charge=zip(*rows)
        m=statistics.median(t)
        data[(path.stem,kind)]=m
        print(f'{path.stem:28} {kind:15} {len(rows):2} {m:12.6f} '
              f'[{min(t):.6f},{max(t):.6f}] '
              f'load {min(loads):.2f}–{max(loads):.2f} '
              f'RSS max {max(rss)} KiB charge max {max(charge)} B')

def floor_ratio(x):
    return f'{math.floor(x*10000)/10000:.4f}'
for baseline in ('quickjs','hermes'):
    print(f'Exact throughput vs {baseline}')
    ratios={}
    for job in ('j1-1','j1-2','j1-4','j2-512','j2-4096','j3','j7'):
        a,b=data.get((baseline+'-'+job,'warm')),data.get(('exact-'+job,'warm'))
        if a is not None and b:
            ratios[job]=a/b
            print(job,floor_ratio(a/b))
    keys=[k for k in ('j1-1','j1-2','j1-4') if k in ratios]
    if len(keys)==3:
        ratios['j1']=statistics.geometric_mean(ratios[k] for k in keys)
        print('J1 geomean',floor_ratio(ratios['j1']))
    if all(k in ratios for k in ('j1','j3','j7')):
        print('G1 geomean',floor_ratio(statistics.geometric_mean(ratios[k] for k in ('j1','j3','j7'))))
```

</details>

<details>
<summary>CPU sampler and attribution</summary>

```c file=sample.c
#define _GNU_SOURCE
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <ucontext.h>
#include <unistd.h>

enum { N=100000, DEPTH=16 };
static uintptr_t samples[N][DEPTH], bottom, top;
static volatile sig_atomic_t n;
static timer_t timer;
static const char *output;

static void capture(int sig, siginfo_t *info, void *context) {
    (void)sig; (void)info;
    if (n>=N) return;
    greg_t *r=((ucontext_t*)context)->uc_mcontext.gregs;
    uintptr_t *dest=samples[n++];
    dest[0]=r[REG_RIP];
    uintptr_t bp=r[REG_RBP], sp=r[REG_RSP];
    for (int i=1;i<DEPTH;i++) {
        if ((bp & 7) || bp<sp || bp<bottom || bp>top-16) break;
        uintptr_t *f=(uintptr_t*)bp;
        if (f[1]==0) break;
        dest[i]=f[1]-1;
        if (f[0]<=bp) break;
        bp=f[0];
    }
}

__attribute__((constructor)) static void start(void) {
    output=getenv("G1_SAMPLE_OUT");
    if (!output) return;
    pthread_attr_t attrs; void* base; size_t sz;
    if (pthread_getattr_np(pthread_self(),&attrs) ||
        pthread_attr_getstack(&attrs,&base,&sz)) _exit(2);
    pthread_attr_destroy(&attrs);
    bottom=(uintptr_t)base; top=bottom+sz;
    struct sigaction sa={.sa_sigaction=capture,.sa_flags=SA_SIGINFO};
    sigemptyset(&sa.sa_mask);
    if (sigaction(SIGPROF,&sa,NULL)) _exit(2);
    struct sigevent ev={.sigev_notify=SIGEV_SIGNAL,.sigev_signo=SIGPROF};
    struct itimerspec period={{0,1003000},{0,1003000}};
    if (timer_create(CLOCK_THREAD_CPUTIME_ID,&ev,&timer) ||
        timer_settime(timer,0,&period,NULL)) _exit(2);
}

__attribute__((destructor)) static void end(void) {
    if (!output) return;
    timer_delete(timer);
    FILE *f=fopen(output,"w");
    if (!f) _exit(2);
    FILE *maps=fopen("/proc/self/maps","r");
    char line[4096];
    while (fgets(line,sizeof(line),maps)) fputs(line,f);
    fclose(maps);
    fputs("---\n",f);
    for (int i=0;i<n;i++) {
        for (int j=0;j<DEPTH && samples[i][j];j++)
            fprintf(f,"%lx ",(unsigned long)samples[i][j]);
        fputc('\n',f);
    }
    fclose(f);
}
```

```python file=symbols.py
import collections
import json
import os
import pathlib
import subprocess
import sys

def collect(path):
    raw, pcs=pathlib.Path(path).read_text().split('\n---\n')
    maps=[]
    for line in raw.splitlines():
        region, perms, off, _, _, *pathname=line.split(maxsplit=5)
        if not pathname or not pathname[0].startswith('/') or 'x' not in perms: continue
        low,high=(int(a,16) for a in region.split('-'))
        maps.append((low,high,int(off,16),pathname[0]))
    frames=[[int(pc,16) for pc in line.split()] for line in pcs.splitlines()]
    bins=collections.defaultdict(dict)
    for pc in set(p for row in frames for p in row):
        for low,high,off,exe in maps:
            if low<=pc<high:
                bins[exe][pc]=pc-low+off
                break
    decoded={}
    for exe,addresses in bins.items():
        headers=subprocess.check_output(['readelf','-lW',exe],text=True).splitlines()
        code=next(a.split() for a in headers if a.lstrip().startswith('LOAD ') and ' E ' in a)
        delta=int(code[2],16)-int(code[1],16)
        addresses={pc:off+delta for pc,off in addresses.items()}
        result=subprocess.run(['llvm-symbolizer','--inlining','--demangle','--output-style=JSON','--obj='+exe],
                              input=''.join(f'{a:#x}\n' for a in addresses.values()),text=True,
                              capture_output=True,check=True)
        for pc,line in zip(addresses,result.stdout.splitlines(),strict=True):
            symbols=json.loads(line)['Symbol']
            decoded[pc]=[{'f':d['FunctionName'],'s':'/'.join(d['FileName'].split('/')[-3:]),
                          'l':d['Line'],'c':d['Column']} for d in symbols]
            if not any(d['f'] for d in decoded[pc]):
                decoded[pc]=[{'f':pathlib.Path(exe).name+f'+{addresses[pc]:#x}','s':'','l':0,'c':0}]
    return [[f for pc in row for f in decoded.get(pc,[{'f':'unmapped','s':'','l':0,'c':0}])]
            for row in frames]

if __name__=='__main__':
    for path in sys.argv[1:]:
        stacks=collect(path)
        pathlib.Path(path+'.json').write_text(json.dumps(stacks))
        print(path,len(stacks))
        def group(s):
            for d in s:
                if '/src/' in d['s'] and (d['f'].startswith('exact_js_') or 'exact_js_' in d['f']):
                    return (d['f'],d['s'],d['l'])
            return (s[0]['f'],s[0]['s'],s[0]['l'])
        for (func,file,line),count in collections.Counter(map(group,stacks)).most_common(28):
            print(f'{count/len(stacks)*100:5.1f}% {count:6} {func} {file}:{line}')
```

```python file=profile_shares.py
import json
import pathlib
import sys

fields = {
    'String-constant and typeof': lambda f: f['s']=='vm/src/vm.rs' and f['l'] in (243,244,245,423),
    'Builtin dispatch regions': lambda f: any(s in f['f'] for s in
        ('Realm>::core_member', 'Realm>::core_call', 'Realm>::object_method', '::lookup_method')) or
        f['s']=='typed-arrays/src/lib.rs' and '>::property' in f['f'],
    'Prototype metadata': lambda f: 'prototype_epoch' in f['f'],
    'Ordered maps': lambda f: 'btree::' in f['f'] or '/btree/' in f['s'],
    'String index ordered map': lambda f: ('btree::' in f['f'] or '/btree/' in f['s'])
        and 'exact_js_vm::string::Index' in f['f'],
    'Object attributes ordered map': lambda f: ('btree::' in f['f'] or '/btree/' in f['s'])
        and 'exact_js_vm::properties::Attributes' in f['f'],
    'Named property cache': lambda f: 'Realm>::named_slot' in f['f'],
    'Array element': lambda f: 'Realm>::element ' in f['f'],
    'Typed-array element': lambda f: 'TypedArrayProvider>::read' in f['f'],
    'Typed-array view read': lambda f: 'Realm>::view' in f['f'],
    'Typed-array fill loop': lambda f: f['s']=='typed-arrays/src/lib.rs' and 396<=f['l']<=411,
    'JSON calls': lambda f: 'json_builtin' in f['f'],
    'JSON parser': lambda f: 'json::Parser' in f['f'],
    'JSON writer': lambda f: 'json::Writer' in f['f'],
    'String UTF-16 conversion': lambda f: 'Realm>::units_of' in f['f'],
    'Realm charge calculation': lambda f: 'Realm>::charged' in f['f'],
    'WeakMap scan': lambda f: 'weak_operation' in f['f'],
    'CoW preparation or split': lambda f: ('::prepare' in f['f'] and f['s']=='vm/src/heap.rs') or
        ('::make_mut' in f['f'] and ('Arc<[u8' in f['f'] or 'Arc<[' in f['f'])),
    'Slice indexing': lambda f: f['s']=='src/slice/index.rs' and f['f'].startswith(
        ('index<exact_js_vm::verify::','index<exact_js_vm::value::JsValue',
         'index_mut<exact_js_vm::value::JsValue')),
    'Heap reads and tag/handle checks': lambda f: f['s']=='vm/src/heap.rs' and
        ('Heap>::get ' in f['f'] or 'Heap>::bytes ' in f['f'] or 'Heap>::page ' in f['f'])
        or f['s']=='vm/src/lib.rs' and f['f'].endswith('Realm>::kind'),
    'Bitwise conversion': lambda f: f['s']=='vm/src/vm.rs' and f['l'] in (465,466),
}
for filename in sys.argv[1:]:
    samples=json.loads(pathlib.Path(filename).read_text())
    print(filename,len(samples))
    for label,match in fields.items():
        n=sum(any(match(frame) for frame in stack) for stack in samples)
        print(f'{label:32} {n:6} {100*n/len(samples):7.3f}%')
    allocator=lambda leaf: leaf['f'] in ('__libc_malloc','cfree','libc.so.6+0xab2b1')
    allocated=[stack for stack in samples if allocator(stack[0])]
    failed_kind={('vm/src/vm.rs',n) for n in (200,252,440,446)}|{('vm/src/bytecode.rs',221)}
    n=sum(any((f['s'],f['l']) in failed_kind for f in stack) for stack in allocated)
    print('Allocator leaves',len(allocated),100*len(allocated)/len(samples))
    print('Allocator leaves under failed kind sites',n,100*n/len(samples))
```

</details>

<details>
<summary>Temporary tag probe</summary>

```python file=tag-probe/patch.py
from pathlib import Path
import re

root=Path(__file__).parent/'src'
lib=root/'lib.rs'
src=lib.read_text()
anchor='    fn kind(&self, v: V, k: K) -> Run<()> {'
assert src.count(anchor)==1
lib.write_text(src.replace(anchor,'''    fn kind_matches(&self, v: V, k: K) -> bool {
        v.reference().is_some_and(|(tag, _)| tag == k) && self.kind(v, k).is_ok()
    }
'''+anchor))
for name,count in [('vm.rs',None),('bytecode.rs',None)]:
    p=root/name
    out,n=re.subn(r'self\.kind\((reg\([bc]\)|[a-z]+), (K::[A-Za-z]+)\)\.is_ok\(\)',
                 r'self.kind_matches(\1, \2)',p.read_text())
    assert n>=5, (name,n)
    print(name,n)
    p.write_text(out)
```

```bash file=tag-probe/rustc-wrapper
#!/usr/bin/env bash
set -eu
args=("$@")
for i in "${!args[@]}"; do
    case "${args[i]}" in
        */js/vm/src/lib.rs|js/vm/src/lib.rs) args[i]="$(dirname "$0")/src/lib.rs" ;;
    esac
done
exec "${args[@]}"
```

```python file=tag_pair.py
from pathlib import Path
import subprocess
import sys

cpu=sys.argv[1]
for job,warmups in [('j1-1','10'),('j7','1')]:
    pair=['exact','tag']
    for i in range(5):
        for build in pair[i%2:]+pair[:i%2]:
            path=f'{build}-target/release/g1-exact'
            s=subprocess.check_output(['taskset','-c',cpu,path,job,'1',warmups],text=True)
            with Path(f'results/{job}-{build}-tag-pair.csv').open('a') as f:
                f.write(s)
```

</details>
