//! Every start, with each device and target outcome, with no GPU and no
//! window: the system is a double of the one seam the held run and the window
//! both take (`Both`), and each of its steps says when it is
//! taken and when what it made is dropped. A window's run is the product's
//! choice and world thread with a loop of this check's in the window
//! library's place, which ends by the product's rule (`window::stop_ends`).
use super::{choose, held_on, window, Both, Early};
#[cfg(target_os = "macos")]
use crate::metal::{self as platform, alone, Mac as System};
#[cfg(target_os = "linux")]
use crate::vulkan::{self as platform, alone, System};
use crate::world::{Event, Note, Shown};
use crate::{held, spawn_by, Command, Display, Options, Renderer, Start, Told};
use exact_game_web_fixture::{Args, Drift, IDENTITY};
#[cfg(target_os = "linux")]
use exact_gpu_vulkan::DriverId;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
#[path = "../../../tools/gpu-census/fixtures/drift-vulkan.rs"]
mod drift_vulkan;

type Gpu = Result<(bool, String), String>;
/// What happened, in order: each step taken, each thing dropped unused, each
/// line logged, each screen's first frame.
type Seen = Arc<Mutex<Vec<String>>>;

fn say(seen: &Seen, what: impl Into<String>) {
    seen.lock().unwrap().push(what.into());
}

/// What a step made: it says when it is dropped without a screen having taken
/// it, and whether that was on another thread than made it.
struct Kept(&'static str, Option<Seen>, std::thread::ThreadId);

impl Kept {
    fn made(name: &'static str, seen: &Seen) -> Kept {
        say(seen, format!("{name} made"));
        Kept(name, Some(seen.clone()), std::thread::current().id())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Some(seen) = self.1.take() {
            let moved = self.2 != std::thread::current().id();
            let elsewhere = ["", " on another thread"][usize::from(moved)];
            say(&seen, format!("{} dropped{elsewhere}", self.0));
        }
    }
}

/// A screen that draws nothing and says when it shows its first frame. The
/// native screen compiles no source, so it is given the game's bundle.
struct Double(&'static str, [u32; 2], Seen, bool);

impl Display for Double {
    fn show(&mut self, _: exact_gpu_device::Frame, read: bool) -> Result<Shown, String> {
        if !std::mem::replace(&mut self.3, true) {
            say(&self.2, format!("{} shows", self.0));
        }
        let bytes = (self.1[0] * self.1[1] * 4) as usize;
        Ok(Shown::Done(read.then(|| vec![0; bytes])))
    }
    fn resize(&mut self, pixels: [u32; 2]) -> Result<(), String> {
        self.1 = pixels;
        Ok(())
    }
    fn paced(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        self.0.into()
    }
    fn compiles_source(&self) -> bool {
        self.0 == "wgpu"
    }
    fn register_shaders(&mut self, _manifest: &[u8]) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        return fixture(_manifest);
        #[cfg(target_os = "macos")]
        Ok(())
    }
}

/// A Mac whose GPU the Metal executor reads as `gpu`, and whose device
/// refuses its first use where `refuses` says why.
#[derive(Clone)]
struct Mac {
    gpu: Gpu,
    #[cfg(target_os = "linux")]
    adapter: platform::PopulationRow,
    #[cfg(target_os = "linux")]
    driver: Option<DriverId>,
    #[cfg(target_os = "linux")]
    population: &'static [(platform::PopulationRow, DriverId)],
    refuses: Option<&'static str>,
    seen: Seen,
}

impl System for Mac {
    #[cfg(target_os = "linux")]
    type Adapter = ();
    type Device = Kept;
    type Layer = Kept;
    type Screen = [u32; 2];

    #[cfg(target_os = "linux")]
    fn select(&self) -> Result<((), String), String> {
        match self.gpu.clone() {
            Ok((true, name)) => Ok(((), name)),
            Ok((false, why)) => Err(why),
            Err(_) => Ok(((), ADAPTER.into())),
        }
    }

    #[cfg(target_os = "linux")]
    fn device(&self, _: ()) -> Result<Kept, String> {
        self.gpu.clone()?;
        Ok(Kept::made("native device", &self.seen))
    }

    #[cfg(target_os = "linux")]
    fn identity(&self, _: &()) -> (platform::PopulationRow, Option<DriverId>) {
        (self.adapter, self.driver)
    }

    #[cfg(target_os = "linux")]
    fn population(&self) -> &[(platform::PopulationRow, DriverId)] {
        self.population
    }

    #[cfg(target_os = "macos")]
    fn device(&self) -> Result<(Kept, bool, String), String> {
        let (apple, name) = self.gpu.clone()?;
        Ok((Kept::made("native device", &self.seen), apple, name))
    }

    fn screen(
        &self,
        mut device: Kept,
        mut layer: Option<Kept>,
        pixels: [u32; 2],
    ) -> Result<[u32; 2], (String, Option<Kept>)> {
        match self.refuses {
            // The device is dropped here, on the thread that made it.
            Some(why) => Err((why.into(), layer)),
            None => {
                device.1 = None;
                if let Some(layer) = &mut layer {
                    layer.1 = None;
                }
                say(&self.seen, "native screen made");
                Ok(pixels)
            }
        }
    }
}

impl Both for Mac {
    fn shows(&self, pixels: [u32; 2]) -> Box<dyn Display> {
        Box::new(Double("native", pixels, self.seen.clone(), false))
    }
    fn wgpu(&self, pixels: [u32; 2]) -> super::Made {
        say(&self.seen, "wgpu made");
        Ok(Box::new(Double("wgpu", pixels, self.seen.clone(), false)))
    }
    fn log(&self, line: &str) {
        say(&self.seen, format!("log: {line}"));
    }
    #[cfg(target_os = "linux")]
    fn admits(&self, manifest: &[u8]) -> Result<(), String> {
        fixture(manifest)
    }
}

/// The fixture's manifest policy, whatever pin this build was given: the
/// build's pinned rule, with Drift's validated manifest as its pin.
#[cfg(target_os = "linux")]
fn fixture(manifest: &[u8]) -> Result<(), String> {
    exact_gpu_manifest::decode_vulkan_manifest(manifest)
        .map_err(|why| format!("{why}; fix: give the game its Vulkan shader bundle"))?;
    match manifest == drift_vulkan::manifest() {
        true => Ok(()),
        false => {
            Err("the Vulkan manifest is not Drift's; fix: give Drift its validated bake".into())
        }
    }
}

/// The device a start runs on and the bundle its game gave.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    /// An admitted GPU, and the game's bundle.
    Admitted,
    /// An admitted GPU whose device refuses its first use: the window's layer.
    Refuses,
    /// An admitted GPU, and a bundle whose keys are not the game's shaders'.
    Stale,
    /// A GPU outside the executor’s admission.
    Other,
    #[cfg(target_os = "linux")]
    UnmeasuredVendor,
    #[cfg(target_os = "linux")]
    Cpu,
    #[cfg(target_os = "linux")]
    OtherDriver,
    #[cfg(target_os = "linux")]
    UnreportedDriver,
    #[cfg(target_os = "linux")]
    UnlistedSeal,
    #[cfg(target_os = "linux")]
    MetalBundle,
    /// No device: the executor's construction returns an error.
    NoDevice,
    /// An admitted GPU, and a game that gave no bundle.
    Bare,
}

