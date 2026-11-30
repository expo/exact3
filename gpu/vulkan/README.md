# Vulkan executor

The executor implements the device interface over one Vulkan 1.1 or later graphics queue. The device profile selects dynamic rendering or cached render passes, second- or first-generation barriers and copies, sized bindings where available, and timeline semaphores or fences. The corpus and its development counters share one test executable. Cargo bakes and embeds the shaders when compiling the executable. Running it needs the system Vulkan loader, a driver and the platform runtime libraries.

## Linux software driver

On Ubuntu 24.04 x86-64, `bun gpu/scripts/vulkan-environment.mjs [--dir <directory>]` installs the loader, the Lavapipe software driver, the Khronos validation layer, `vulkaninfo` and the bake's `spirv-val` in user space, each pinned by version and SHA-256, and prints the environment; `--check` holds an installation to the pins without changing it.
The rows then need `VK_DRIVER_FILES`, `VK_LAYER_PATH`, `LD_LIBRARY_PATH`, `PATH`, `EXACT_SPIRV_VAL` and `MESA_SHADER_CACHE_DISABLE` as it prints them (`eval "$(bun gpu/scripts/vulkan-environment.mjs)"`).

## Qualification

Run from the repository root with that environment. On a hardware host the loader can discover its installed ICD. Set `EXACT_SPIRV_VAL` if the pinned validator is outside `PATH`.

```sh
VK_LAYER_PATH=/dev/null cargo test --manifest-path gpu/Cargo.toml -p exact-gpu-vulkan --features corpus --lib -- --include-ignored --skip validated_ --nocapture --test-threads=1
EXACT_VULKAN_VALIDATION=1 cargo test --release --manifest-path gpu/Cargo.toml -p exact-gpu-vulkan --features corpus --lib -- --include-ignored --nocapture --test-threads=1
```

The development run covers parity, a short generated set, injected driver failures and native call counts. Its layer override keeps the reference's development defaults from enabling the old layer during the unpacked-upload workloads, and it skips the `validated_` tests, which always open the Khronos layer. The release run enables core, synchronization and best-practice validation in the Vulkan executor and compares its readbacks with the reference on the same adapter, over the fixtures and 5,120 generated sequences. It requires the Khronos layer. Both runs print the adapter, driver and driver version each executor used, followed by the Vulkan executor’s effective API and selected profile. The hourly units check the driver and the tools before starting.

To carry the development test, run the first command with Cargo's `--no-run` option before `--` and take the executable Cargo prints under `gpu/target/debug/deps/`. Run that file with `--include-ignored --skip validated_ --nocapture --test-threads=1` and `VK_LAYER_PATH=/dev/null`; the release executable built the same way runs every test with `EXACT_VULKAN_VALIDATION=1` where the layer is installed. A host using the installed driver also needs `VK_DRIVER_FILES` and `LD_LIBRARY_PATH` from that environment. The validator and shader translator are build inputs for the embedded native fixtures. The reference executor in the test retains its WGSL path.

Every row that opens a validated device runs on one test thread. The Khronos layer (1.3.275) keeps a record of every instance and device of the process in one map. Its entry points read that map without a lock, and creating or destroying an instance or device changes it, so a call on one thread can read through a record another thread has just freed. On four test threads the development suite faults there, in the reference executor's pipeline-barrier call while another test opens a device for each sequence, with no call of this executor on any thread. `ffi::layer_fault` is the sequence with neither executor: two idle validated instances, three threads that each read their own adapter's properties, and a fourth that creates and destroys an instance 4,000 times. It ended in a fault inside the layer in 30 of 30 runs on the software driver and in 30 of 30 on Mesa RADV, so the fault does not depend on the driver.

```sh
EXACT_VULKAN_LAYER_FAULT=1 cargo test --manifest-path gpu/vulkan/Cargo.toml --lib -- --ignored --exact ffi::layer_fault::validated_instances_on_two_threads_fault_in_the_layer
```

Without the variable the test returns at once, so a row that includes ignored tests outlives it.

The late-completion row repeats release conformance and the counted development tests for every delayed schedule.

