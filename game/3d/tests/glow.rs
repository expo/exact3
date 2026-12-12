//! A solid's emission that follows a track (LLP 1183.008.004): the shader's
//! definition draws the track's value at every displayed phase, and on this
//! machine's adapter a glow draws the constant's picture at its curve's ends and
//! a picture between them inside it. Each `seeded_` test is a mutation the check
//! beside it refuses.
#![cfg(not(target_arch = "wasm32"))]
use crate::device;

use exact_game_3d::{glow_drawn, glow_words, Glow, Material, Shape, Solid, Solids, Sun};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{Grade, Post, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Frame, Handle, PresentTarget, SampleCount, TextureDesc, TextureUsage,
};

/// The tracks the definition is held to: a rise, an ease, a step, a start at a
/// phase, no duration, a future start, and a start past 2^32 ticks.
fn tracks() -> Vec<Track<[f32; 3]>> {
    let track = |start: u64, phase: u16, ticks: u32, curve: Curve| Track {
        value: [0.0, 1.5, 3.0],
        target: [60_000.0, 30_000.0, 0.25],
        start: Tick(start),
        phase: Phase::from_bits(phase),
        ticks,
        curve,
    };
    vec![
        track(7, 0, 30, Curve::Linear),
        track(7, 0, 30, Curve::EaseOut),
        track(7, 0, 30, Curve::EaseInOut),
        track(7, 0, 5, Curve::Step),
        track(7, 32_768, 30, Curve::Linear),
        track(7, 0, 0, Curve::Linear),
        track(1 << 32 | 5, 0, 30, Curve::EaseIn),
    ]
}

/// The first displayed tick and byte of phase where what the shader's definition
/// draws, with `mutate` applied to its words and phase, differs from the curve.
fn first_difference(mutate: fn(&mut [u32; 12], &mut f32)) -> Option<(u64, u32)> {
    for track in tracks() {
        let from = track.start.0.saturating_sub(2);
        for tick in from..track.start.0 + u64::from(track.ticks) + 3 {
            for byte in 0..256u32 {
                let phase = byte as f32 / 256.0;
                let want = track.at(Tick(tick), phase);
                let (mut words, mut read) = (glow_words(&track), phase);
                mutate(&mut words, &mut read);
                let got = glow_drawn(&words, tick, read);
                if got.map(f32::to_bits) != want.map(f32::to_bits) {
                    return Some((tick, byte));
                }
            }
        }
    }
    None
}

#[test]
fn the_shaders_definition_draws_the_curve_at_every_displayed_phase() {
    assert_eq!(first_difference(|_, _| {}), None);
}

#[test]
fn seeded_a_32_bit_start_is_refused() {
    assert!(first_difference(|words, _| words[9] = 0).is_some());
}

#[test]
fn seeded_a_phase_ignored_is_refused() {
    assert!(first_difference(|_, phase| *phase = 0.0).is_some());
}

/// The view's size in pixels.
const SIZE: [u32; 2] = [32, 24];
/// A glow's target, and the tick its track starts at.
const FULL: [f32; 3] = [40_000.0, 20_000.0, 5_000.0];
const START: u64 = 3;
/// The ticks a displayed tick past 2^32 is ahead of the simulation's.
const HIGH: u64 = 1 << 32;

/// How the ball's emission is declared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub enum Emission {
    #[default]
    None,
    /// The glow: none to full over 4 ticks from `START`.
    Glow,
    /// The constant: full, as an override.
    Full,
    /// The glow, from 2^32 ticks after `START`.
    High,
    /// A negative channel the shader cannot draw.
    Invalid,
}

components! { resources: [Emission] }

struct Ball;
impl Game for Ball {
    type Args = Emission;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_3d::glow_list())
            .list(exact_game_render_core::list())
            .list(exact_game_post::grade_list())
            .list(exact_game_post::tone_map_list())
            .list(list())
    }
    fn setup(w: &mut World, args: &Emission) {
        w.insert_resource(*args);
    }
    fn tick(_: &mut World, _: &Input, _: &Emission) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let emission = *out.resource::<Emission>(w);
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.4, -1.0, -0.3), 100_000.0));
            let mut solid = Solid::new(exact_game_3d::ShapeId(0), exact_game_3d::MaterialId(0));
            if emission == Emission::Full {
                solid.over.emissive = Some(FULL);
            }
            let ball = out
                .instance("ball")
                .look(exact_game_render_core::Place(Pose::IDENTITY));
            let ball = ball.look(solid);
            let start = match emission {
                Emission::Glow | Emission::Invalid => START,
                Emission::High => HIGH + START,
                _ => return,
            };
            let _ = ball.look(Glow::new(Track {
                value: [0.0; 3],
                target: if emission == Emission::Invalid {
                    [-1.0, 0.0, 0.0]
                } else {
                    FULL
                },
                start: Tick(start),
                phase: Phase::ZERO,
                ticks: 4,
                curve: Curve::Linear,
            }));
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        let pose = Pose {
            translation: Vec3::new(0.0, 0.0, 3.0),
            rotation: Quat::IDENTITY,
            ..Pose::IDENTITY
        };
        v.camera(Camera::new(pose, Lens::perspective(0.9, 0.1)));
        v.post(Grade {
            exposure: -15.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
    }
}

