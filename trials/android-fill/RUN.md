# Running `android-fill` on a Pixel 5 (LLP 1207 D5)

This binary measures two hostless quantities on the shipping UI engine (`engine/interim` through
`engine/api`) without an APK, JNI, or Kotlin host:

1. **Virtualized list fill turn time (`--mode fill`):** wall time, thread CPU time, revision bytes,
   rows created/destroyed, and kernel, layout, measurement and last-instance-update counters for 200 steady-state scroll
   reports on `apps/apple-list` (4,000 synthetic `Page` rows, 44 dp/row), each crossing the mounted
   window's edge by 8–12 rows.
   - **Text shaping cost is NOT included:** this binary uses the same hostless monospace stand-in
     measurer (`StandInFont`, matching `engine/cost::Font`) used by hostless tests. Real Android
     text shaping (`TextRunShaper` / `StaticLayout`) is the subject of the next reading.
2. **Main-thread scene snapshot application (`--mode apply`):** `exact_scene::Snapshot::apply`
   timed separately on the same 10-row `apps/apple-list` delta revisions applied to snapshots
   holding exactly **100**, **1,000**, and **8,000** retained nodes (constructed via
   `exact_kernel::Kernel` and `exact_scene::walk`, with alternating styled card containers and text
   labels populating `Paint`, `Text`, `Font`, and `TextColour` side tables).

---

## 1. Pass-line arithmetic

### Display, app, and mounted window

- **Target display:** Pixel 5 at **90 Hz** (`11.11 ms` per frame; `1080 × 2340 px` at `2.75×` /
  440 dpi = `393 × 851 dp`).
- **App & viewport:** `apps/apple-list/app.contract` at `DEFAULT_VIEWPORT` (`390 × 844 dp`), row
  height **`44 dp`** (`height=44`, `estimated-item-height=44`).
- **List scrollport & mounted window:** the list's measured scrollport height is **`776 dp`**
  (`776 / 44 = 17.64` visible rows). Under `runner/src/instance/collection/mod.rs` (`lead()` with
  `CollectionFill::default()`, i.e. zero velocity), the engine mounts **1.0× scrollport behind +
  1.0× visible + 1.0× scrollport ahead** (`54` mounted rows steady-state: ~18 behind, ~18 visible,
  **~18 rows / `776 dp` mounted ahead** of the visible bottom edge).

### Fling velocity assumption and source

- **Hard cap source:** AOSP `android.view.ViewConfiguration.MAXIMUM_FLING_VELOCITY` =
  **`8,000 dp/s`** (`22,000 physical px/s` on Pixel 5 at `2.75×`).
- **Typical hard human thumb fling:** **`4,000 dp/s`** (`11,000 physical px/s`, half the AOSP cap).

| Fling speed | Rows / s (`44 dp/row`) | Rows / 90 Hz frame | Ahead runway (`776 dp`, ~18 rows) | Time to consume 8 rows (`352 dp`) | Time to consume 10 rows (`440 dp`) | Time to consume 12 rows (`528 dp`) | Steady budget per row |
|---|---:|---:|---:|---:|---:|---:|---:|
| `4,000 dp/s` (hard thumb fling) | `90.9` | `1.01` | `194.0 ms` (`17.5` frames) | `88.0 ms` | `110.0 ms` | `132.0 ms` | `11.00 ms/row` |
| `8,000 dp/s` (AOSP max fling) | `181.8` | `2.02` | `97.0 ms` (`8.7` frames) | `44.0 ms` | `55.0 ms` | `66.0 ms` | `5.50 ms/row` |

### Pass lines

1. **Worker fill** on the Pixel 5 small core (`--mode fill --pin 0`).
   At a fling speed of 8,000 dp/s the report arrives after spending `44 × rows per step` dp of
   the 776 dp lead. Ignoring extra lead from partial-row rounding, the time left in milliseconds
   is `(776 − 44 × rows per step) / 8`. Reserve 12 ms for presentation, slightly more than
   one 90 Hz frame. The maximum is the remaining time less that reserve. The p95 pass line
   budgets 1.50 ms/row for the worker and keeps the original 15 ms line for 10 rows.

   | Rows per step | Lead remaining | Time remaining | Maximum fill time | Pass p95 | Amber p95 ceiling |
   |---:|---:|---:|---:|---:|---:|
   | 8 | 424 dp | 53 ms | 41 ms | 12 ms | 20 ms |
   | 10 | 336 dp | 42 ms | 30 ms | 15 ms | 25 ms |
   | 12 | 248 dp | 31 ms | 19 ms | 18 ms | 19 ms |

   - **Pass** when max is at or below the maximum fill time and p95 is at or below the pass p95.
   - **Amber** when max is at or below the maximum fill time and p95 is above the pass p95
     and at or below the amber ceiling. The ceiling is 2.50 ms/row capped at the maximum fill time.
   - **Fail** when max exceeds the maximum fill time or p95 exceeds the amber ceiling.

