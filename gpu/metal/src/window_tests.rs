//! A window's present, on a layer with no window (LLP 1187 D4.2): an RGBA8
//! picture presented to a BGRA8 layer reaches the drawable as the same colours in
//! the layer's order, the drawable read back after the picture is in it is that
//! picture, and a drawable acquired early is the one the present takes, once.
use super::tests::Seed;
use super::*;
use objc2_quartz_core::CAMetalLayer;
use std::time::Duration;

const SURFACE: SurfaceId = SurfaceId(5);
const PICTURE: Handle<Texture> = Handle::new(0, 1);
const SIDE: u32 = 8;

fn frame(commands: Vec<Command>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}

/// Each pixel's RGBA bytes: a gradient no two pixels share.
fn picture() -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| [(i * 4) as u8, (255 - i * 3) as u8, (i * 7 % 256) as u8, 255])
        .collect()
}

pub(super) fn wait(
    d: &mut MetalDevice,
    id: u64,
    read: Option<u64>,
) -> Result<(bool, Option<Vec<u8>>), String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let (mut skipped, mut committed, mut got) = (false, false, None);
    while std::time::Instant::now() < deadline
        && !(committed && (got.is_some() || skipped || read.is_none()))
    {
        for reply in d.poll() {
            match reply.body {
                _ if reply.submission != SubmissionId(id) => {}
                ReplyBody::Committed => committed = true,
                ReplyBody::PresentSkipped { .. } => skipped = true,
                ReplyBody::Readback { id, bytes, .. } if Some(id) == read => got = Some(bytes),
                ReplyBody::Refused(r) => return Err(r.reason),
                ReplyBody::Fault { reason, .. } => return Err(reason),
                _ => {}
            }
        }
        std::thread::yield_now();
    }
    match committed && (got.is_some() || skipped || read.is_none()) {
        true => Ok((skipped, got)),
        false => Err(format!(
            "submission {id} did not answer in ten seconds (committed {committed}, read {})",
            got.is_some()
        )),
    }
}

/// Presents the picture to a BGRA8 layer through a drawable acquired early, read
/// back; then presents once more with none held.
fn presents(seed: Seed) -> Result<(), String> {
    let mut d = MetalDevice::new(Capabilities::default())?;
    d.seed = seed;
    let layer = CAMetalLayer::new();
    let config = MetalSurfaceConfig {
        width: SIDE,
        height: SIDE,
        format: crate::WINDOW_FORMAT,
        allows_next_drawable_timeout: true,
    };
    d.convert_presents()?;
    d.attach_metal_layer(SURFACE, layer, config)?;
    let desc = TextureDesc {
        size: Size {
            width: SIDE,
            height: SIDE,
        },
        samples: SampleCount::One,
        usage: TextureUsage::COPY_DST | TextureUsage::COPY_SRC | TextureUsage::RENDER_ATTACHMENT,
        format: Format::Rgba8Unorm,
        layers: 0,
    };
    let rgba = picture();
    let bytes = ByteRange {
        offset: 0,
        length: rgba.len() as u32,
    };
    let rect = Rect {
        x: 0,
        y: 0,
        width: SIDE,
        height: SIDE,
    };
    let present = Command::Present {
        target: PresentTarget::Surface {
            surface: SURFACE,
            texture: PICTURE,
        },
    };
    let make = Frame {
        commands: vec![
            Command::CreateTexture(PICTURE, desc),
            Command::WriteTexture(PICTURE, rect, bytes, SIDE * 4, 0),
        ],
        bytes: rgba.clone(),
    };
    d.submit(SubmissionId(1), &make);
    wait(&mut d, 1, None)?;
    if !d.acquire_drawable(SURFACE, Duration::from_secs(1))? || !d.holds_drawable(SURFACE) {
        return Err("no drawable was held".into());
    }
    d.read_window(SURFACE, 9)?;
    d.submit(SubmissionId(2), &frame(vec![present.clone()]));
    let (skipped, read) = wait(&mut d, 2, Some(9))?;
    let read = read
        .filter(|_| !skipped)
        .ok_or("the held drawable was not presented")?;
    let swapped: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    if read != swapped {
        let at = read
            .chunks(4)
            .zip(swapped.chunks(4))
            .position(|(a, b)| a != b);
        return Err(format!(
            "the drawable is not the picture in the layer's order; first differing pixel {at:?}"
        ));
    }
    if d.holds_drawable(SURFACE) {
        return Err("the presented drawable is still held".into());
    }
    // A drawable acquired and released is not presented; the present takes its own.
    d.acquire_drawable(SURFACE, Duration::from_secs(1))?;
    d.release_drawable(SURFACE)?;
    if d.holds_drawable(SURFACE) {
        return Err("a released drawable is still held".into());
    }
    d.submit(SubmissionId(3), &frame(vec![present]));
    if wait(&mut d, 3, None)?.0 {
        return Err("a present on nextDrawable found no drawable".into());
    }
    Ok(())
}

