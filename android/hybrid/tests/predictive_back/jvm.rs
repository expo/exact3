use super::*;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct ParityCase {
    name: String,
    deltas: Vec<Vec<u8>>,
    expected_outgoing_visit: u64,
    expected_outgoing_node_id: u32,
    expected_back_guarded: bool,
    expected_incoming_node_ids: Vec<u32>,
}

/// Drive a real `Session` to a pushed state, capture every wire `delta_buf`, execute `session.back()`,
/// and derive the exact expected outgoing/incoming target from the engine's real Back transition.
fn capture_parity(
    name: &str,
    source: &str,
    vp: (f32, f32),
    button_sequence: &[&str],
    expect_guarded_refusal: bool,
) -> ParityCase {
    let mut session = boot_session_viewport(source, vp.0, vp.1);
    let mut deltas = Vec::new();
    let mut mirror = Mirror::default();
    let d0 = session.take_and_acknowledge_delta().expect("initial delta");
    mirror.apply(&d0);
    deltas.push(d0);

    let mut now = 10u64;
    for test_id in button_sequence {
        let id = mirror
            .by_test_id(test_id)
            .unwrap_or_else(|| panic!("{name}: missing button {test_id}"));
        let gen = mirror.nodes[&id].generation;
        assert!(session.press(mirror.revision, id, gen, now));
        now += 10;
        let delta = session
            .take_and_acknowledge_delta()
            .unwrap_or_else(|| panic!("{name}: missing delta after {test_id}"));
        mirror.apply(&delta);
        deltas.push(delta);
    }

    let before_entries = decode_entr_from_delta(deltas.last().unwrap());
    let before_covered: BTreeSet<u32> = before_entries
        .iter()
        .filter(|e| {
            mirror
                .nodes
                .get(&e.node_id)
                .is_some_and(|n| (n.flags & wire::COVERED) != 0)
        })
        .map(|e| e.node_id)
        .collect();
    let expected_top_visit = session
        .back_top_visit()
        .unwrap_or_else(|| panic!("{name}: expected poppable top visit"));
    let outgoing_row = before_entries
        .iter()
        .find(|e| e.visit == expected_top_visit)
        .unwrap_or_else(|| panic!("{name}: missing top entry for visit {expected_top_visit}"));
    assert!(
        outgoing_row.is_back_top,
        "{name}: ENTR wire row for top visit must carry is_back_top flag"
    );
    assert_eq!(
        before_entries.iter().filter(|e| e.is_back_top).count(),
        1,
        "{name}: exactly one ENTR row may carry is_back_top"
    );

    assert!(session.back(now));
    if let Some(after_delta) = session.take_and_acknowledge_delta() {
        mirror.apply(&after_delta);
    }
    let after_top = session.back_top_visit();
    if expect_guarded_refusal {
        assert!(
            outgoing_row.back_guarded,
            "{name}: guarded route MUST emit back_guarded == true on ENTR wire"
        );
        assert_eq!(
            after_top,
            Some(expected_top_visit),
            "{name}: guarded route MUST intercept and refuse Back without popping"
        );
    } else {
        assert_ne!(
            after_top,
            Some(expected_top_visit),
            "{name}: unguarded route MUST pop on Back"
        );
    }

    let mut incoming_ids = Vec::new();
    if after_top != Some(expected_top_visit) {
        for &node_id in &before_covered {
            if mirror
                .nodes
                .get(&node_id)
                .is_some_and(|n| (n.flags & wire::COVERED) == 0)
            {
                incoming_ids.push(node_id);
            }
        }
    }
    incoming_ids.sort_unstable();
    let mut wire_incoming_ids: Vec<u32> = before_entries
        .iter()
        .filter(|e| e.is_back_incoming && e.node_id != 0)
        .map(|e| e.node_id)
        .collect();
    wire_incoming_ids.sort_unstable();
    assert_eq!(
        wire_incoming_ids, incoming_ids,
        "{name}: raw ENTR bit 4 (is_back_incoming) must exactly match entries revealed by Event::Back"
    );
    if expect_guarded_refusal {
        assert!(incoming_ids.is_empty());
    } else {
        assert!(
            !outgoing_row.back_guarded,
            "{name}: unguarded route MUST emit back_guarded == false on ENTR wire"
        );
    }
    ParityCase {
        name: name.to_string(),
        deltas,
        expected_outgoing_visit: outgoing_row.visit,
        expected_outgoing_node_id: outgoing_row.node_id,
        expected_back_guarded: outgoing_row.back_guarded,
        expected_incoming_node_ids: incoming_ids,
    }
}