2. **Main-thread `Snapshot::apply`** on the Pixel 5 prime core (`--mode apply --pin 7`) and unpinned.
   The main thread shares one 11.11 ms frame across `OverScroller`, input, `Snapshot::apply`,
   `RenderNode` recording, and HWUI sync. At each retained size, pass is p95 ≤ 1.50 ms.
   A p95 above 1.50 ms fails.

---

## 2. Pixel 5 CPU topology and thermal checks

Pixel 5 uses a Qualcomm Snapdragon 765G (SM7250), octa-core ARM64:

| Logical CPUs | Cluster | Microarchitecture | Expected `cpuinfo_max_freq` | Role in this reading |
|---|---|---|---|---|
| `cpu0`–`cpu5` | Little (6 cores) | Kryo 475 Silver (Cortex-A55) | `1804800` kHz (`1.80 GHz`) | Worker thread during fast fling (`--pin 0`) |
| `cpu6` | Big / Gold (1 core) | Kryo 475 Gold (Cortex-A76) | `2208000` kHz (`2.21 GHz`) | Secondary big core |
| `cpu7` | Prime (1 core) | Kryo 475 Prime (Cortex-A76) | `2400000` kHz (`2.40 GHz`) | Main/render thread baseline (`--pin 7`) |

Always verify core indices and frequencies directly from sysfs before pinning (never assume core
numbering on another phone model):

```sh
adb shell 'getprop ro.product.model; getprop ro.build.version.release; getprop ro.soc.model'
adb shell 'for c in /sys/devices/system/cpu/cpu[0-9]*; do
  printf "%s\tmax=%s\tcur=%s\tgov=%s\n" \
    "${c##*/}" \
    "$(cat "$c/cpufreq/cpuinfo_max_freq" 2>/dev/null || echo -)" \
    "$(cat "$c/cpufreq/scaling_cur_freq" 2>/dev/null || echo -)" \
    "$(cat "$c/cpufreq/scaling_governor" 2>/dev/null || echo -)"
done'
```

### Thermal & battery state (record before AND after every run)

Match the cooling discipline of `gpu/vulkan/android-reading`: only take readings when `Thermal
Status` is `0` (NONE) or `1` (LIGHT). If `>= 2` (MODERATE or higher), let the phone rest until it
cools back to `0` or `1`, and record battery temperature (tenths of °C) and level beside every run:

```sh
adb shell 'dumpsys thermalservice | grep "Thermal Status:" | head -1; dumpsys battery | grep -E "^  (level|temperature):"'
```

---

## 3. Pushing and running on the Pixel 5

Build the Android binary in §4, then push it from the repository root.

```sh
adb push trials/android-fill/bin/android-fill-aarch64-linux-android /data/local/tmp/android-fill
adb shell chmod 755 /data/local/tmp/android-fill
```

Compare the SHA-256 on the phone with the digest printed by the Android build commands.

```sh
adb shell sha256sum /data/local/tmp/android-fill
```

### Fill runs (virtualized list window moves, 200 steps after 20 warm-up steps)

Record thermal & battery state before and after each block. Take all three placements (small core,
big core, unpinned) at 10 rows/step, plus 8 and 12 rows/step on the small core:

```sh
# 1. Pinned to a small core (Cortex-A55, cpu0) — primary load-bearing reading
adb shell /data/local/tmp/android-fill --mode fill --pin 0 --rows-per-step 10 --steps 200 --warm 20 > pixel5-fill-cpu0-r10.jsonl
adb shell /data/local/tmp/android-fill --mode fill --pin 0 --rows-per-step 8  --steps 200 --warm 20 > pixel5-fill-cpu0-r8.jsonl
adb shell /data/local/tmp/android-fill --mode fill --pin 0 --rows-per-step 12 --steps 200 --warm 20 > pixel5-fill-cpu0-r12.jsonl

# 2. Pinned to the prime big core (Cortex-A76, cpu7) — upper-bound comparison
adb shell /data/local/tmp/android-fill --mode fill --pin 7 --rows-per-step 10 --steps 200 --warm 20 > pixel5-fill-cpu7-r10.jsonl

# 3. Unpinned — Android scheduler default
adb shell /data/local/tmp/android-fill --mode fill --rows-per-step 10 --steps 200 --warm 20 > pixel5-fill-unpinned-r10.jsonl
```