const CASES: &[Case] = &[
    Case::Admitted,
    Case::Refuses,
    Case::Stale,
    Case::Other,
    #[cfg(target_os = "linux")]
    Case::UnmeasuredVendor,
    #[cfg(target_os = "linux")]
    Case::Cpu,
    #[cfg(target_os = "linux")]
    Case::UnlistedSeal,
    #[cfg(target_os = "linux")]
    Case::MetalBundle,
    Case::NoDevice,
    Case::Bare,
];
#[cfg(target_os = "linux")]
const REFUSAL: &str = "the Vulkan surface refused its first swapchain";
#[cfg(target_os = "macos")]
const REFUSAL: &str = "the window's layer was not attached: its colour space was not set";
#[cfg(target_os = "macos")]
const UNSUPPORTED: &str = "this Mac's GPU (Intel Iris Plus) is not Apple's, and the Metal executor is admitted on Apple GPUs";
#[cfg(target_os = "macos")]
const NO_DEVICE: &str = "the Metal executor refuses this system (no command queue)";
const STAYS: &str = ": the host stays on wgpu";
#[cfg(target_os = "macos")]
const ON_NATIVE: &str = "log: the host runs on the Metal screen (Apple M1)";
#[cfg(target_os = "macos")]
const BARE: &str = "log: the game gave no shader bundle, which the Metal screen draws from: the \
                    host stays on wgpu; fix: give the game's bundle to Start::shaders";
