//! The native screen over the executor's headless swapchain. Only the creation of a
//! surface from a window handle changes. Submission, renewal and recovery are the
//! host's implementation.
#![cfg(target_os = "linux")]
#[path = "../../tests/bundle/mod.rs"]
mod bundle;

use exact_game_native::{Presented, Screen, VIEW};
use exact_gpu_device::{Size, SurfaceId};
use exact_gpu_vulkan::VulkanDevice;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const SURFACE: SurfaceId = SurfaceId(VIEW.0);
type AttachFault = Box<dyn Fn(&mut VulkanDevice) + Send>;
type WindowTime = Arc<dyn Fn() -> std::time::Instant + Send + Sync>;

pub struct Layer {
    extent: [u32; 2],
    strict: bool,
    reject_loss: bool,
    ticket: usize,
    time: Option<WindowTime>,
    on_attach: Option<AttachFault>,
}

fn window_time(window: &Layer) -> std::time::Instant {
    window
        .time
        .as_ref()
        .map_or_else(std::time::Instant::now, |now| now())
}

fn extent([width, height]: [u32; 2]) -> Size {
    Size { width, height }
}

fn attach(
    device: &mut VulkanDevice,
    layer: &Layer,
    size: Size,
    renewal: bool,
) -> Result<bool, String> {
    if let Some(inject) = &layer.on_attach {
        inject(device);
    }
    let attached = device.attach_test_window(
        SURFACE,
        size,
        extent(layer.extent),
        renewal && !layer.strict,
    )?;
    if !attached && layer.reject_loss {
        Err("Vulkan native surface lost before it was attached (ERROR_SURFACE_LOST_KHR); fix: retry the call".into())
    } else {
        Ok(attached)
    }
}

mod screen {
    include!("../../src/vulkan/screen.rs");
    use super::{Arc, AtomicUsize, Ordering};
    use exact_gpu_device::{Format, Handle, SampleCount, TextureDesc, TextureUsage};
    use exact_gpu_vulkan::{host_window::Fault, SurfacePlatform};
    use std::time::{Duration, Instant};

    const SIZE: [u32; 2] = [8, 6];
    const RESIZED: [u32; 2] = [12, 8];

    fn owner(extent: [u32; 2], strict: bool) -> Layer {
        Layer {
            extent,
            strict,
            reject_loss: false,
            ticket: 0,
            time: None,
            on_attach: None,
        }
    }

    fn open() -> Result<VulkanScreen, String> {
        open_window(owner(SIZE, false))
    }

    fn open_window(window: Layer) -> Result<VulkanScreen, String> {
        let device = VulkanDevice::with_surfaces(
            Capabilities::BASE_INSTANCE,
            false,
            SurfacePlatform::Headless,
        )?;
        VulkanScreen::on(device, Some(window), SIZE).map_err(|e| e.0)
    }

    fn require(condition: bool, why: &str) -> Result<(), String> {
        condition.then_some(()).ok_or_else(|| why.into())
    }

    fn frame(screen: &VulkanScreen, index: u32) -> Frame {
        let texture = Handle::new(index, screen.generation());
        Frame {
            commands: vec![
                Command::CreateTexture(
                    texture,
                    TextureDesc {
                        size: extent(screen.pixels),
                        format: Format::Rgba8Unorm,
                        usage: TextureUsage::COPY_SRC | TextureUsage::RENDER_ATTACHMENT,
                        samples: SampleCount::One,
                        layers: 0,
                    },
                ),
                Command::Present {
                    target: PresentTarget::Surface {
                        surface: SURFACE,
                        texture,
                    },
                },
            ],
            bytes: vec![],
        }
    }

    fn outcome(screen: &mut VulkanScreen, index: u32, hold: bool) -> Result<Presented, String> {
        let id = SubmissionId(u64::from(index) + 1);
        screen.device.hold_test_completion(hold);
        screen.submit(id, &frame(screen, index));
        if hold {
            let early = screen.poll();
            screen.device.hold_test_completion(false);
            require(
                early.is_empty() && !screen.pending.is_empty(),
                "commit escaped before the present fault",
            )?;
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let replies = screen.poll();
            for r in &replies {
                match &r.body {
                    ReplyBody::Refused(r) => return Err(r.reason.clone()),
                    ReplyBody::Fault { reason, .. } => return Err(reason.clone()),
                    _ => {}
                }
            }
            if replies
                .iter()
                .any(|r| r.submission == id && matches!(r.body, ReplyBody::Committed))
            {
                return screen
                    .presented()
                    .filter(|(at, _)| *at == id)
                    .map(|p| p.1)
                    .ok_or("commit without the window's outcome".into());
            }
            std::thread::yield_now();
        }
        Err("window did not commit".into())
    }

    fn lose_surface(screen: &mut VulkanScreen, fault: Fault, hold: bool) -> Result<(), String> {
        screen.device.test_window_fault(fault);
        let shown = outcome(screen, 0, hold)?;
        require(
            shown == Presented::Lost && screen.acquire()? == Presented::Lost,
            "the lost surface did not request renewal",
        )
    }