### Snapshot::apply runs (100, 1,000, and 8,000 retained nodes)

```sh
# 4. Main-thread big core (cpu7)
adb shell /data/local/tmp/android-fill --mode apply --pin 7 --rows-per-step 10 --steps 200 --warm 20 --retained 100,1000,8000 > pixel5-apply-cpu7.jsonl

# 5. Small core (cpu0) — worst-case throttled / contended main thread
adb shell /data/local/tmp/android-fill --mode apply --pin 0 --rows-per-step 10 --steps 200 --warm 20 --retained 100,1000,8000 > pixel5-apply-cpu0.jsonl

# 6. Unpinned
adb shell /data/local/tmp/android-fill --mode apply --rows-per-step 10 --steps 200 --warm 20 --retained 100,1000,8000 > pixel5-apply-unpinned.jsonl
```

### Inspecting summaries and cleaning up

Output is JSONL, with one record per measured step and a summary per fill or retained target.
`--mode all` chooses a viewport that fits the smallest retained target, measures fill once, and
replays those captured deltas for every target. Fill-only runs use the requested viewport.
Use fill-only runs at 390 × 844 dp for the fill pass lines above. In combined runs,
`captured_revision` on each apply step names the fill step's `revision`. Apply may add a root
reference for the retained sibling. Each apply step reports its pre-apply node and side-table row
counts. The summary's side-table breakdown describes the first timed step.

`last_instance_update` reports the runner's counts from its most recent instance update at the
end of the measured fill turn. It includes node visits and binding evaluations. A later update
can reuse rows and report zero visits or evaluations even when the turn published a fill. Instruction
counts are null when unavailable or when the counter ran for only part of the interval. The
instruction summary uses the intervals with complete counts.

Extract the summary lines.

```sh
grep '"kind":"summary"\|"kind":"apply_summary"' pixel5-*.jsonl
```

Remove the binary from `/data/local/tmp` when finished:

```sh
adb shell rm -f /data/local/tmp/android-fill
```

---

## 4. Rebuilding the binaries

Run these commands from the repository root. The build copies the executables from Cargo's
target directory to the local, ignored `trials/android-fill/bin/` directory.

### Host release

```sh
(
  CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=16 \
    cargo build --release --locked --manifest-path trials/android-fill/Cargo.toml || exit
  mkdir -p trials/android-fill/bin || exit
  install -m 755 trials/android-fill/target/release/android-fill \
    trials/android-fill/bin/android-fill-host || exit
  wc -c < trials/android-fill/bin/android-fill-host
  shasum -a 256 trials/android-fill/bin/android-fill-host
)
```

The x86_64 Linux host build is 6,829,384 bytes with SHA-256
`71ab914bfff1c3ed588c790e8b4fab46809b3e79fc067cba93dd6bdc86243a00`.

### Android arm64 release (API 31)

Install Rust target `aarch64-linux-android` and set `ANDROID_NDK_HOME` to Android NDK
`27.1.12297006`. Run the following to build the artifact for §3 and record its size and digest.

```sh
(
  rustup target add aarch64-linux-android || exit
  case "$(uname -s)" in
    Darwin) ndk_host=darwin-x86_64 ;;
    Linux)  ndk_host=linux-x86_64 ;;
    *)      printf '%s\n' 'Build with the macOS or Linux Android NDK.' >&2; exit 1 ;;
  esac
  android_fill_tools="${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/$ndk_host/bin"
  CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=16 \
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$android_fill_tools/aarch64-linux-android31-clang" \
    CC_aarch64_linux_android="$android_fill_tools/aarch64-linux-android31-clang" \
    AR_aarch64_linux_android="$android_fill_tools/llvm-ar" \
    cargo build --release --locked --target aarch64-linux-android \
      --manifest-path trials/android-fill/Cargo.toml || exit
  mkdir -p trials/android-fill/bin || exit
  install -m 755 trials/android-fill/target/aarch64-linux-android/release/android-fill \
    trials/android-fill/bin/android-fill-aarch64-linux-android || exit
  wc -c < trials/android-fill/bin/android-fill-aarch64-linux-android
  shasum -a 256 trials/android-fill/bin/android-fill-aarch64-linux-android
)
```