#[cfg(target_os = "linux")]
const UNSUPPORTED: &str = "the Vulkan executor refuses this system (adapter API below Vulkan 1.1)";
#[cfg(target_os = "linux")]
const NO_DEVICE: &str = "the Vulkan executor refuses this system (no command queue)";
#[cfg(target_os = "linux")]
const ON_NATIVE: &str = "log: the host runs on the Vulkan screen (test adapter, driver MESA_RADV)";
#[cfg(target_os = "linux")]
const BARE: &str = "log: the game gave no shader bundle, which the Vulkan screen draws from: the host stays on wgpu; fix: give the game's bundle to Start::shaders";
#[cfg(target_os = "macos")]
const ADAPTER: &str = "Apple M1";
#[cfg(target_os = "linux")]
const ADAPTER: &str = "test adapter";
/// The fix a binary that named the Metal screen alone is given, in this build.
const FIX: &str = "; fix: start the game with exact_game_native::run";

#[cfg(target_os = "linux")]
const TEST_GPU: platform::PopulationRow = (
    0x1002,
    1,
    exact_gpu_vulkan::PhysicalDeviceType::INTEGRATED_GPU,
);

fn mac(case: Case, seen: &Seen) -> Mac {
    let gpu = match case {
        #[cfg(target_os = "macos")]
        Case::Other => Ok((false, "Intel Iris Plus".into())),
        #[cfg(target_os = "linux")]
        Case::Other => Ok((false, "adapter API below Vulkan 1.1".into())),
        #[cfg(target_os = "linux")]
        Case::UnmeasuredVendor => Ok((true, "other GPU".into())),
        #[cfg(target_os = "linux")]
        Case::Cpu => Ok((true, "software device".into())),
        Case::NoDevice => Err("no command queue".into()),
        _ => Ok((true, ADAPTER.into())),
    };
    Mac {
        gpu,
        #[cfg(target_os = "linux")]
        adapter: match case {
            Case::UnmeasuredVendor => (0x10de, TEST_GPU.1, TEST_GPU.2),
            Case::Cpu => (
                TEST_GPU.0,
                TEST_GPU.1,
                exact_gpu_vulkan::PhysicalDeviceType::CPU,
            ),
            _ => TEST_GPU,
        },
        #[cfg(target_os = "linux")]
        driver: match case {
            Case::OtherDriver => Some(DriverId::AMD_PROPRIETARY),
            Case::UnreportedDriver => None,
            _ => Some(DriverId::MESA_RADV),
        },
        #[cfg(target_os = "linux")]
        population: &[(TEST_GPU, DriverId::MESA_RADV)],
        refuses: (case == Case::Refuses).then_some(REFUSAL),
        seen: seen.clone(),
    }
}

fn producers(renderer: &mut Renderer) {
    renderer.add(exact_game_drift::sprites());
    renderer.add(exact_game_drift::meshes());
}

/// The game's bundle's table: each of its shaders' keys, by `key`.
fn bundle(case: Case, key: fn(&str) -> exact_gpu_device::ShaderKey) -> Vec<u8> {
    let mut renderer = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 0);
    renderer.record_selections().unwrap();
    producers(&mut renderer);
    let table = renderer.shader_table(key).unwrap().encode();
    #[cfg(target_os = "linux")]
    return [table, manifest(case)].concat();
    #[cfg(target_os = "macos")]
    {
        let _ = case;
        table
    }
}

#[cfg(target_os = "linux")]
fn manifest(case: Case) -> Vec<u8> {
    use exact_gpu_manifest::{
        decode_vulkan_manifest, encode_metal_manifest, encode_vulkan_manifest,
    };
    let admitted = drift_vulkan::manifest();
    match case {
        Case::MetalBundle => encode_metal_manifest(&[]).unwrap(),
        Case::UnlistedSeal => {
            let mut entries = decode_vulkan_manifest(&admitted).unwrap();
            let entry = &mut entries[0];
            entry.modules[0][2] ^= 1;
            entry.manifest_sha256 = entry.digest();
            encode_vulkan_manifest(&entries).unwrap()
        }
        _ => admitted,
    }
}

/// The fixture, with the bundle the case gives it: its own, or one whose keys
/// are not its shaders'.
fn options(case: Case) -> Options<Drift> {
    let start = Start::new(IDENTITY, Args::default()).seed(exact_game_drift::SEED);
    let start = start.producers(producers);
    let start = match case {
        Case::Bare => start,
        Case::Stale => start.shaders(bundle(case, |_| exact_gpu_device::ShaderKey([7; 32]))),
        _ => start.shaders(bundle(case, exact_game_render_core::text_key)),
    };
    Options {
        title: "Drift",
        start,
        bindings: Some(exact_game_drift::bindings()),
        size: [64.0, 64.0],
    }
}