    fn renew(screen: &mut VulkanScreen, native: [u32; 2], strict: bool) -> Result<(), String> {
        let old = screen.renew(owner(native, strict)).map_err(|e| e.0)?;
        require(old.is_some(), "renewal lost the old window owner")
    }

    fn surface(fault: Fault, hold: bool) -> Result<(), String> {
        let mut screen = open()?;
        lose_surface(&mut screen, fault, hold)?;
        renew(&mut screen, SIZE, false)?;
        require(
            screen.generation() == 1 && outcome(&mut screen, 1, false)? == Presented::Shown,
            "renewal did not show on the original device",
        )
    }

    #[test]
    #[ignore = "requires a Vulkan headless surface"]
    fn seeded_window_surface_loss_at_acquire_and_present() {
        for fault in [Fault::AcquireLost, Fault::PresentLost] {
            surface(fault, true).unwrap();
        }
        // An outdated surface skips this frame but does not request a new owner.
        for seed in [Fault::AcquireOutdated, Fault::PresentOutdated] {
            assert_eq!(
                surface(seed, false).unwrap_err(),
                "the lost surface did not request renewal"
            );
        }
    }

    fn device(
        fault: Fault,
        close: bool,
        poll: fn(&mut VulkanScreen) -> Vec<Reply>,
    ) -> Result<(), String> {
        let mut screen = open()?;
        require(
            outcome(&mut screen, 0, false)? == Presented::Shown,
            "window did not present",
        )?;
        screen.device.test_window_fault(fault);
        let id = SubmissionId(2);
        screen.submit(id, &frame(&screen, 1));
        let replies = poll(&mut screen);
        require(
            matches!(
                replies.first().map(|r| &r.body),
                Some(ReplyBody::DeviceLost { generation: 1 })
            ) && screen.presented() == Some((id, Presented::Device))
                && screen.acquire()? == Presented::Device,
            "device loss was not the first reply",
        )?;
        if close {
            require(
                screen.take_window().is_some() && screen.take_window().is_none(),
                "lost window owner was not returned once",
            )
        } else {
            screen.restore(true)?;
            require(
                screen.generation() == 2 && outcome(&mut screen, 0, false)? == Presented::Shown,
                "recovered device did not present",
            )
        }
    }

    #[test]
    #[ignore = "requires a Vulkan headless surface"]
    fn seeded_window_device_loss_returns_the_owner_and_recovers() {
        // The window can close after a reported loss and before the host polls it.
        let mut screen = open().unwrap();
        screen.simulate_loss();
        assert_eq!(screen.acquire().unwrap(), Presented::Device);
        assert!(screen.take_window().is_some());
        for close in [true, false] {
            device(Fault::AcquireTimeout, close, Device::poll).unwrap();
            // Present has already committed the frame when the driver reports device loss.
            device(Fault::PresentDeviceLost, close, Device::poll).unwrap();
            assert_eq!(
                device(Fault::PresentDeviceLost, close, |screen| screen
                    .poll_with(|_| {}))
                .unwrap_err(),
                "device loss was not the first reply"
            );
            assert_eq!(
                device(Fault::AcquireLost, close, Device::poll).unwrap_err(),
                "device loss was not the first reply"
            );
        }
    }

    fn lost_while_renewing(fault: Fault, reject_loss: bool) -> Result<(), String> {
        use exact_game_native::{shared, Display, Gpu, Note, Renewal, Shown};

        let surfaces = shared();
        let (send, notes) = std::sync::mpsc::channel();
        let renewal = Renewal {
            ask: Box::new(move |note| send.send(note).unwrap()),
            surfaces: surfaces.clone(),
            seed: None,
        };
        let mut gpu = Gpu::window(Ok(open()?), renewal)?;
        gpu.device().device.test_window_fault(Fault::AcquireLost);
        require(
            matches!(gpu.show(frame(gpu.screen(), 0), true)?, Shown::Again)
                && matches!(notes.try_recv(), Ok(Note::Renew))
                && !gpu.ready()?,
            "first surface loss did not request renewal",
        )?;
        gpu.device().device.test_window_fault(fault);
        let mut replacement = owner(SIZE, false);
        replacement.reject_loss = reject_loss;
        surfaces.lock().unwrap().made = Some(Ok(replacement));
        require(
            gpu.ready()? && matches!(notes.try_recv(), Ok(Note::Retired)),
            "replacement did not retire the old owner",
        )?;
        gpu.resize(RESIZED)?;
        // Advance the clock of the replacement retained by this display.
        let now = Instant::now() + RETRY_SPACING;
        gpu.device().window.as_mut().unwrap().time = Some(Arc::new(move || now));
        // A held draw reads the target and presents without a separate acquire.
        require(
            matches!(gpu.show(frame(gpu.screen(), 1), true)?, Shown::Again)
                && matches!(notes.try_recv(), Ok(Note::Renew))
                && !gpu.ready()?,
            "second surface loss did not request renewal",
        )?;
        surfaces.lock().unwrap().made = Some(Ok(owner(RESIZED, false)));
        require(
            gpu.ready()?
                && gpu.screen().generation() == 1
                && matches!(
                    gpu.show(frame(gpu.screen(), 2), true)?,
                    Shown::Done(Some(_))
                ),
            "second renewal did not present",
        )
    }