Both release builds use the profile in `trials/android-fill/Cargo.toml`. It takes `opt-level = "z"`,
`lto = "fat"` and `opt-level = 3` on `exact-kernel`, `exact-runner` and `taffy` from
`toolchain/device/release.toml`, and `codegen-units = 1` and `panic = "abort"` from root
`Cargo.toml`. The trial sets `strip = true`, so Cargo strips the binary when it builds the release.
The shared device recipe keeps `strip = false` while Cargo compiles, so the packaging path can read
the linked symbols; it strips the library afterwards.

## Reading on a Pixel 5

Android 14, thermal status 0, 28.6 C before and after. These readings were taken with the binary
before this pass's fixes. The verdicts use the pass lines shown with the readings.

### Fill: the engine turn that moves a virtualized list's window (apps/apple-list, 54 mounted rows)

| Placement | Rows a step | p50 ms | p95 ms | max ms | ms a row (p95) | Pass line (pre-committed) | Verdict |
|---|---:|---:|---:|---:|---:|---|---|
| small core (cpu0, A55) | 10 | 3.78 | 4.14 | 5.60 | 0.41 | p95 <= 15, max <= 30 | PASS |
| small core, repeat | 10 | 3.89 | 4.19 | 5.76 | 0.42 | same | PASS |
| small core | 8 | 3.31 | 3.58 | 4.61 | 0.45 | p95 <= 12 | PASS |
| small core | 12 | 4.34 | 4.69 | 7.23 | 0.39 | p95 <= 18 | PASS |
| prime core (cpu7, A76) | 10 | 1.10 | 1.16 | 1.20 | 0.12 | (comparison) | |
| unpinned (ran on cpu7) | 10 | 1.08 | 1.13 | 1.15 | 0.11 | (comparison) | |

3.84 million instructions a 10-row turn on every placement.

### Apply: Snapshot::apply of the same 10-row change (1,888 B) onto a retained scene

| Placement | Retained nodes | p50 ms | p95 ms | max ms | Pass line | Verdict |
|---|---:|---:|---:|---:|---|---|
| prime core (cpu7) | 100 | 0.143 | 0.149 | 0.164 | p95 <= 1.5 | PASS |
| prime core | 1,000 | 0.300 | 0.318 | 0.443 | p95 <= 1.5 | PASS |
| prime core | 8,000 | 2.35 | 2.42 | 2.95 | p95 <= 1.5 | FAIL |
| small core (cpu0) | 100 | 0.351 | 0.384 | 0.483 | | |
| small core | 1,000 | 0.871 | 0.919 | 1.40 | | |
| small core | 8,000 | 10.81 | 11.30 | 13.18 | | a whole 90 Hz frame |
| unpinned (cpu7) | 8,000 | 2.36 | 2.44 | 2.95 | | |

Instructions: 0.48 M at 100 nodes, 1.15 M at 1,000, 6.33 M at 8,000, for the same 10-row change:
apply's cost follows the retained scene, not the change (it clones the side tables). At 8,000
nodes apply costs more than the engine's whole fill turn.

## Unpinned host readings (x86_64 Linux)

Each run measures 200 steps after 20 warm-up steps. From the repository root, extract the six
summary records with the same build used above.

```sh
(
  for rows in 8 10 12; do
    trials/android-fill/bin/android-fill-host --mode fill --rows-per-step "$rows" > "host-fill-$rows.jsonl" || exit
  done
  trials/android-fill/bin/android-fill-host --mode apply --retained 100,1000,8000 > host-apply.jsonl || exit
  grep '"kind":"summary"\|"kind":"apply_summary"' host-fill-8.jsonl host-fill-10.jsonl host-fill-12.jsonl host-apply.jsonl
)
```