#[test]
#[should_panic(expected = "target: [-1.0, 0.0, 0.0]")]
fn seeded_negative_emission_names_the_invalid_target() {
    frames(Emission::Invalid, &[(1, 0.0)], None);
}

/// The ball's frames under `emission`, each advanced to its tick and drawn at its
/// phase, on one renderer, read back.
fn frames(
    emission: Emission,
    at: &[(u64, f32)],
    fault: Option<exact_game_3d::SolidsFault>,
) -> Vec<Frame> {
    let mut sim = Sim::new::<Ball>(emission, 1, Identity::default()).unwrap();
    let size = Size {
        width: SIZE[0] as f32,
        height: SIZE[1] as f32,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    let mut solids = Solids::new();
    solids.glows();
    if let Some(fault) = fault {
        solids.inject(fault);
    }
    solids.shape(Shape::sphere(0.8, 24));
    solids.material(Material::new([0.2, 0.2, 0.2]));
    renderer.add(solids);
    renderer.add(Post::builtins().lit());
    let target = Handle::new(0, 1);
    let mut out = Vec::new();
    for (n, &(tick, phase)) in at.iter().enumerate() {
        let ran = tick - sim.tick().0;
        renderer.advance(&mut sim, &mut [&mut view], ran, &Settings::default());
        let mut frame = renderer.frame(&sim, &view, phase, PresentTarget::SharedTexture(target));
        if n == 0 {
            let desc = TextureDesc {
                size: exact_gpu_device::Size {
                    width: SIZE[0],
                    height: SIZE[1],
                },
                format: TARGET_FORMAT,
                usage: TextureUsage::RENDER_ATTACHMENT
                    | TextureUsage::COPY_SRC
                    | TextureUsage::TEXTURE_BINDING,
                samples: SampleCount::One,
                layers: 0,
            };
            frame
                .commands
                .insert(0, Command::CreateTexture(target, desc));
        }
        frame.commands.push(Command::ReadTexture {
            texture: target,
            into: n as u64,
        });
        out.push(frame);
    }
    out
}

/// The pictures of `frames` on a device of their own, or none with no adapter.
fn pictures(frames: &[Frame]) -> Option<Vec<Vec<u8>>> {
    Some(device::draw(&mut device::device()?, frames))
}

/// The red channel at the view's centre: the ball's.
fn centre(picture: &[u8]) -> u8 {
    let at = 4 * (SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) as usize;
    picture[at]
}

/// The glow's pictures: at the start, at a quarter and three quarters of a tick
/// in the rise, and after the end; then none's and the constant's.
fn glow_pictures(fault: Option<exact_game_3d::SolidsFault>) -> Option<[Vec<u8>; 6]> {
    // A frame at a phase short of one shows the tick before the one presented.
    let at = [
        (START + 1, 0.0),
        (START + 2, 0.25),
        (START + 2, 0.75),
        (START + 40, 1.0),
    ];
    let glowing = pictures(&frames(Emission::Glow, &at, fault))?;
    let none = pictures(&frames(Emission::None, &[(START + 40, 1.0)], None))?;
    let full = pictures(&frames(Emission::Full, &[(START + 40, 1.0)], None))?;
    let [a, b, c, d]: [Vec<u8>; 4] = glowing.try_into().unwrap();
    Some([a, b, c, d, none[0].clone(), full[0].clone()])
}

/// Whether the glow's pictures are what its curve says: none's at its start, the
/// constant's after its end, and a brighter one later in the rise.
fn as_the_curve(fault: Option<exact_game_3d::SolidsFault>) -> Option<Result<(), String>> {
    let [start, quarter, three, end, none, full] = glow_pictures(fault)?;
    let lit = [&start, &quarter, &three, &end].map(|p| centre(p));
    let check = || {
        if start != none {
            return Err(format!("the start is not none's picture: {lit:?}"));
        }
        if end != full {
            return Err(format!("the end is not the constant's picture: {lit:?}"));
        }
        if !(lit[0] < lit[1] && lit[1] < lit[2] && lit[2] < lit[3]) {
            return Err(format!("the rise is not brighter at each frame: {lit:?}"));
        }
        Ok(())
    };
    Some(check())
}

#[test]
fn a_glow_draws_the_constants_picture_at_its_ends_and_rises_between() {
    match as_the_curve(None) {
        None => eprintln!("not run: no adapter"),
        Some(result) => result.unwrap(),
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_glow_that_ignores_the_phase_is_refused() {
    if let Some(result) = as_the_curve(Some(exact_game_3d::SolidsFault::GlowPhaseIgnored)) {
        let refused = result.expect_err("a glow that ignores the phase was accepted");
        assert!(refused.contains("brighter"), "{refused}");
    }
}

/// Moves a frame's displayed tick, `tick` at a phase of one, on by [`HIGH`], where
/// each pass writes it: the last four words of its globals with the displayed time
/// (`exact_globals.time`: the tick's low and high words, its phase, zero).
fn displayed_past_two_to_the_32(frame: &mut Frame, tick: u64) {
    let Frame { commands, bytes } = frame;
    let mut moved = 0;
    for command in commands.iter() {
        let Command::WriteBuffer { bytes: range, .. } = command else {
            continue;
        };
        if range.length != 352 {
            continue;
        }
        let at = range.offset as usize + 336;
        let word = |n: usize| u32::from_le_bytes(bytes[at + 4 * n..][..4].try_into().unwrap());
        assert_eq!(
            [word(0), word(1), word(2)],
            [tick as u32, 0, 0],
            "the displayed time"
        );
        bytes[at + 4..at + 8].copy_from_slice(&((tick + HIGH) >> 32).to_le_bytes()[..4]);
        moved += 1;
    }
    assert!(moved > 0, "the frame writes the displayed time");
}

/// The glow that starts past 2^32 ticks, drawn after its end at a displayed tick
/// past 2^32; then the constant's picture, and none's.
fn high_pictures(fault: Option<exact_game_3d::SolidsFault>) -> Option<[Vec<u8>; 3]> {
    let end = START + 40;
    let mut high = frames(Emission::High, &[(end, 1.0)], fault);
    displayed_past_two_to_the_32(&mut high[0], end);
    let high = pictures(&high)?.remove(0);
    let full = pictures(&frames(Emission::Full, &[(end, 1.0)], None))?.remove(0);
    let none = pictures(&frames(Emission::None, &[(end, 1.0)], None))?.remove(0);
    Some([high, full, none])
}

/// A glow that starts past 2^32 ticks draws the constant's picture after its end,
/// at a displayed tick past 2^32: the shader reads both words of the tick.
#[test]
fn a_glow_past_two_to_the_32_ticks_draws_its_end() {
    match high_pictures(None) {
        None => eprintln!("not run: no adapter"),
        Some([high, full, none]) => {
            assert!(full != none, "the constant's picture is not none's");
            assert!(
                high == full,
                "the glow past 2^32 is not the constant's picture at its end"
            );
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_displayed_tick_read_as_its_low_word_is_refused() {
    let fault = Some(exact_game_3d::SolidsFault::GlowTickLow);
    if let Some([high, full, none]) = high_pictures(fault) {
        assert!(
            high != full,
            "a displayed tick read as its low word draws the end"
        );
        assert!(
            high == none,
            "a displayed tick read as its low word draws the start"
        );
    }
}

/// A producer not told it draws glows has the shader text it had; one told adds
/// the glow and reads the displayed time.
#[test]
fn a_producer_not_told_links_no_glow_text() {
    let text = |glows: bool| {
        let mut solids = Solids::new();
        if glows {
            solids.glows();
        }
        solids.shape(Shape::sphere(0.8, 8));
        let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
        renderer.add(solids);
        let shaders = renderer.shaders();
        shaders
            .into_iter()
            .find(|s| s.name == "solids")
            .unwrap()
            .text
    };
    let (plain, glowing) = (text(false), text(true));
    assert!(!plain.contains("lit_glow") && !plain.contains("exact_track_fraction"));
    assert!(glowing.contains("var c = lit_glow(m);") && glowing.contains("time: vec4u"));
    assert_eq!(plain, plain.replace("lit_glow", ""));
}