#[test]
fn an_rgba_picture_reaches_a_bgra_layer_as_its_colours() {
    presents(Seed::None).unwrap();
}

#[test]
fn seeded_a_present_that_skips_the_conversion_is_refused() {
    let refusal = presents(Seed::SkipsConversion).unwrap_err();
    assert!(refusal.contains("not the picture"), "{refusal}");
}

#[test]
fn seeded_a_window_read_before_the_picture_is_in_it_is_refused() {
    let refusal = presents(Seed::ReadsBeforePicture).unwrap_err();
    assert!(refusal.contains("not the picture"), "{refusal}");
}

/// A layer of another format than the picture's, with no conversion between
/// them, is refused before anything is encoded.
#[test]
fn a_picture_no_conversion_reaches_is_refused() {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    let config = MetalSurfaceConfig {
        width: SIDE,
        height: SIDE,
        format: Format::Bgra8UnormSrgb,
        allows_next_drawable_timeout: true,
    };
    d.attach_metal_layer(SURFACE, CAMetalLayer::new(), config)
        .unwrap();
    let desc = TextureDesc {
        size: Size {
            width: SIDE,
            height: SIDE,
        },
        samples: SampleCount::One,
        usage: TextureUsage::COPY_SRC | TextureUsage::RENDER_ATTACHMENT,
        format: Format::Rgba8Unorm,
        layers: 0,
    };
    let present = Command::Present {
        target: PresentTarget::Surface {
            surface: SURFACE,
            texture: PICTURE,
        },
    };
    d.submit(
        SubmissionId(1),
        &frame(vec![Command::CreateTexture(PICTURE, desc), present]),
    );
    let refusal = wait(&mut d, 1, None).unwrap_err();
    assert!(
        refusal.contains("present texture differs from layer"),
        "{refusal}"
    );
}

/// Every state in which a window shows nothing, of those public CoreGraphics
/// reports, is named, and the one in which it can be seen is not.
fn names_unseen(unseen: impl Fn(crate::Session) -> Option<&'static str>) -> Result<(), String> {
    let seen = crate::Session {
        present: true,
        on_console: true,
        asleep: false,
    };
    let cases = [
        (
            crate::Session {
                present: false,
                ..seen
            },
            "no window server session",
        ),
        (
            crate::Session {
                on_console: false,
                ..seen
            },
            "not on the console",
        ),
        (
            crate::Session {
                asleep: true,
                ..seen
            },
            "asleep",
        ),
    ];
    for (state, why) in cases {
        match unseen(state) {
            Some(named) if named.contains(why) => {}
            other => return Err(format!("{state:?} reads as {other:?}, not {why}")),
        }
    }
    match unseen(seen) {
        None => Ok(()),
        Some(named) => Err(format!("a screen that can be seen reads as {named}")),
    }
}

#[test]
fn a_session_off_the_console_or_asleep_is_named_and_one_that_can_be_seen_is_not() {
    names_unseen(crate::Session::unseen).unwrap();
}

#[test]
fn seeded_a_sleeping_display_left_unread_is_refused() {
    let seeded = |s: crate::Session| crate::Session { asleep: false, ..s }.unseen();
    let refusal = names_unseen(seeded).unwrap_err();
    assert!(refusal.contains("not asleep"), "{refusal}");
}

#[test]
fn seeded_every_screen_named_unseen_is_refused() {
    let seeded = |s: crate::Session| s.unseen().or(Some("the display is asleep"));
    let refusal = names_unseen(seeded).unwrap_err();
    assert!(refusal.contains("can be seen"), "{refusal}");
}

/// The machine this runs on, as the windowed checks read it before a window:
/// a logged-in session's on-console entry is read, not taken as false.
#[cfg(target_os = "macos")]
#[test]
fn this_session_is_read() {
    let now = crate::Session::now().unwrap();
    eprintln!("this session: {now:?}, unseen {:?}", now.unseen());
}