/// How a start ended.
#[derive(Debug, PartialEq)]
enum Ended {
    /// It drew, and ended well when it was closed.
    Ran,
    /// It failed at once, with this line.
    Refused(String),
    /// Its world stopped with this line and its window waited to be closed.
    Waited(String),
}

/// Which screens the binary holds: both, behind the default entry, or the
/// Metal screen alone, behind its own.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Build {
    Both,
    Alone,
}

type Layer = Box<dyn FnOnce() -> Result<Kept, String>>;

/// The choice of a window's screen: the world's thread with its Metal screen,
/// or none for wgpu.
type Choice = fn(&Mac, Option<Arc<[u8]>>, [u32; 2], Layer) -> Option<Early<[u32; 2]>>;

/// What a window's run takes of the product, which a seed replaces.
struct Rules {
    mac: fn(Case, &Seen) -> Mac,
    choice: Choice,
    ends: fn(bool, bool) -> bool,
}

const PRODUCT: Rules = Rules {
    mac,
    choice: |mac, bundle, pixels, layer| window(mac, bundle, pixels, layer),
    ends: crate::window::stop_ends,
};

/// A held run of two ticks that asks for its picture.
fn held(build: Build, case: Case, rules: &Rules) -> (Vec<String>, Ended) {
    // A file of this run's own: each test runs on a thread of its own.
    let (process, thread) = (std::process::id(), std::thread::current().id());
    let file = format!("exact-game-native-{process}-{thread:?}-{build:?}-{case:?}.png");
    let screenshot = std::env::temp_dir().join(file);
    let command = Command {
        held: true,
        ticks: 2,
        screenshot: Some(screenshot.clone()),
        ..Command::default()
    };
    let seen = Seen::default();
    let (mac, options) = ((rules.mac)(case, &seen), options(case));
    let ended = match build {
        Build::Both => held_on(&mac, &options, &command),
        // As `Metal::offscreen` makes it.
        Build::Alone => {
            let mut offscreen = |pixels| match alone(&mac, None, pixels) {
                Ok(screen) => Ok(mac.shows(screen)),
                Err((refusal, _)) => Err(refusal),
            };
            held::run_on_by(
                &options,
                &command,
                None,
                &mut Instant::now(),
                &mut offscreen,
            )
            .and_then(|(mut world, drawn)| held::write(&command, &mut world, &drawn))
            .map(drop)
        }
    };
    let written = std::fs::read(&screenshot);
    let _ = std::fs::remove_file(&screenshot);
    let ended = match ended {
        Ok(()) if written.is_ok_and(|png| png.starts_with(b"\x89PNG")) => Ended::Ran,
        Ok(()) => Ended::Refused("no screenshot was written".into()),
        Err(refusal) => Ended::Refused(refusal),
    };
    let seen = seen.lock().unwrap().clone();
    (seen, ended)
}

