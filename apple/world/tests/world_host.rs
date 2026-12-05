use exact_apple_world::ffi::{
    exact_world_close, exact_world_frame_count, exact_world_mount, exact_world_pointer,
    exact_world_post_message, exact_world_resize, exact_world_set_suspended,
    exact_world_set_visible, exact_world_take_record, mount_registered,
};
use exact_apple_world::{
    AppleEvent, AppleMount, AppleWindow, Format, FrameAnswer, FrameClock, Input, Made, Next,
    Occupancy, PointerPhase, RecordAnswer, Refusal, Registered, ViewFacts, WallTime, World,
    WorldAnchor, WorldHaptic, WorldSideband, HAPTIC_IMPACT_HEAVY, MAX_PENDING_HAPTICS,
    MAX_RECORD_BYTES,
};
use exact_game_host::{Counts, Event, Failed, Frame, Level, RegisterBundle, Reply};
use exact_gpu_device::{
    ColorAttachment, ColorLoad, Command, Handle as GpuHandle, Kind, PassDesc, SampleCount, Scalar,
    Size, Store, Texture, TextureDesc, TextureUsage, TextureView,
};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

struct TestWorld {
    format: Format,
    generation: u32,
    size: [u32; 2],
    size_dirty: bool,
    tex_gen: u32,
    tex: GpuHandle<Texture>,
    view: GpuHandle<TextureView>,
    taps: u32,
    messages: u32,
    value: u32,
    pending_inputs: usize,
    pending_post_bytes: usize,
    seq: u64,
    last_published: Option<(u32, u32, u32, u32, u32)>,
}

impl TestWorld {
    fn make(_args: &str, _kept: Option<&[u8]>, _at: WallTime) -> Result<Made<AppleEvent>, Refusal> {
        Ok(Made::Ready {
            world: Box::new(Self {
                format: Format::Bgra8Unorm,
                generation: 1,
                size: [64, 64],
                size_dirty: true,
                tex_gen: 1,
                tex: GpuHandle::new(0, 1),
                view: GpuHandle::new(0, 1),
                taps: 0,
                messages: 0,
                value: 0,
                pending_inputs: 0,
                pending_post_bytes: 0,
                seq: 0,
                last_published: None,
            }),
            occupancy: Occupancy::default(),
        })
    }
}

impl World<AppleEvent> for TestWorld {
    fn shaders(
        &mut self,
        format: Format,
        generation: u32,
        _register: &mut RegisterBundle<'_>,
    ) -> Result<(), Refusal> {
        self.format = format;
        self.generation = generation;
        self.tex = GpuHandle::new(0, generation);
        self.view = GpuHandle::new(0, generation);
        self.size_dirty = true;
        Ok(())
    }

    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        let px = facts.pixels()?;
        if px != self.size {
            self.size = px;
            self.size_dirty = true;
        }
        Ok(self.size)
    }

    fn admit(&mut self, input: Input<'_, AppleEvent>) -> Result<(), Refusal> {
        match input {
            Input::Device {
                event: AppleEvent::Pointer { phase, .. },
                ..
            } => {
                if phase == PointerPhase::Down {
                    self.taps += 1;
                }
                self.pending_inputs += 1;
            }
            Input::Device {
                event: AppleEvent::Action { .. },
                ..
            } => {
                self.pending_inputs += 1;
            }
            Input::Post { text, .. } => {
                self.messages += 1;
                if text == "inc" {
                    self.value += 1;
                } else if text == "add10" {
                    self.value += 10;
                }
                self.pending_inputs += 1;
                self.pending_post_bytes += text.len();
            }
            Input::Focus { .. } => {
                self.pending_inputs += 1;
            }
        }
        Ok(())
    }

    fn frame(&mut self, _clock: FrameClock, out: &mut Frame) -> Result<FrameAnswer, Failed> {
        if self.size_dirty {
            if self.tex_gen > 1 {
                out.commands.push(Command::Destroy(
                    Kind::TextureView,
                    GpuHandle::new(self.view.index, self.view.generation),
                ));
                out.commands.push(Command::Destroy(
                    Kind::Texture,
                    GpuHandle::new(self.tex.index, self.tex.generation),
                ));
            }
            self.tex_gen += 1;
            self.tex = GpuHandle::new(self.tex_gen, self.generation);
            self.view = GpuHandle::new(self.tex_gen, self.generation);
            out.commands.push(Command::CreateTexture(
                self.tex,
                TextureDesc {
                    size: Size {
                        width: self.size[0],
                        height: self.size[1],
                    },
                    samples: SampleCount::One,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    format: self.format,
                    layers: 0,
                },
            ));
            out.commands
                .push(Command::CreateTextureView(self.view, self.tex));
            self.size_dirty = false;
        }
        out.commands.push(Command::BeginRenderPass(PassDesc {
            pass: 0,
            colors: vec![ColorAttachment {
                view: self.view,
                resolve: None,
                load: ColorLoad::Clear([
                    Scalar::new(0.1_f32),
                    Scalar::new(0.2_f32),
                    Scalar::new(0.15_f32),
                    Scalar::new(1.0_f32),
                ]),
                store: Store::Store,
            }],
            depth: None,
            reads: Vec::new(),
        }));
        out.commands.push(Command::EndRenderPass);

        let admitted = std::mem::take(&mut self.pending_inputs);
        let _ = std::mem::take(&mut self.pending_post_bytes);
        Ok(FrameAnswer {
            next: Next::Rest,
            inputs: Counts {
                admitted,
                clamped: 0,
            },
            occupancy: Occupancy::default(),
            picture: Some(self.tex),
            max_hz: NonZeroU32::new(60).unwrap(),
        })
    }

    fn record(&mut self, out: &mut String) -> Result<RecordAnswer, Refusal> {
        let key = (
            self.value,
            self.taps,
            self.messages,
            self.size[0],
            self.size[1],
        );
        if self.last_published == Some(key) {
            return Ok(RecordAnswer::default());
        }
        self.last_published = Some(key);
        self.seq += 1;
        out.clear();
        out.push_str(&format!(
            "{{\"presented\":true,\"value\":{},\"taps\":{},\"messages\":{},\"width\":{},\"height\":{}}}",
            self.value, self.taps, self.messages, self.size[0], self.size[1]
        ));
        Ok(RecordAnswer {
            sequence: Some(self.seq),
            refused: Vec::new(),
        })
    }

    fn state(&mut self, _event: Event, _at: WallTime) -> Result<(), Refusal> {
        Ok(())
    }

    fn pressure(&mut self, _memory: Level, _thermal: Level) {}

    fn replies(&mut self, _replies: &[Reply]) {}

    fn save(&mut self, _at: WallTime) -> Result<Vec<u8>, Refusal> {
        Ok(Vec::new())
    }
}