```jsonl
{"kind":"summary","mode":"fill","app":"apps/apple-list","os":"linux","arch":"x86_64","pinned_cpu":null,"observed_cpu":17,"viewport":[390.0,844.0],"list_port_px":776.0,"row_height_px":44.0,"total_rows":4000,"mounted_rows_steady":54,"retained_nodes_steady":116,"rows_per_step":8,"warm":20,"steps":200,"text_cost_included":false,"turn_wall_us":{"min":391.839,"p50":404.467,"p95":444.717,"max":542.594,"mean":410.176},"per_row_wall_us":{"min":48.979,"p50":50.558,"p95":55.589,"max":67.824,"mean":51.272},"turn_cpu_us":{"min":393.56,"p50":406.24,"p95":446.37,"max":544.307,"mean":411.799},"instructions":null,"rows_created_mean":8.0,"rows_destroyed_mean":8.0,"revision_bytes_mean":1634.385,"kernel_created_mean":16.0,"kernel_destroyed_mean":16.0,"kernel_touched_mean":3.0,"layout_passes_mean":1.0,"text_measures_mean":16.0}
{"kind":"summary","mode":"fill","app":"apps/apple-list","os":"linux","arch":"x86_64","pinned_cpu":null,"observed_cpu":17,"viewport":[390.0,844.0],"list_port_px":776.0,"row_height_px":44.0,"total_rows":4000,"mounted_rows_steady":54,"retained_nodes_steady":116,"rows_per_step":10,"warm":20,"steps":200,"text_cost_included":false,"turn_wall_us":{"min":423.776,"p50":457.167,"p95":555.253,"max":645.329,"mean":465.102},"per_row_wall_us":{"min":42.377,"p50":45.716,"p95":55.525,"max":64.532,"mean":46.51},"turn_cpu_us":{"min":425.489,"p50":458.908,"p95":557.145,"max":647.542,"mean":466.968},"instructions":null,"rows_created_mean":10.0,"rows_destroyed_mean":10.0,"revision_bytes_mean":1944.335,"kernel_created_mean":20.0,"kernel_destroyed_mean":20.0,"kernel_touched_mean":3.0,"layout_passes_mean":1.0,"text_measures_mean":20.0}
{"kind":"summary","mode":"fill","app":"apps/apple-list","os":"linux","arch":"x86_64","pinned_cpu":null,"observed_cpu":93,"viewport":[390.0,844.0],"list_port_px":776.0,"row_height_px":44.0,"total_rows":4000,"mounted_rows_steady":54,"retained_nodes_steady":116,"rows_per_step":12,"warm":20,"steps":200,"text_cost_included":false,"turn_wall_us":{"min":456.535,"p50":496.846,"p95":828.664,"max":849.315,"mean":553.948},"per_row_wall_us":{"min":38.044,"p50":41.403,"p95":69.055,"max":70.776,"mean":46.162},"turn_cpu_us":{"min":458.338,"p50":498.558,"p95":830.806,"max":851.757,"mean":555.894},"instructions":null,"rows_created_mean":12.0,"rows_destroyed_mean":12.0,"revision_bytes_mean":2254.285,"kernel_created_mean":24.0,"kernel_destroyed_mean":24.0,"kernel_touched_mean":3.0,"layout_passes_mean":1.0,"text_measures_mean":24.0}
{"kind":"apply_summary","mode":"apply","os":"linux","arch":"x86_64","pinned_cpu":null,"observed_cpu":93,"capture_viewport":[390.0,620.0],"retained_target":100,"retained_nodes":100,"retained_sides":{"total":111,"texts":48,"fonts":7,"paints":6,"text_colours":7},"rows_per_step":10,"warm":20,"steps":200,"apply_wall_us":{"min":32.669,"p50":33.55,"p95":53.831,"max":61.632,"mean":37.763},"apply_cpu_us":{"min":33.56,"p50":34.452,"p95":55.032,"max":63.025,"mean":38.725},"instructions":null,"revision_bytes_mean":1888.235}
{"kind":"apply_summary","mode":"apply","os":"linux","arch":"x86_64","pinned_cpu":null,"observed_cpu":93,"capture_viewport":[390.0,620.0],"retained_target":1000,"retained_nodes":1000,"retained_sides":{"total":1911,"texts":498,"fonts":457,"paints":456,"text_colours":457},"rows_per_step":10,"warm":20,"steps":200,"apply_wall_us":{"min":145.819,"p50":161.322,"p95":173.681,"max":222.113,"mean":162.461},"apply_cpu_us":{"min":147.621,"p50":163.215,"p95":175.323,"max":224.978,"mean":164.247},"instructions":null,"revision_bytes_mean":1888.235}
{"kind":"apply_summary","mode":"apply","os":"linux","arch":"x86_64","pinned_cpu":null,"observed_cpu":93,"capture_viewport":[390.0,620.0],"retained_target":8000,"retained_nodes":8000,"retained_sides":{"total":15911,"texts":3998,"fonts":3957,"paints":3956,"text_colours":3957},"rows_per_step":10,"warm":20,"steps":200,"apply_wall_us":{"min":447.362,"p50":463.175,"p95":479.279,"max":743.987,"mean":465.749},"apply_cpu_us":{"min":448.442,"p50":464.317,"p95":480.701,"max":746.571,"mean":466.973},"instructions":null,"revision_bytes_mean":1888.235}
```