/// A window's run: the window is open, the screen is chosen or made as the
/// build makes it, and the world runs on its thread until it has shown a
/// frame and is closed, or stops.
fn windowed(build: Build, case: Case, rules: &Rules) -> (Vec<String>, Ended) {
    let seen = Seen::default();
    let (mac, options, pixels) = ((rules.mac)(case, &seen), options(case), [64, 64]);
    let layer = {
        let seen = seen.clone();
        move || Ok(Kept::made("layer", &seen))
    };
    let (back, returned) = mpsc::channel();
    type Shows = Box<dyn FnOnce([u32; 2], Option<[u32; 2]>) -> super::Made + Send>;
    let (early, display): (_, Shows) = match build {
        Build::Both => {
            let bundle = options.start.shared_bundle();
            let early = (rules.choice)(&mac, bundle, pixels, Box::new(layer));
            let mac = mac.clone();
            match early.is_some() {
                true => (early, Box::new(move |_, made| Ok(mac.shows(made.unwrap())))),
                false => (None, Box::new(move |pixels, _| mac.wgpu(pixels))),
            }
        }
        // As `Metal::for_window` makes it, of a layer the main thread made.
        Build::Alone => {
            let (mac, layer) = (mac.clone(), layer().unwrap());
            let display = move |pixels, _| match alone(&mac, Some(layer), pixels) {
                Ok(screen) => Ok(mac.shows(screen)),
                Err((refusal, layer)) => {
                    // Given back to the main thread, as a surface is retired.
                    let _ = back.send(layer);
                    Err(refusal)
                }
            };
            (None, Box::new(display))
        }
    };
    let ((events, rx), (notes, told)) = (mpsc::channel(), mpsc::channel::<Told>());
    let tell = move |told| drop(notes.send(told));
    let command = Command::default();
    let world =
        spawn_by::<Drift, [u32; 2]>(options, &command, display, rx, None, tell, early, None);
    let world = world.unwrap();
    let (mut closing, deadline) = (false, Instant::now() + Duration::from_secs(20));
    let ended = loop {
        match told.recv_timeout(Duration::from_millis(2)) {
            Ok(Ok(Note::Closed(_))) => break Ended::Ran,
            Ok(Ok(Note::Stopped(why))) => break Ended::Waited(why),
            // The loop's rule for a world that stopped: a refused start.
            Ok(Err(refusal)) if (rules.ends)(false, true) => break Ended::Refused(refusal),
            Ok(Err(refusal)) => break Ended::Waited(refusal),
            Ok(Ok(_)) => {}
            Err(RecvTimeoutError::Disconnected) => break Ended::Waited("no note".into()),
            Err(RecvTimeoutError::Timeout) => {
                let shown = seen.lock().unwrap().iter().any(|s| s.ends_with(" shows"));
                if shown && !std::mem::replace(&mut closing, true) {
                    events.send(Event::Close).unwrap();
                }
                assert!(
                    Instant::now() < deadline,
                    "the world neither showed nor stopped"
                );
            }
        }
    };
    world.join().unwrap();
    drop(returned.try_recv());
    let seen = seen.lock().unwrap().clone();
    (seen, ended)
}