const TEST_REGISTRY: &[Registered<AppleEvent>] = &[Registered {
    surface: "world",
    make: TestWorld::make,
}];

#[test]
fn apple_mount_resolves_external_registry_and_drives_game_mount() {
    let wakes = Arc::new(AtomicU32::new(0));
    let wakes_cb = wakes.clone();
    let facts = ViewFacts {
        points: [390.0, 844.0],
        scale: 3.0,
        safe: [0.0; 4],
    };

    // Unregistered surface is refused loudly (no hardcoded BridgeWorld fallback).
    assert!(AppleMount::open_registered(
        TEST_REGISTRY,
        "missing",
        "",
        facts,
        AppleWindow::default(),
        Arc::new(|| {}),
    )
    .is_err());

    let mut mount = AppleMount::open_registered(
        TEST_REGISTRY,
        "world",
        "",
        facts,
        AppleWindow::default(),
        Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .expect("registered world mounts via game/mount");

    assert_eq!(mount.surface_name(), "world");
    let mut initial = None;
    for _ in 0..100 {
        if let Some(rec) = mount.take_record() {
            initial = Some(rec);
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    let initial = initial.expect("initial record published");
    assert!(initial.contains(r#""value":0,"taps":0"#), "{initial}");
    assert!(wakes.load(Ordering::SeqCst) >= 1);

    assert!(mount.pointer(PointerPhase::Down, [120.0, 240.0], 10.5));
    assert!(mount.pointer(PointerPhase::Up, [120.0, 240.0], 10.6));
    mount.post_message("inc").unwrap();
    mount.post_message("add10").unwrap();

    let mut latest = None;
    for _ in 0..100 {
        if let Some(rec) = mount.take_record() {
            latest = Some(rec);
            if latest
                .as_deref()
                .is_some_and(|r| r.contains(r#""value":11,"taps":1,"messages":2"#))
            {
                break;
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        latest
            .as_deref()
            .is_some_and(|r| r.contains(r#""value":11,"taps":1,"messages":2"#)),
        "expected updated record, got: {latest:?}"
    );

    let too_big = "a".repeat(MAX_RECORD_BYTES + 1);
    assert!(mount.post_message(too_big).is_err());
    mount.close();
}

#[test]
fn sideband_clamps_haptics_and_coalesces_anchors() {
    let sideband = WorldSideband::default();
    sideband.push_haptics((0..(MAX_PENDING_HAPTICS + 10)).map(|_| WorldHaptic {
        kind: HAPTIC_IMPACT_HEAVY,
        intensity: 1.5,
        sharpness: -0.2,
    }));
    let burst = sideband.take_haptics();
    assert_eq!(burst.len(), MAX_PENDING_HAPTICS);
    assert_eq!(burst[0].intensity, 1.0);
    assert_eq!(burst[0].sharpness, 0.0);

    sideband.publish_anchors(vec![WorldAnchor {
        id: 7,
        screen_x: 100.0,
        screen_y: 200.0,
        depth: 3.5,
        visible: true,
    }]);
    let got = sideband.take_anchors().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, 7);
    assert_eq!(sideband.take_anchors(), None);
}

struct Counters {
    signals: AtomicUsize,
    releases: AtomicUsize,
}

extern "C" fn on_signal(ctx: usize) {
    let c = unsafe { &*(ctx as *const Counters) };
    c.signals.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn on_release(ctx: usize) {
    let c = unsafe { &*(ctx as *const Counters) };
    c.releases.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn c_abi_requires_registered_world_and_runs_full_lifecycle() {
    let counters = Box::new(Counters {
        signals: AtomicUsize::new(0),
        releases: AtomicUsize::new(0),
    });
    let ctx = (&*counters as *const Counters) as usize;
    let name = b"world";

    // Default C ABI mount with no registered game must return null (no hardcoded BridgeWorld).
    let empty = unsafe {
        exact_world_mount(
            name.as_ptr(),
            name.len(),
            std::ptr::null_mut(),
            1170,
            2532,
            3.0,
            ctx,
            Some(on_signal),
            Some(on_release),
        )
    };
    assert!(empty.is_null());
    assert_eq!(counters.releases.load(Ordering::SeqCst), 1);

    let handle = unsafe {
        mount_registered(
            TEST_REGISTRY,
            name.as_ptr(),
            name.len(),
            std::ptr::null_mut(),
            1170,
            2532,
            3.0,
            ctx,
            Some(on_signal),
            Some(on_release),
        )
    };
    assert!(!handle.is_null());

    let mut buf = vec![0u8; 4096];
    let mut initial = String::new();
    for _ in 0..100 {
        let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
        if n > 0 {
            initial = std::str::from_utf8(&buf[..n]).unwrap().to_string();
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(initial.contains(r#""presented":true"#), "{initial}");
    assert!(initial.contains(r#""width":1170"#), "{initial}");
    assert!(counters.signals.load(Ordering::SeqCst) >= 1);

    let cmd = b"inc";
    unsafe {
        exact_world_pointer(handle, 0, 100.0, 200.0, 12.25);
        exact_world_pointer(handle, 2, 100.0, 200.0, 12.30);
        assert!(exact_world_post_message(handle, cmd.as_ptr(), cmd.len()));
        exact_world_resize(handle, 1290, 2796, 3.0);
        exact_world_set_visible(handle, true);
        exact_world_set_suspended(handle, false);
    }

    let mut updated = String::new();
    for _ in 0..100 {
        let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
        if n > 0 {
            updated = std::str::from_utf8(&buf[..n]).unwrap().to_string();
            if updated.contains(r#""taps":1"#) && updated.contains(r#""messages":1"#) {
                break;
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        updated.contains(r#""taps":1"#) && updated.contains(r#""messages":1"#),
        "expected updated record, got: {updated}"
    );
    assert!(unsafe { exact_world_frame_count(handle) } >= 1);

    unsafe { exact_world_close(handle) };
    assert_eq!(counters.releases.load(Ordering::SeqCst), 2);
}

#[cfg(target_vendor = "apple")]
#[test]
fn metal_frame_host_presents_resizes_and_detaches_via_game_mount() {
    let wakes = Arc::new(AtomicU32::new(0));
    let wakes_cb = wakes.clone();
    let facts = ViewFacts {
        points: [64.0, 64.0],
        scale: 1.0,
        safe: [0.0; 4],
    };
    let mut mount = exact_apple_world::metal::open_metal_mount(
        "metal-world",
        TestWorld::make,
        "",
        facts,
        AppleWindow::default(),
        true,
        Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .expect("MetalFrameHost mounts via game/mount on dedicated frame thread");

    for _ in 0..600 {
        if mount.frame_count() >= 1 {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(mount.frame_count() >= 1, "expected initial Metal frame");

    assert!(mount.resize([128, 96], 2.0));
    mount.post_message("inc").unwrap();
    for _ in 0..600 {
        if mount.frame_count() >= 2 {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        mount.frame_count() >= 2,
        "expected MetalFrameHost to present after resize + postMessage"
    );

    assert!(mount.set_visible(false));
    mount.close();
}