/// Scaled presentation (`0.75x -> 1.0x`) upsamples cleanly into the full main-owned drawable
/// for both native BGRA8 and converted RGBA8 sources without mutating `CAMetalLayer.drawableSize`
/// (`LLP 1226.002 D1`).
#[test]
fn scaled_present_upsamples_into_existing_drawable_pixels() {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    let layer = CAMetalLayer::new();
    let (dst_w, dst_h) = (64u32, 32u32);
    let (src_w, src_h) = (48u32, 24u32);
    let config = MetalSurfaceConfig {
        width: dst_w,
        height: dst_h,
        format: crate::WINDOW_FORMAT,
        allows_next_drawable_timeout: true,
    };
    d.convert_presents().unwrap();
    d.attach_metal_layer(SURFACE, layer.clone(), config)
        .unwrap();

    let mut run_case = |sub_base: u64, tex_idx: u32, fmt: Format, bytes: Vec<u8>| {
        let h = Handle::new(tex_idx, 1);
        let desc = TextureDesc {
            size: Size {
                width: src_w,
                height: src_h,
            },
            samples: SampleCount::One,
            usage: TextureUsage::COPY_DST
                | TextureUsage::COPY_SRC
                | TextureUsage::RENDER_ATTACHMENT,
            format: fmt,
            layers: 0,
        };
        let make = Frame {
            commands: vec![
                Command::CreateTexture(h, desc),
                Command::WriteTexture(
                    h,
                    Rect {
                        x: 0,
                        y: 0,
                        width: src_w,
                        height: src_h,
                    },
                    ByteRange {
                        offset: 0,
                        length: bytes.len() as u32,
                    },
                    src_w * 4,
                    0,
                ),
            ],
            bytes,
        };
        d.submit(SubmissionId(sub_base), &make);
        wait(&mut d, sub_base, None).unwrap();
        assert!(d.acquire_drawable(SURFACE, Duration::from_secs(1)).unwrap());
        d.read_window(SURFACE, sub_base + 100).unwrap();
        d.submit(
            SubmissionId(sub_base + 1),
            &frame(vec![Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture: h,
                },
            }]),
        );
        let (skipped, read) = wait(&mut d, sub_base + 1, Some(sub_base + 100)).unwrap();
        assert!(!skipped, "scaled present skipped for {fmt:?}");
        assert_eq!(
            (layer.drawableSize().width, layer.drawableSize().height),
            (f64::from(dst_w), f64::from(dst_h))
        );
        let out = read.expect("drawable readback bytes");
        assert_eq!(out.len(), (dst_w * dst_h * 4) as usize);
        let px = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * dst_w + x) * 4) as usize;
            [out[i], out[i + 1], out[i + 2], out[i + 3]]
        };
        // Drawable format is BGRA8Unorm: RED=[0,0,255,255], GREEN=[0,255,0,255],
        // BLUE=[255,0,0,255], YELLOW=[0,255,255,255].
        assert_eq!(px(0, 0), [0, 0, 255, 255], "{fmt:?} TL RED");
        assert_eq!(px(dst_w - 1, 0), [0, 255, 0, 255], "{fmt:?} TR GREEN");
        assert_eq!(px(0, dst_h - 1), [255, 0, 0, 255], "{fmt:?} BL BLUE");
        assert_eq!(
            px(dst_w - 1, dst_h - 1),
            [0, 255, 255, 255],
            "{fmt:?} BR YELLOW"
        );
    };

    // 1. BGRA8 -> BGRA8 scaled present
    let mut bgra = Vec::with_capacity((src_w * src_h * 4) as usize);
    for y in 0..src_h {
        for x in 0..src_w {
            let c: [u8; 4] = match (x < src_w / 2, y < src_h / 2) {
                (true, true) => [0, 0, 255, 255],
                (false, true) => [0, 255, 0, 255],
                (true, false) => [255, 0, 0, 255],
                (false, false) => [0, 255, 255, 255],
            };
            bgra.extend_from_slice(&c);
        }
    }
    run_case(10, 10, Format::Bgra8Unorm, bgra);

    // 2. RGBA8 -> BGRA8 scaled present (Apple World path)
    let mut rgba = Vec::with_capacity((src_w * src_h * 4) as usize);
    for y in 0..src_h {
        for x in 0..src_w {
            let c: [u8; 4] = match (x < src_w / 2, y < src_h / 2) {
                (true, true) => [255, 0, 0, 255],
                (false, true) => [0, 255, 0, 255],
                (true, false) => [0, 0, 255, 255],
                (false, false) => [255, 255, 0, 255],
            };
            rgba.extend_from_slice(&c);
        }
    }
    run_case(20, 11, Format::Rgba8Unorm, rgba);
}