/// What a start does, by build, in a window or held, on each system: the steps
/// it takes in their order, and how it ends (a refusal by the words it holds).
fn wanted(build: Build, in_window: bool, case: Case) -> (Vec<String>, Result<(), String>) {
    let (device, dropped) = ("native device made", "native device dropped");
    let (screen, shows) = ("native screen made", "native shows");
    let stays = |cause: &str| format!("log: {cause}{STAYS}");
    let stale = "is keyed for another text than this build assembles".to_string();
    let (steps, ended): (Vec<String>, _) = match (build, case) {
        (Build::Both, Case::Admitted) => (
            [device, "layer made", screen, ON_NATIVE, shows]
                .map(String::from)
                .into(),
            Ok(()),
        ),
        (Build::Both, Case::Refuses) => (
            vec![
                device.into(),
                "layer made".into(),
                dropped.into(),
                "layer dropped".into(),
                stays(REFUSAL),
                "wgpu made".into(),
                "wgpu shows".into(),
            ],
            Ok(()),
        ),
        (Build::Both, Case::Stale) => (
            [device, "layer made", screen, ON_NATIVE]
                .map(String::from)
                .into(),
            Err(stale),
        ),
        #[cfg(target_os = "linux")]
        (Build::Both, Case::Other) => (
            vec![stays(UNSUPPORTED), "wgpu made".into(), "wgpu shows".into()],
            Ok(()),
        ),
        #[cfg(target_os = "macos")]
        (Build::Both, Case::Other) => (
            vec![
                device.into(),
                dropped.into(),
                stays(UNSUPPORTED),
                "wgpu made".into(),
                "wgpu shows".into(),
            ],
            Ok(()),
        ),
        #[cfg(target_os = "linux")]
        (
            Build::Both,
            Case::UnmeasuredVendor | Case::Cpu | Case::OtherDriver | Case::UnreportedDriver,
        ) => {
            let device_line = match case {
                Case::Cpu => "software device, vendor 0x1002, device 0x0001, CPU, driver MESA_RADV",
                Case::OtherDriver => {
                    "test adapter, vendor 0x1002, device 0x0001, INTEGRATED_GPU, driver AMD_PROPRIETARY"
                }
                Case::UnreportedDriver => {
                    "test adapter, vendor 0x1002, device 0x0001, INTEGRATED_GPU, driver unreported"
                }
                _ => "other GPU, vendor 0x10de, device 0x0001, INTEGRATED_GPU, driver MESA_RADV",
            };
            let cause = format!(
                "the Vulkan adapter ({device_line}) is outside the measured Linux population"
            );
            (
                vec![stays(&cause), "wgpu made".into(), "wgpu shows".into()],
                Ok(()),
            )
        }
        #[cfg(target_os = "linux")]
        (
            Build::Alone,
            Case::UnmeasuredVendor | Case::Cpu | Case::OtherDriver | Case::UnreportedDriver,
        ) => (
            ["layer made", device, screen, shows]
                .map(String::from)
                .into(),
            Ok(()),
        ),
        #[cfg(target_os = "linux")]
        (build, Case::UnlistedSeal | Case::MetalBundle) => {
            let cause = fixture(&manifest(case)).unwrap_err();
            let wanted = match case {
                Case::UnlistedSeal => "is not Drift's",
                _ => "invalid Vulkan manifest magic",
            };
            assert!(cause.contains(wanted) && cause.contains("fix: "), "{cause}");
            match build {
                Build::Both => (
                    vec![stays(&cause), "wgpu made".into(), "wgpu shows".into()],
                    Ok(()),
                ),
                Build::Alone => (
                    ["layer made", device, screen].map(String::from).into(),
                    Err(cause),
                ),
            }
        }
        (Build::Both, Case::NoDevice) => (
            vec![stays(NO_DEVICE), "wgpu made".into(), "wgpu shows".into()],
            Ok(()),
        ),
        (Build::Both, Case::Bare) => (
            [BARE, "wgpu made", "wgpu shows"].map(String::from).into(),
            Ok(()),
        ),
        (Build::Alone, Case::Admitted) => (
            ["layer made", device, screen, shows]
                .map(String::from)
                .into(),
            Ok(()),
        ),
        (Build::Alone, Case::Refuses) => (
            ["layer made", device, dropped, "layer dropped"]
                .map(String::from)
                .into(),
            Err(format!("{REFUSAL}{FIX}")),
        ),
        (Build::Alone, Case::Stale) => (
            ["layer made", device, screen].map(String::from).into(),
            Err(stale),
        ),
        #[cfg(target_os = "linux")]
        (Build::Alone, Case::Other) => (
            ["layer made", "layer dropped"].map(String::from).into(),
            Err(format!("{UNSUPPORTED}{FIX}")),
        ),
        #[cfg(target_os = "macos")]
        (Build::Alone, Case::Other) => (
            ["layer made", device, dropped, "layer dropped"]
                .map(String::from)
                .into(),
            Err(format!("{UNSUPPORTED}{FIX}")),
        ),
        (Build::Alone, Case::NoDevice) => (
            ["layer made", "layer dropped"].map(String::from).into(),
            Err(format!("{NO_DEVICE}{FIX}")),
        ),
        (Build::Alone, Case::Bare) => (
            ["layer made", device, screen].map(String::from).into(),
            Err("runs only baked shaders and the game gave no shader bundle; fix: ".into()),
        ),
    };
    // A held run has no window, so no layer.
    let layer = |step: &String| in_window || !step.starts_with("layer ");
    (steps.into_iter().filter(layer).collect(), ended)
}

/// Every start: both builds, in a window and held, on every device outcome. The steps
/// are the ones wanted in their order, so the line that says the screen comes
/// after the native screen's last fallible step and before any frame, the
/// screen not chosen is never made, and what a refused step leaves is dropped
/// before that line, where it was made. A refusal is the start's one line,
/// with its fix, and ends a window at once.
fn starts(rules: &Rules) -> Result<(), String> {
    starts_for(rules, CASES)
}