fn write_parity_fixture(path: &Path, cases: &[ParityCase]) {
    let mut out = Vec::new();
    out.extend_from_slice(&(cases.len() as u32).to_le_bytes());
    for c in cases {
        let nb = c.name.as_bytes();
        out.extend_from_slice(&(nb.len() as u32).to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(&(c.deltas.len() as u32).to_le_bytes());
        for d in &c.deltas {
            out.extend_from_slice(&(d.len() as u32).to_le_bytes());
            out.extend_from_slice(d);
        }
        out.extend_from_slice(&c.expected_outgoing_visit.to_le_bytes());
        out.extend_from_slice(&c.expected_outgoing_node_id.to_le_bytes());
        out.push(u8::from(c.expected_back_guarded));
        out.extend_from_slice(&(c.expected_incoming_node_ids.len() as u32).to_le_bytes());
        for &id in &c.expected_incoming_node_ids {
            out.extend_from_slice(&id.to_le_bytes());
        }
    }
    fs::write(path, out).expect("write parity fixture");
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "compiles stub, dialog-only, routed-without-dialogs, and full Android hybrid Kotlin graphs against Android SDK and executes PredictiveBackTest with real-engine P11 wire parity on JVM"]
fn android_predictive_back_jvm_compile_and_regressions() {
    assert!(
        cfg!(exact_native),
        "run with RUSTFLAGS='--cfg exact_native --cfg exact_dialogs --cfg exact_back_fence' so CoreEngine back-guard and fence enforcement are compiled"
    );
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let stage = TempDir::new("exact-pb-jvm");

    // Generate real engine wire parity cases (P11/P12) comparing Kotlin's resolveStackTarget
    // against live exact-core-engine deltas and actual Event::Back outcomes.
    let p = (390.0, 844.0);
    let parity_cases = vec![
        capture_parity(
            "push-detail",
            PARITY_GUARDED_AND_MODAL_APP,
            p,
            &["open-detail"],
            false,
        ),
        capture_parity(
            "push-3-deep",
            GUARDED_LOWER_STACK_APP,
            p,
            &["open-detail", "open-extra"],
            false,
        ),
        capture_parity(
            "guarded-top",
            PARITY_GUARDED_AND_MODAL_APP,
            p,
            &["open-guarded"],
            true,
        ),
        capture_parity(
            "outlet-guarded-top",
            PARITY_GUARDED_AND_MODAL_APP,
            p,
            &["open-outlet-guarded"],
            true,
        ),
        capture_parity(
            "disabled-guard-top",
            PARITY_GUARDED_AND_MODAL_APP,
            p,
            &["open-disabled-guard"],
            false,
        ),
        capture_parity(
            "modal-over-home",
            PARITY_GUARDED_AND_MODAL_APP,
            p,
            &["open-modal"],
            false,
        ),
        capture_parity(
            "modal-over-detail",
            PARITY_GUARDED_AND_MODAL_APP,
            p,
            &["open-detail", "open-modal-from-detail"],
            false,
        ),
        capture_parity(
            "nested-modal",
            PARITY_GUARDED_AND_MODAL_APP,
            p,
            &["open-modal", "open-nested-modal"],
            false,
        ),
        capture_parity(
            "tabbed-push-with-inactive-tab",
            PARITY_TABBED_APP,
            p,
            &["open-item", "tab-settings", "open-sub", "tab-inbox"],
            false,
        ),
        capture_parity(
            "wide-split-col1-push",
            PARITY_WIDE_SPLIT_APP,
            (840.0, 600.0),
            &["open-first", "open-next-7"],
            false,
        ),
    ];
    let parity_file = stage.path().join("engine-parity.bin");
    write_parity_fixture(&parity_file, &parity_cases);

    let script = r#"
set -euo pipefail
hybrid_root="$1"
stage="$2"
parity_file="$3"

case "$(uname -s)" in
    Linux) default_sdk="$HOME/Android/Sdk" ;;
    Darwin) default_sdk="$HOME/Library/Android/sdk" ;;
    *) echo "unsupported OS" >&2; exit 77 ;;