```sh
for late in 1 2 3 seed:1; do
  EXACT_VULKAN_LATE=$late EXACT_VULKAN_VALIDATION=1 cargo test --release --manifest-path gpu/Cargo.toml -p exact-gpu-vulkan --features corpus --lib -- --include-ignored --nocapture --test-threads=1 &&
  EXACT_VULKAN_LATE=$late EXACT_VULKAN_VALIDATION=1 cargo test --manifest-path gpu/Cargo.toml -p exact-gpu-vulkan --features corpus --lib -- --include-ignored --nocapture --test-threads=1 qualification:: lifetimes:: corpus::draw_work || exit 1
done
```

The hourly profile matrix is declared in [gpu-vulkan-profiles.toml](../../loop/tables/units/gpu-vulkan-profiles.toml). Set `EXACT_VULKAN_PROFILE=vulkan11` when running any of the three rows on the software driver to cap the API at Vulkan 1.1.128 and restrict the extension list to `VK_KHR_create_renderpass2`, `VK_KHR_maintenance1` and `VK_KHR_swapchain`. Core feature flags and format limits come from the executing adapter. The unrestricted selection runs when the variable is unset. `adreno620`, `minimum11`, `render_pass1` and `narrow_formats` name stated device models (`src/ffi/model.rs`), which narrow the API, extensions, optional core features, limits and format features the driver reports; `corpus::model_tests` runs the generated device frames on the unrestricted device and on every model in one process, and fails when a frame is refused after a Vulkan call, differs from the reference on the unrestricted device, or reaches the driver with anything the model does not support. The profile and completion environment variables affect test executables only.

## Surface qualification

Open `VulkanDevice::with_surfaces` for the selected window system. Attach an owned native window with `attach_native_surface`, or attach a headless surface with `attach_headless_surface`. The texture passed to `PresentTarget::Surface` has the attached extent and RGBA8 or BGRA8 format. `resize_surface` takes the new pixel extent. After an out-of-date result, the next frame queries and replaces the chain at the last extent. A changed extent waits for the host size event. Every refusal ends with a fix the host can make in the state it is in.

A resize passes the current chain as `oldSwapchain`. Before replacing a second chain, the device finishes the retired one. Detach waits for the queue and every outstanding native acquire and present fence, then releases the chains, native surface and window owner. Keep the window and display handles valid until detach succeeds. A lost native surface stays attached through device recovery. Detach it and attach its replacement on the live generation.

A missed one-second bound or device loss stops the generation. Every window and frame gets the loss and a recovery action. Call `recover_device` to open a new device on the instance and rebuild each usable window. A window whose current extent differs from its requested extent stays attached without a chain. Resize it to the current extent. A failed recovery retains all attachments for a retry. Final closure retries transient allocation errors within its original deadline. If completion and native loss are both unconfirmed, the host receives a diagnostic on standard error naming the whole generation retained until process exit.

The blocking test `cargo test --offline --manifest-path gpu/vulkan/Cargo.toml --test presentation` exercises the production presentation and generation code with an in-memory queue. It samples the two-window machine and separately walks every three-present ordering of three images on the two windows. Each ordering closes successfully and misses each outstanding fence in turn. The blocking sample cycles through all three image indices on each chain. The hourly walk replays each enabled prefix from a fresh device. It compares replies, both chain identities, fence obligations by image and the serial covered by queue idle. Destruction is checked through teardown. A subprocess owns each subtree so a deliberately abandoned generation ends with the process.

The walk starts with one accepted present on the first of two attached windows. Core WSI also starts with three outstanding rendering slots. One step is a host call with its native answer. A second non-default result that continues the same call costs the second step. Depth two includes every enabled prefix, both query passes, each allocation occurrence, both windows in recovery, transient final-close retries and faults after a successful suboptimal acquisition. A resize changes the host extent. Rendering consumes the original acquisition semaphore only when submitted. The native walk reads the acquisition order from three presents on a probe chain. Longer paths carry surface loss and a changed window extent through a missed frame bound, replace a retired chain after an unqueued memory error, and close while an idle worker's return is withheld. On four-image headless chains the core walk visited 707 states in 64,571 sequences and the fenced walk visited 755 states in 80,457 sequences, with all replies and obligations agreeing. Each total includes five directed paths beyond the depth-two enumeration. The held-front sweep also withholds the displayed image. Run the declared commands in `gpu-vulkan-surface-law.toml` and `gpu-vulkan-surfaces.toml` under the validation layer.