    #[test]
    #[ignore = "requires a Vulkan headless surface"]
    fn seeded_surface_loss_during_renewal_asks_again() {
        lost_while_renewing(Fault::CreateSurfaceLost, false).unwrap();
        lost_while_renewing(Fault::AttachLost, false).unwrap();
        assert_eq!(
            lost_while_renewing(Fault::AttachLost, true).unwrap_err(),
            "Vulkan native surface lost before it was attached (ERROR_SURFACE_LOST_KHR); fix: retry the call"
        );
        assert_eq!(
            lost_while_renewing(Fault::AttachTimeout, false).unwrap_err(),
            "second surface loss did not request renewal"
        );
    }

    #[test]
    #[ignore = "requires a Vulkan headless surface"]
    fn a_close_after_present_loss_ends_before_requesting_a_window() {
        use exact_game_native::{shared, Event, Gpu, Note, Renewal, World, VIEW};
        let mut screen = open().unwrap();
        lose_surface(&mut screen, Fault::PresentLost, false).unwrap();
        let (send, notes) = std::sync::mpsc::channel();
        let renewal = Renewal {
            surfaces: shared(),
            seed: None,
            ask: Box::new(move |note| send.send(note).unwrap()),
        };
        let gpu = Gpu::window(Ok(screen), renewal).unwrap();
        let options = exact_game_guide::window();
        let mut session = options.start.session(None).unwrap();
        session.attach(VIEW, SIZE.map(|n| n as f32), 1.0).unwrap();
        let mut world = World::new(session, options.bindings, Box::new(gpu)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Event::Close).unwrap();
        assert!(matches!(world.run_by(rx, Instant::now()), Note::Closed(s) if s.turns == 0));
        drop(world);
        assert!(matches!(
            notes.try_iter().collect::<Vec<_>>().as_slice(),
            [Note::Retired]
        ));
    }

    #[test]
    #[ignore = "requires a Vulkan headless surface"]
    fn only_a_shown_frame_resets_the_renewal_count() {
        let start = Instant::now();
        let elapsed = Arc::new(AtomicUsize::new(0));
        let window = || {
            let elapsed = elapsed.clone();
            let mut layer = owner(SIZE, false);
            layer.time = Some(Arc::new(move || {
                start + Duration::from_secs(elapsed.load(Ordering::Relaxed) as u64)
            }));
            layer
        };
        let mut screen = open_window(window()).unwrap();
        lose_surface(&mut screen, Fault::PresentLost, false).unwrap();
        for episode in 0..2 {
            for attempt in 0..3 {
                assert!(screen.renewal_due().unwrap());
                if attempt < 2 {
                    screen.device.test_window_fault(Fault::AttachLost);
                }
                assert!(screen.renew(window()).is_ok_and(|old| old.is_some()));
                elapsed.fetch_add(1, Ordering::Relaxed);
                if attempt < 2 {
                    assert_eq!(
                        outcome(&mut screen, 1 + episode * 4 + attempt, false).unwrap(),
                        Presented::Lost
                    );
                }
            }
            if episode == 0 {
                assert_eq!(outcome(&mut screen, 4, false).unwrap(), Presented::Shown);
            }
            screen.device.test_window_fault(Fault::PresentLost);
            assert_eq!(
                outcome(&mut screen, 9 + episode, true).unwrap(),
                Presented::Lost
            );
        }
        assert_eq!(screen.renewal_due().unwrap_err(), SURFACE_LOSS);
    }

    mod schedules {
        include!("window_loss/schedules.rs");
    }

    fn raced_extent(lost_device: bool, strict: bool) -> Result<(), String> {
        let mut screen = open()?;
        // The size event arrived; the native extent can advance once more before renewal.
        screen.device.test_window_fault(Fault::AttachLost);
        screen.resize([10, 7])?;
        require(
            screen.acquire()? == Presented::Lost,
            "resize did not lose its surface",
        )?;
        if lost_device {
            screen.device.test_window_fault(Fault::AttachTimeout);
        }
        renew(&mut screen, RESIZED, strict)?;
        if lost_device {
            require(
                screen.acquire()? == Presented::Device && screen.attachment == Attachment::Detached,
                "device was not lost after detach",
            )?;
            screen.restore(true)?;
        }
        require(
            outcome(&mut screen, 1, false)? == Presented::Again,
            "stale extent was shown",
        )?;
        screen.resize(RESIZED)?;
        require(
            screen.generation() == 1 + u32::from(lost_device)
                && outcome(&mut screen, 2, false)? == Presented::Shown,
            "matching size event did not resume presentation",
        )
    }

    #[test]
    #[ignore = "requires a Vulkan headless surface"]
    fn seeded_renewal_and_device_restore_wait_for_the_raced_size() {
        for lost_device in [false, true] {
            raced_extent(lost_device, false).unwrap();
            let why = raced_extent(lost_device, true).unwrap_err();
            assert!(why.contains("unsupported surface extent"), "{why}");
        }
    }
}