fn starts_for(rules: &Rules, cases: &[Case]) -> Result<(), String> {
    let mut failures = Vec::new();
    for (build, in_window, case) in [Build::Both, Build::Alone]
        .into_iter()
        .flat_map(|build| [true, false].map(|in_window| (build, in_window)))
        .flat_map(|(build, in_window)| {
            cases
                .iter()
                .copied()
                .map(move |case| (build, in_window, case))
        })
    {
        let (seen, ended) = match in_window {
            true => windowed(build, case, rules),
            false => held(build, case, rules),
        };
        let what = format!(
            "{build:?}, {}, {case:?}",
            ["held", "in a window"][usize::from(in_window)]
        );
        let (steps, wanted) = wanted(build, in_window, case);
        if seen != steps {
            failures.push(format!("{what}: {seen:?}, and {steps:?} was wanted"));
            continue;
        }
        let held = match (&ended, &wanted) {
            (Ended::Ran, Ok(())) => true,
            // A screen's refusal is one line; a stale bundle's is one a shader.
            (Ended::Refused(said), Err(words)) => {
                said.contains(words)
                    && said.lines().all(|line| line.contains("fix: "))
                    && (case == Case::Stale || said.lines().count() == 1)
            }
            _ => false,
        };
        if !held {
            failures.push(format!("{what}: {ended:?}, and {wanted:?} was wanted"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[test]
fn every_start_takes_its_screens_steps_in_order_and_says_which_screen_after_them() {
    starts(&PRODUCT).unwrap();
    #[cfg(target_os = "linux")]
    the_host_admits_by_the_build_pin();
}

/// The host's own admission, which the double replaces, through the same
/// check: a Vulkan manifest matching the build pin, or Drift's census-sealed
/// manifest when the build has no pin.
#[cfg(target_os = "linux")]
fn the_host_admits_by_the_build_pin() {
    let here: platform::Here = Default::default();
    let admits = |case| super::check_bundle(&here, &bundle(case, exact_game_render_core::text_key));
    for (case, census_refusal) in [
        (Case::Admitted, None),
        (
            Case::UnlistedSeal,
            Some("outside this build's validated set"),
        ),
    ] {
        let wanted = match option_env!("EXACT_VULKAN_MANIFEST_SHA256") {
            Some(pin) => {
                let digest = exact_gpu_manifest::sha256(&manifest(case));
                let hex = digest.map(|byte| format!("{byte:02x}")).concat();
                (pin != hex).then_some("Vulkan manifest differs from this build's pin")
            }
            None => census_refusal,
        };
        match wanted {
            Some(wanted) => {
                let refusal = admits(case).unwrap_err();
                assert!(refusal.contains(wanted), "{case:?}: {refusal}");
            }
            None => admits(case).unwrap(),
        }
    }
    let refusal = admits(Case::MetalBundle).unwrap_err();
    assert!(
        refusal.contains("invalid Vulkan manifest magic"),
        "{refusal}"
    );
}

/// The choice as it was: the line said once the device is admitted, before the
/// window's layer is attached, and no fall to wgpu after it.
#[test]
fn seeded_a_choice_said_before_the_layer_is_attached_is_refused() {
    let early = Rules {
        choice: |mac, bundle, pixels, layer| {
            let admit = mac.clone();
            let admitted = || Early::start(move || platform::admitted(&admit));
            let (early, line) = choose(bundle.is_some(), admitted);
            mac.log(&line);
            let (early, layer, attach) = (early?, layer().ok()?, mac.clone());
            let step = move |device| attach.screen(device, Some(layer), pixels);
            early.then(step).ok()
        },
        ..PRODUCT
    };
    let refusal = starts(&early).unwrap_err();
    let said = format!("[\"native device made\", {ON_NATIVE:?}, \"layer made\"");
    assert!(
        refusal.starts_with("Both, in a window, Admitted") && refusal.contains(&said),
        "{refusal}"
    );
}

#[test]
fn seeded_a_refused_start_whose_window_waits_to_be_closed_is_refused() {
    let waits = Rules {
        ends: |held, _| held,
        ..PRODUCT
    };
    let refusal = starts(&waits).unwrap_err();
    assert!(
        refusal.starts_with("Both, in a window, Stale: Waited("),
        "{refusal}"
    );
}

#[test]
fn seeded_wgpu_started_before_the_choice_is_refused() {
    let both = Rules {
        choice: |mac, bundle, pixels, layer| {
            drop(mac.wgpu(pixels));
            window(mac, bundle, pixels, layer)
        },
        ..PRODUCT
    };
    let refusal = starts(&both).unwrap_err();
    assert!(
        refusal.contains("Admitted: [\"wgpu made\", \"native device made\""),
        "{refusal}"
    );
}

#[test]
fn seeded_a_refused_adapter_read_as_admitted_is_refused() {
    let apple = Rules {
        mac: |case, seen| Mac {
            gpu: Ok((true, ADAPTER.into())),
            ..mac(case, seen)
        },
        ..PRODUCT
    };
    let refusal = starts(&apple).unwrap_err();
    assert!(
        refusal.starts_with("Both, in a window, Other") && refusal.contains("native screen made"),
        "{refusal}"
    );
}

/// The choice alone: `metal` is not called for a game with no bundle, what it
/// made is what is returned, and its refusal is the stay's cause.
#[test]
fn the_choice_makes_no_screen_for_a_game_with_no_bundle() {
    let unmade = || -> Result<(String, u8), String> { panic!("a screen made with no bundle") };
    let (made, line) = choose(false, unmade);
    assert!(made.is_none() && line.contains("no shader bundle") && line.contains(STAYS));
    let (made, line) = choose(true, || Ok(("selected adapter".into(), 7u8)));
    assert_eq!(made, Some(7));
    assert_eq!(
        line,
        format!(
            "the host runs on the {} screen (selected adapter)",
            super::NAME
        )
    );
    let (made, line) = choose(true, || Err::<(String, u8), _>("no device".into()));
    assert_eq!((made, line), (None, format!("no device{STAYS}")));
}

/// A world's thread started before its world: what it made first is what each
/// step and its world are given, on that thread; one that made nothing, one
/// whose step refused and one that was ended have ended, the first two with why.
#[test]
fn an_early_world_thread_runs_its_steps_and_its_world_with_what_it_made_first() {
    let made = || Ok((std::thread::current().id(), "made".to_string()));
    let (described, early) = Early::start(made).unwrap();
    assert_eq!(described, "made");
    let step = |first| Ok::<_, ()>((first, std::thread::current().id()));
    let early = early.then(step).ok().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    let thread = early.run(Box::new(move |(first, second)| {
        let _ = tell.send((first, second, std::thread::current().id()));
    }));
    let (first, second, ran) = told.recv().unwrap();
    assert!(first == ran && second == ran && ran == thread.thread().id());
    assert!(ran != std::thread::current().id());
    thread.join().unwrap();
    let refused = Early::<u8>::start(|| Err("no device".into()));
    assert_eq!(refused.err().as_deref(), Some("no device"));
    let (_, early) = Early::start(|| Ok((0u8, String::new()))).unwrap();
    let refused = early.then(|made| Err::<u8, _>(made + 1));
    assert_eq!(refused.err(), Some(1));
    // One given no world ends when it is ended, or dropped.
    let (_, early) = Early::start(|| Ok((0u8, String::new()))).unwrap();
    early.end();
    let (_, early) = Early::start(|| Ok((0u8, String::new()))).unwrap();
    let thread = early.run(Box::new(drop));
    thread.join().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn seeded_population_changes_are_refused() {
    fn changed(case: Case, seed: Case, seen: &Seen) -> Mac {
        let mut system = mac(case, seen);
        if case == seed {
            system.adapter = if seed == Case::Admitted {
                (TEST_GPU.0, TEST_GPU.1 + 1, TEST_GPU.2)
            } else {
                TEST_GPU
            };
        }
        system
    }
    for (row, make) in [
        (
            Case::Admitted,
            (|case, seen| changed(case, Case::Admitted, seen)) as fn(Case, &Seen) -> Mac,
        ),
        (Case::UnmeasuredVendor, |case, seen| {
            changed(case, Case::UnmeasuredVendor, seen)
        }),
        (Case::Cpu, |case, seen| changed(case, Case::Cpu, seen)),
    ] {
        let refusal = starts(&Rules {
            mac: make,
            ..PRODUCT
        })
        .unwrap_err();
        assert!(
            refusal.starts_with(&format!("Both, in a window, {row:?}:")),
            "{refusal}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn seeded_population_row_for_another_driver_is_refused() {
    starts_for(&PRODUCT, &[Case::OtherDriver, Case::UnreportedDriver]).unwrap();
    let wrong = Rules {
        mac: |case, seen| Mac {
            population: &[(TEST_GPU, DriverId::AMD_PROPRIETARY)],
            ..mac(case, seen)
        },
        ..PRODUCT
    };
    let error = starts_for(&wrong, &[Case::OtherDriver]).unwrap_err();
    assert!(
        error.starts_with("Both, in a window, OtherDriver:")
            && error.contains("native device made"),
        "{error}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn seeded_announcing_vulkan_before_judging_each_manifest_is_refused() {
    for case in [Case::UnlistedSeal, Case::MetalBundle] {
        let late = Rules {
            choice: |mac, _, pixels, layer| {
                let unchecked = options(Case::Admitted).start.shared_bundle();
                window(mac, unchecked, pixels, layer)
            },
            ..PRODUCT
        };
        let refusal = starts_for(&late, &[case]).unwrap_err();
        assert!(
            refusal.starts_with(&format!("Both, in a window, {case:?}:"))
                && refusal.contains(ON_NATIVE),
            "{refusal}"
        );
    }
}