esac
sdk="${ANDROID_HOME:-$default_sdk}"
android_jar=$(ls "$sdk"/platforms/android-3[4-9]/android.jar "$sdk"/platforms/android-[4-9][0-9]/android.jar 2>/dev/null | sort -V | tail -1 || true)
if [ -z "$android_jar" ] || [ ! -f "$android_jar" ]; then
    echo "API 34+ android.jar not found under $sdk/platforms (exit 77)" >&2
    exit 77
fi
if ! command -v java >/dev/null 2>&1 || ! command -v javac >/dev/null 2>&1; then
    echo "java/javac unavailable (exit 77)" >&2
    exit 77
fi

kotlinc="${KOTLINC:-/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc}"
if [ ! -x "$kotlinc" ] && [ -x "$HOME/.local/kotlinc/bin/kotlinc" ]; then
    kotlinc="$HOME/.local/kotlinc/bin/kotlinc"
fi
if [ ! -x "$kotlinc" ] && command -v kotlinc >/dev/null 2>&1; then
    kotlinc=$(command -v kotlinc)
fi
kotlin_compiler_jar=""
if [ ! -x "$kotlinc" ] && [ -d "$HOME/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-compiler-embeddable" ]; then
    kotlin_compiler_jar=$(ls -1 "$HOME"/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-compiler-embeddable/*/*/kotlin-compiler-embeddable-*.jar 2>/dev/null | sort -V | tail -1 || true)
fi
kotlin_stdlib="${KOTLIN_STDLIB:-/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/lib/kotlin-stdlib.jar}"
if [ ! -f "$kotlin_stdlib" ] && [ -x "$kotlinc" ]; then
    kdir=$(CDPATH= cd -- "$(dirname -- "$kotlinc")/.." && pwd)
    [ -f "$kdir/lib/kotlin-stdlib.jar" ] && kotlin_stdlib="$kdir/lib/kotlin-stdlib.jar"
fi
if [ ! -f "$kotlin_stdlib" ] && [ -d "$HOME/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-stdlib" ]; then
    kotlin_stdlib=$(ls -1 "$HOME"/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-stdlib/*/*/kotlin-stdlib-*.jar 2>/dev/null | grep -v -- "-sources\|-javadoc" | sort -V | tail -1 || true)
fi
if [ ! -f "$kotlin_stdlib" ] || { [ ! -x "$kotlinc" ] && [ -z "$kotlin_compiler_jar" ]; }; then
    echo "Kotlin compiler/stdlib unavailable (exit 77)" >&2
    exit 77
fi

run_kotlinc() {
    local out_dir="$1"
    shift
    local cp="$android_jar:$kotlin_stdlib:$out_dir"
    if [ -n "$kotlin_compiler_jar" ]; then
        local gradle_cache="$HOME/.gradle/caches/modules-2/files-2.1"
        local compiler_cp="$kotlin_compiler_jar:$kotlin_stdlib"
        for extra in \
            "$gradle_cache"/org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm/*/*/kotlinx-coroutines-core-jvm-*.jar \
            "$gradle_cache"/org.jetbrains.kotlin/kotlin-script-runtime/*/*/kotlin-script-runtime-*.jar \
            "$gradle_cache"/org.jetbrains.kotlin/kotlin-reflect/*/*/kotlin-reflect-*.jar \
            "$gradle_cache"/org.jetbrains/annotations/*/*/annotations-*.jar; do
            [ -f "$extra" ] || continue
            case "$extra" in *-sources.jar|*-javadoc.jar) continue ;; esac
            compiler_cp="$compiler_cp:$extra"
        done
        java -cp "$compiler_cp" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
            -jvm-target 17 -no-stdlib -no-reflect -classpath "$cp" -d "$out_dir" "$@"
    else
        "$kotlinc" -jvm-target 17 -no-reflect -classpath "$cp" -d "$out_dir" "$@"
    fi
}

java_dir="$hybrid_root/app/src/main/java/exact/android"