### Window-system doubles

| Boundary | Behavior supplied by the test |
| --- | --- |
| In-memory queue | Acquisition and rendering complete immediately. Acquisition returns the selected available image of a three-image chain. The ledger retains each queued present and its semaphore until a wait collects that image's fence. An explicit native loss ends the generation. |
| Immediate and persistent status | The underlying acquire and present run on real swapchains. A rejection can be one-shot or persist until recreation. Out-of-date status can persist on a chain. Surface loss and a window's current extent belong to the native surface and survive device replacement. |
| Held front image | A private native acquisition holds the displayed image. It finishes its acquire fence before issuing another native acquisition or handing its semaphore and fence to a caller. A failed wait retains the pair. Closure must finish the private acquire fence and propagates a failed wait. |
| Suboptimal and unchanged extent | One profile reports suboptimal on successful acquisitions. Another invalidates a selected chain at its existing extent. Tests can narrow the reported extent or present-mode list and refuse a second surface on a window or a second chain beside a retired one. |
| Fenced | Every queued present arms a fence. A simulated signal requires a successful native queue idle after the present and the driver fence too when one was passed. Scripted delays only withhold signals. An unqueued memory error leaves its fence unarmed. The native fenced walk passes and waits the driver fence directly. On a headless surface that offers no compatible modes, its fixture creates a fixed FIFO chain without the optional mode list. It accepts the best-practices advisory for that omission and checks every other warning and error. |
| Native failures and completion | Failures are dealt at a named call and occurrence. A queued scripted rejection still executes the physical present. A scripted memory failure leaves the image acquired. An unclassified scripted present enqueues nothing. Its fence cannot prove closure. Before returning synthetic device loss, the double finishes the real queue and outstanding native fences. A delayed completion read can withhold real completion. Coverage compares acquisition and presentation with the final return at the executor. |
| Real-frame reading | Uses native status, images, semaphores, fences and readbacks. It refuses an armed injection. The layer remains active through destruction. |

The surface sweep runs six WSI profiles for each API profile. On hardware, select its ICD, check the adapter identity and run one suite at a time. The headless suite needs `VK_EXT_headless_surface`.

```sh
for profile in full vulkan11; do
  EXACT_VULKAN_PROFILE=$profile EXACT_VULKAN_VALIDATION=1 cargo test --offline --release --manifest-path gpu/vulkan/Cargo.toml --features corpus --lib -- --include-ignored --nocapture --test-threads=1 || exit 1
  for wsi in immediate persistent held-front suboptimal unchanged-extent fenced; do
    LP_NUM_THREADS=2 EXACT_VULKAN_WSI=$wsi EXACT_VULKAN_PROFILE=$profile cargo test --offline --release --manifest-path gpu/vulkan/Cargo.toml --features corpus,surface-tests --lib -- --include-ignored surfaces:: surface_boundary:: --skip whole_presentation_walk --skip presentation_subtree --skip continuing_native_results_in_one_host_call --nocapture --test-threads=1 || exit 1
  done
done
```

A host with a driver and no compiler runs the two executables Cargo prints for `--no-run`. Where the Khronos layer is not installed, put its library and manifest in one directory and name that directory in both `VK_LAYER_PATH` and `LD_LIBRARY_PATH`, because the manifest names the library without a path. A run writes the driver's shader cache and the layer's validation cache under the user's cache directory. Set `XDG_CACHE_HOME` to keep both in a directory of the run.

On a Linux display host, select the hardware ICD, provide a live X display in `DISPLAY` and run the window test in its own process. It maps a 320 × 240 window, presents twelve frames, resizes to 400 × 300, reads the final picture where supported and detaches. Its validation log includes destruction. A missing display fails the test. The second command requires an ICD with VK_EXT_swapchain_maintenance1 and verifies a signalled present fence through resize and teardown. Headless qualification does not execute the display present-fence path.