# 1. Compile zero-cost stub Kotlin graph (matching apps/hello --core).
mkdir -p "$stage/stub-classes"
stub_sources=()
for f in "$java_dir"/*.kt; do
    base=$(basename "$f")
    [ "$base" = "Tier2Shaper.kt" ] && continue
    stub_sources+=("$f")
done
run_kotlinc "$stage/stub-classes" "${stub_sources[@]}"

# 2. Compile dialog-only Kotlin graph (matching apps/apple-alerts and defect_dropped_back_or_dismissal_focus):
#    real dialogs/ExactDialogHost.kt + ExactPredictiveBackStub.kt (zero route predictive-back code).
mkdir -p "$stage/dialog-only-classes"
dialog_only_sources=()
for f in "$java_dir"/*.kt; do
    base=$(basename "$f")
    case "$base" in
        Tier2Shaper.kt|ExactDialogHostStub.kt) continue ;;
    esac
    dialog_only_sources+=("$f")
done
dialog_only_sources+=("$java_dir/dialogs/ExactDialogHost.kt" "$java_dir/dialogs/SheetPredictiveBackState.kt")
run_kotlinc "$stage/dialog-only-classes" "${dialog_only_sources[@]}"

# 2b. Compile routed-without-dialogs Kotlin graph (matching apps/notes --core):
#     real predictiveback/*.kt + ExactDialogHostStub.kt (zero dialog host code).
mkdir -p "$stage/routed-only-classes"
routed_only_sources=()
for f in "$java_dir"/*.kt; do
    base=$(basename "$f")
    case "$base" in
        Tier2Shaper.kt|ExactPredictiveBackStub.kt) continue ;;
    esac
    routed_only_sources+=("$f")
done
for f in "$java_dir/predictiveback/"*.kt; do
    routed_only_sources+=("$f")
done
run_kotlinc "$stage/routed-only-classes" "${routed_only_sources[@]}"

# 3. Compile full Kotlin graph (all opt-in hosts except world) + PredictiveBackTest.kt.
mkdir -p "$stage/full-classes"
full_sources=()
for f in "$java_dir"/*.kt; do
    base=$(basename "$f")
    case "$base" in
        ExactSymbolStub.kt|ImageStoreStub.kt|Tier2HostStub.kt|DeadlineWakeStub.kt|ExactVideoHostStub.kt|ExactFontRegistryStub.kt|ExactDialogHostStub.kt|ExactPredictiveBackStub.kt)
            continue
            ;;
    esac
    full_sources+=("$f")
done
full_sources+=(
    "$java_dir/clock/DeadlineWake.kt"
    "$java_dir/video/ExactVideoHost.kt"
    "$java_dir/dialogs/ExactDialogHost.kt"
    "$java_dir/dialogs/SheetPredictiveBackState.kt"
    "$java_dir/fonts/ExactFontRegistry.kt"
    "$java_dir/symbols/ExactSymbolRenderer.kt"
)
for f in "$java_dir/predictiveback/"*.kt "$java_dir/images/"*.kt "$java_dir/tier2/"*.kt; do
    full_sources+=("$f")
done
full_sources+=("$hybrid_root/tests/jvm/PredictiveBackTest.kt")
run_kotlinc "$stage/full-classes" "${full_sources[@]}"

# 4. Compile JVM graphics stubs and execute PredictiveBackTest with real engine wire parity cases.
mkdir -p "$stage/jvm-stubs"
stub_java=()
while IFS= read -r jf; do
    stub_java+=("$jf")
done < <(find "$hybrid_root/tests/jvm/stubs" -name '*.java' | sort)
if [ "${#stub_java[@]}" -gt 0 ]; then
    javac -source 17 -target 17 -cp "$android_jar" -d "$stage/jvm-stubs" "${stub_java[@]}"
fi
java -cp "$stage/full-classes:$stage/jvm-stubs:$kotlin_stdlib:$android_jar" exact.android.PredictiveBackTest "$parity_file"
"#;

    let out = Command::new("bash")
        .args(["-c", script, "pb-jvm"])
        .arg(&root)
        .arg(stage.path())
        .arg(&parity_file)
        .output()
        .expect("invoke bash for PredictiveBackTest");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(77) {
        eprintln!("Android SDK / Kotlin compiler unavailable (exit 77):\n{stderr}");
        std::process::exit(77);
    }
    assert!(
        out.status.success(),
        "PredictiveBackTest compile/run failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("PredictiveBackTest: all 9 suites passed"),
        "missing pass banner in stdout:\n{stdout}"
    );
}