```sh
cargo test --release --manifest-path gpu/vulkan/Cargo.toml --features xlib-test --lib surfaces::validated_xlib_window_and_resize -- --exact --ignored --nocapture
cargo test --release --manifest-path gpu/vulkan/Cargo.toml --features xlib-test --lib surfaces::validated_xlib_present_fences_and_resize -- --exact --ignored --nocapture
```

Where a present fence is passed, the executor reads the present-mode capability query and then the core query, and takes the chain's extent bounds from the core query. The layer holds a chain's extent to the core query it last saw. With only the present-mode query, the chain made after a window resize is reported under `VUID-VkSwapchainCreateInfoKHR-pNext-07781` against the earlier extent, which both display checks read in ten of ten runs.

Both checks passed ten times each on a Radeon 680M under Mesa RADV 25.2.8 with no monitor connected. The instance reported `VK_EXT_surface_maintenance1` and the device `VK_EXT_swapchain_maintenance1`, so the present-fence path ran, and the second check saw a signalled native present fence in every run. The surface reported IMMEDIATE, MAILBOX, FIFO and FIFO_RELAXED, a minimum of three images and no maximum, and a FIFO chain returned three images with transfer-source usage. Each run presented twelve frames, compared 307,200 bytes per frame, resized, compared the final picture and detached with an empty validation log. No frame reported out of date or suboptimal, so native invalidation has not been read on a display.

The display was a 1280 × 800 virtual monitor at 60 Hz of a headless compositor, reached through an X server running as that compositor's client:

```sh
dbus-run-session -- gnome-shell --headless --no-x11 --virtual-monitor 1280x800 --wayland-display <name> &
WAYLAND_DISPLAY=<name> Xwayland :<n> -geometry 1280x800 -noreset -auth <file> &
```

Started outside a desktop session, the compositor's own X server answers no client: the compositor's volume control opens that display from the compositor's main thread and waits there for a server that accepts no connection, so the compositor runs without it.

## Android development executable

From the repository root on a Linux x86-64 build host, set `ANDROID_NDK_HOME` to an installed NDK. Install the Rust `aarch64-linux-android` target and make the pinned host `spirv-val` available before running Cargo.

```sh
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android26-clang"
cargo test --locked --manifest-path gpu/Cargo.toml -p exact-gpu-vulkan --features corpus --target aarch64-linux-android --lib --no-run
```

Set `binary` to the executable Cargo prints under `gpu/target/aarch64-linux-android/debug/deps/`. Use a device with a system Vulkan 1.1 driver.

```sh
adb shell 'mkdir -p /data/local/tmp/exact-vulkan'
adb push "$binary" /data/local/tmp/exact-vulkan/corpus
adb shell 'cd /data/local/tmp/exact-vulkan && chmod 755 corpus && ./corpus --include-ignored --skip validated_ --nocapture --test-threads=1'
```

The development row uses the device’s loader, driver and Android runtime. It needs no files beside the executable because the shader artifacts and fixture data are embedded. The validated and late-completion rows require a device-visible Khronos validation layer. Leave the profile variable unset on hardware so the adapter line records the API, driver and profile the phone actually selects. The `--nocapture` switch prints that line and the parity counts over `adb`.

A driver that fails while compiling a pipeline can take the process with it. The probe tests make each distinct corpus pipeline alone, so each can run in a process of its own: `corpus::probe::probe_names` prints the probe names, and `EXACT_VULKAN_PROBE=<name>` selects one for `corpus::probe::probe_pipelines_on_this_executor` or `corpus::probe::probe_pipelines_on_the_reference`. Their source file names the variables that substitute variant SPIR-V and entry names.

```sh
adb shell 'cd /data/local/tmp/exact-vulkan && EXACT_VULKAN_PROBE=p0 timeout 120 ./corpus --exact corpus::probe::probe_pipelines_on_this_executor --nocapture'
```
