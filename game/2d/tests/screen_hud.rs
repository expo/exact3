//! Live GPU and lifecycle W1 checks for `Sprites::screen_hud()` and `"post.hud"` (LLP 1232.005).
#![cfg(not(target_arch = "wasm32"))]

mod common;

use common::gpu::{attach, draw, open};
use common::*;
use exact_game_2d::{
    glyph_bitmap, hud_list, Alignment, Atlas, HudAnchor, HudNumber, HudRect, HudSprite, HudText,
    PixelArt, Sprite, Sprites,
};
use exact_game_3d::{Material, Shape as Shape3d, Solid, Solids, Sun};
use exact_game_core::math::{Pose, Quat, Vec2, Vec3};
use exact_game_core::*;
use exact_game_post::{
    ao_list, bloom_list, contact_shadows_list, AmbientOcclusion, Bloom, ContactShadows, Post,
    ToneMap, ViewPost,
};
use exact_game_render_core::{
    Changes, ClipId, Draw, Pass, Pipeline, Place, Producer, Records, Registrar, RenderFault,
    Renderer, Reported, Role, ScheduledPass, ViewMath, MAX_CLIPS,
};
use exact_gpu_device::{Capabilities, Device, SampleCount};
use exact_gpu_wgpu::WgpuDevice;
use std::cell::RefCell;
use std::f32::consts::FRAC_PI_4;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];
const CYAN: [u8; 4] = [0, 255, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

fn px_at(pixels: &[[u8; 4]], width: u32, x: u32, y: u32) -> [u8; 4] {
    pixels[(y * width + x) as usize]
}

fn near(got: [u8; 4], want: [u8; 4], tol: i32) -> bool {
    (0..3).all(|c| (got[c] as i32 - want[c] as i32).abs() <= tol)
}

fn expect_refusal(code: &str, f: impl FnOnce()) {
    let err = catch_unwind(AssertUnwindSafe(f)).expect_err("expected refusal panic");
    let msg = err
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| err.downcast_ref::<&str>().copied())
        .unwrap_or("");
    assert!(
        msg.contains(code),
        "expected refusal containing {code:?}, got: {msg:?}"
    );
}

fn hud_atlas() -> Atlas {
    // 2x2 cells of 4x4 pixels: cell 0 = green, cell 1 = blue, cell 2 = yellow, cell 3 = cyan.
    let mut bytes = Vec::with_capacity(8 * 8 * 4);
    for y in 0..8 {
        for x in 0..8 {
            let px = match (x >= 4, y >= 4) {
                (false, false) => GREEN,
                (true, false) => BLUE,
                (false, true) => YELLOW,
                (true, true) => CYAN,
            };
            bytes.extend_from_slice(&px);
        }
    }
    Atlas::new([8, 8], [2, 2], bytes)
}

// ---------------------------------------------------------------------------
// Lit 3D + Post (single & MULTI) + ScreenHud game
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct HudScene {
    yaw: f32,
    multi_post: bool,
    with_world_sprite: bool,
    clip_mode: u8,
    pixel_art: bool,
    with_hud: bool,
}

impl Default for HudScene {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            multi_post: false,
            with_world_sprite: false,
            clip_mode: 0,
            pixel_art: false,
            with_hud: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct DummyLook;
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct DummyLookB;

components! {
    resources: [HudScene],
    looks: [DummyLook, DummyLookB],
}

struct LitHudGame;

impl Game for LitHudGame {
    type Args = HudScene;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_3d::list())
            .list(exact_game_post::list())
            .list(bloom_list())
            .list(ao_list())
            .list(contact_shadows_list())
            .list(exact_game_2d::list())
            .list(hud_list())
            .list(exact_game_render_core::list())
    }

    fn setup(w: &mut World, args: &HudScene) {
        w.insert_resource(*args);
    }

    fn tick(_: &mut World, _: &Input, _: &HudScene) {}

    fn present(w: &Read, out: &mut Present, _: &Settings) {
        let cfg = *w.resource::<HudScene>();
        if !cfg.pixel_art {
            out.global(|out| {
                out.instance("sun")
                    .look(Sun::new(Vec3::new(0.2, -0.5, -1.0), 100_000.0));
                // Large occluding 3D box directly in front of the camera (closer than HUD z=0.0001).
                out.instance("occluder")
                    .look(Place(Pose {
                        translation: Vec3::new(0.0, 0.0, 1.2),
                        scale: Vec3::new(12.0, 12.0, 0.4),
                        ..Pose::IDENTITY
                    }))
                    .look(Solid::new(
                        exact_game_3d::ShapeId(0),
                        exact_game_3d::MaterialId(0),
                    ));
            });
        }
        if cfg.with_world_sprite {
            out.global(|out| {
                out.instance("world_sprite")
                    .look(Place(Pose {
                        translation: Vec3::new(0.0, 0.0, 1.8),
                        ..Pose::IDENTITY
                    }))
                    .look(Sprite::cell(3, Vec2::splat(1.2)));
            });
        }
    }

    fn view(w: &Read, v: &mut ViewTick) {
        let cfg = *w.resource::<HudScene>();
        if cfg.pixel_art {
            v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(10.0)));
        } else {
            let cam_pose = Pose {
                translation: Vec3::new(0.0, 0.0, 3.0),
                rotation: Quat::from_axis_angle(Vec3::Y, cfg.yaw),
                ..Pose::IDENTITY
            };
            v.camera(Camera::new(cam_pose, Lens::perspective(1.0, 0.1)));
            v.post(ToneMap::filmic());
            if cfg.multi_post {
                v.post(AmbientOcclusion::default());
                v.post(ContactShadows::default());
                v.post(Bloom::default());
            }
        }
        if !cfg.with_hud || v.anchor("no_hud").is_some() {
            return;
        }
        let size = v.size_points();
        let safe = v.safe_area();
        let top_left =
            HudAnchor::TopLeft.place(size, safe, Vec2::new(24.0, 20.0), Vec2::new(4.0, 4.0));
        match cfg.clip_mode {
            0 => {
                // Full HUD look coverage: HudRect, HudSprite, HudText, HudNumber.
                v.instance("hud_rect")
                    .look(HudRect::new(top_left, Vec2::new(24.0, 20.0), RED).order(1));
                let top_right = HudAnchor::TopRight.place(
                    size,
                    safe,
                    Vec2::new(20.0, 20.0),
                    Vec2::new(-4.0, 4.0),
                );
                v.instance("hud_sprite")
                    .look(HudSprite::cell(0, top_right, Vec2::new(20.0, 20.0)).order(2));
                let bot_left = HudAnchor::BottomLeft.place(
                    size,
                    safe,
                    Vec2::new(40.0, 14.0),
                    Vec2::new(4.0, -4.0),
                );
                v.instance("hud_text").look(
                    HudText::new("HI", bot_left, 14.0, YELLOW)
                        .alignment(Alignment::Start)
                        .order(3),
                );
                let bot_right = HudAnchor::BottomRight.place(
                    size,
                    safe,
                    Vec2::new(36.0, 14.0),
                    Vec2::new(-4.0, -4.0),
                );
                v.instance("hud_num").look(
                    HudNumber::new(42, bot_right, 14.0, WHITE)
                        .digits(2)
                        .alignment(Alignment::Start)
                        .order(4),
                );
            }
            1 | 2 => {
                // Mid-batch clip transitions: clip 0 -> clip A -> clip B -> empty clip -> clip 0.
                let clip_a = if cfg.clip_mode == 1 {
                    [10.0, 10.0, 20.0, 20.0]
                } else {
                    [20.0, 10.0, 20.0, 20.0]
                };
                let clip_b = [60.0, 10.0, 20.0, 20.0];
                let empty_clip = [500.0, 500.0, 10.0, 10.0];
                v.instance("clip_unclipped_0").look(
                    HudRect::new(Vec2::new(4.0, 60.0), Vec2::new(16.0, 16.0), GREEN).order(1),
                );
                v.instance("clip_a").look(
                    HudRect::new(Vec2::new(0.0, 0.0), Vec2::new(50.0, 40.0), RED)
                        .clip(clip_a)
                        .order(2),
                );
                v.instance("clip_b").look(
                    HudRect::new(Vec2::new(50.0, 0.0), Vec2::new(50.0, 40.0), BLUE)
                        .clip(clip_b)
                        .order(3),
                );
                v.instance("clip_empty").look(
                    HudRect::new(Vec2::new(0.0, 42.0), Vec2::new(120.0, 16.0), YELLOW)
                        .clip(empty_clip)
                        .order(4),
                );
                v.instance("clip_unclipped_1").look(
                    HudRect::new(Vec2::new(80.0, 60.0), Vec2::new(24.0, 16.0), CYAN).order(5),
                );
            }
            _ => {}
        }
    }
}

fn build_lit_renderer(
    caps: Capabilities,
    gen: u32,
    id: u64,
    multi_post: bool,
    with_world_sprite: bool,
    msaa: SampleCount,
) -> Renderer {
    let mut r = Renderer::for_post(caps, gen, id);
    if msaa != SampleCount::One {
        r.msaa(msaa);
    }
    let mut solids = Solids::new();
    let box_shape = solids.shape(Shape3d::cuboid(Vec3::splat(0.5)));
    assert_eq!(box_shape.0, 0);
    let mat = solids.material(Material::new([0.08, 0.14, 0.35]).roughness(0.8));
    assert_eq!(mat.0, 0);
    r.add(solids);
    if with_world_sprite {
        r.add(Sprites::new(hud_atlas()));
    }
    if multi_post {
        r.add(
            Post::builtins()
                .lit()
                .effect::<AmbientOcclusion>()
                .effect::<ContactShadows>()
                .effect::<Bloom>()
                .registered::<true, true>(),
        );
    } else {
        r.add(Post::new().lit().registered::<false, true>());
    }
    r.add(Sprites::screen_hud().atlas(hud_atlas()));
    r.light(ViewId(0));
    r
}

fn render_once(
    device: &mut WgpuDevice,
    renderer: &mut Renderer,
    sim: &Sim,
    view: &View,
    surface: u32,
    attach_target: bool,
) -> Vec<[u8; 4]> {
    let px = view.size_pixels();
    if attach_target {
        attach(device, surface, px).expect("attach surface");
    }
    let frame = renderer.frame(sim, view, 1.0, target(surface, device.generation()));
    draw(device, frame, surface).expect("draw frame")
}

// ---------------------------------------------------------------------------
// Live GPU suite
// ---------------------------------------------------------------------------

fn check_lit_hud(multi_post: bool, yaw: f32, fault: Option<RenderFault>, surface: u32) -> Check {
    let Some(mut device) = open("check_lit_hud") else {
        return Ok(());
    };
    let caps = Capabilities::default();
    let cfg = HudScene {
        yaw,
        multi_post,
        ..HudScene::default()
    };
    let mut sim = Sim::new::<LitHudGame>(cfg, 1, Identity::default()).unwrap();
    let mut v = view(128, 128, 1.0).lit();
    let mut r = build_lit_renderer(
        caps,
        device.generation(),
        10 + surface as u64,
        multi_post,
        false,
        SampleCount::One,
    );
    #[cfg(debug_assertions)]
    if let Some(f) = fault {
        r.inject(f);
    }
    r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
    let pixels = render_once(&mut device, &mut r, &sim, &v, surface, true);
    // HudRect at (4, 4) size (24, 20) -> center (16, 14) must be bright RED on top of 3D box.
    let rect_px = px_at(&pixels, 128, 16, 14);
    ensure!(
        rect_px[0] > 200 && rect_px[1] < 40 && rect_px[2] < 40,
        "HUD rect at (16, 14) expected red over lit 3D, got {rect_px:?}"
    );
    // HudSprite (cell 0 = GREEN) at top-right (128 - 20 - 4 = 104, 4) size (20, 20) -> (114, 14).
    let sprite_px = px_at(&pixels, 128, 114, 14);
    ensure!(
        sprite_px[1] > 200 && sprite_px[0] < 40 && sprite_px[2] < 40,
        "HUD sprite at (114, 14) expected green, got {sprite_px:?}"
    );
    // HudText ("HI", YELLOW) at bottom-left x=[4..44], y=[108..126]: at least 10 yellow glyph pixels.
    let px_ref = &pixels;
    let text_hits = (4..44)
        .flat_map(|x| (108..126).map(move |y| px_at(px_ref, 128, x, y)))
        .filter(|&p| p[0] > 200 && p[1] > 200 && p[2] < 40)
        .count();
    ensure!(text_hits >= 10, "HUD text glyph hits too low: {text_hits}");
    // HudNumber ("42", WHITE) at bottom-right x=[86..126], y=[108..126]: at least 10 white glyph pixels.
    let num_hits = (86..126)
        .flat_map(|x| (108..126).map(move |y| px_at(px_ref, 128, x, y)))
        .filter(|&p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count();
    ensure!(num_hits >= 10, "HUD number glyph hits too low: {num_hits}");
    Ok(())
}

fn check_scale_safe_area_and_report() {
    let Some(mut device) = open("check_scale_safe_area_and_report") else {
        return;
    };
    let caps = Capabilities::default();
    let cfg = HudScene::default();
    let mut sim_a = Sim::new::<LitHudGame>(cfg, 7, Identity::default()).unwrap();
    let mut sim_b = Sim::new::<LitHudGame>(cfg, 7, Identity::default()).unwrap();
    let mut view_a = view(100, 100, 1.0).lit();
    let mut view_b = View::new(
        ViewId(0),
        Size {
            width: 100.0,
            height: 100.0,
        },
        2.0,
    )
    .lit()
    .with_safe_area(Insets {
        left: 12.0,
        top: 12.0,
        right: 12.0,
        bottom: 12.0,
    })
    .with_anchor(
        "no_hud",
        Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
    );
    let mut r_b = build_lit_renderer(
        caps,
        device.generation(),
        21,
        false,
        false,
        SampleCount::One,
    );
    let mut r = build_lit_renderer(
        caps,
        device.generation(),
        20,
        false,
        false,
        SampleCount::One,
    );
    r.advance(&mut sim_a, &mut [&mut view_a], 1, &Settings::default());
    r_b.advance(&mut sim_b, &mut [&mut view_b], 1, &Settings::default());
    // Sim::hash must not depend on viewport scale, safe_area, or HUD presentation.
    assert_eq!(sim_a.hash(), sim_b.hash());

    let px1 = render_once(&mut device, &mut r, &sim_a, &view_a, 10, true);
    assert!(near(px_at(&px1, 100, 16, 14), RED, 30));
    assert!(!near(px_at(&px1, 100, 40, 30), RED, 30));

    // Steady frame at rest: wants_frame == false and zero retained record/payload bytes uploaded.
    let before = r.counters();
    r.advance(&mut sim_a, &mut [&mut view_a], 1, &Settings::default());
    assert!(
        !r.wants_frame(&sim_a, &view_a),
        "steady HUD frame at rest must not wake wants_frame"
    );
    let after = r.counters();
    assert_eq!(
        after.bytes_uploaded, before.bytes_uploaded,
        "steady HUD frame must upload 0 retained bytes"
    );
    assert_eq!(
        after.records_written, before.records_written,
        "steady HUD frame must rewrite 0 records"
    );

    // Change scale 1.0 -> 2.0 (pixels 200x200): wants_frame wakes, rect doubles to [8..56, 8..48].
    view_a.resize(
        Size {
            width: 100.0,
            height: 100.0,
        },
        2.0,
    );
    r.advance(&mut sim_a, &mut [&mut view_a], 1, &Settings::default());
    assert!(
        r.wants_frame(&sim_a, &view_a),
        "scale change must wake view"
    );
    let px2 = render_once(&mut device, &mut r, &sim_a, &view_a, 11, true);
    assert!(near(px_at(&px2, 200, 40, 30), RED, 30));

    // LookReport screen-space bounds match logical [4..28, 4..24] * scale 2.0 = [8..56, 8..48].
    let report = r.report(&sim_a, &view_a, 1.0);
    let rect_hit = report
        .seen
        .iter()
        .find(|item| item.placed.tint == RED)
        .expect("red HudRect reported in screen space");
    assert!(
        (rect_hit.placed.rect[0] - 8.0).abs() <= 1.5
            && (rect_hit.placed.rect[1] - 8.0).abs() <= 1.5
            && (rect_hit.placed.rect[2] - 56.0).abs() <= 1.5
            && (rect_hit.placed.rect[3] - 48.0).abs() <= 1.5,
        "unexpected screen-space LookReport rect: {:?}",
        rect_hit.placed.rect
    );

    // Safe-area change shifts HudAnchor::TopLeft placement and wakes wants_frame.
    view_a.set_safe_area(Insets {
        left: 20.0,
        top: 20.0,
        right: 0.0,
        bottom: 0.0,
    });
    r.advance(&mut sim_a, &mut [&mut view_a], 1, &Settings::default());
    assert!(r.wants_frame(&sim_a, &view_a));
    let px3 = render_once(&mut device, &mut r, &sim_a, &view_a, 11, false);
    assert!(!near(px_at(&px3, 200, 12, 12), RED, 30));
    assert!(near(px_at(&px3, 200, 60, 60), RED, 30));
}

fn check_clips(fault: Option<RenderFault>, surface: u32) -> Check {
    let Some(mut device) = open("check_clips") else {
        return Ok(());
    };
    let caps = Capabilities::default();
    let cfg = HudScene {
        clip_mode: 1,
        ..HudScene::default()
    };
    let mut sim = Sim::new::<LitHudGame>(cfg, 9, Identity::default()).unwrap();
    let mut v = view(120, 100, 1.0).lit();
    let mut r = build_lit_renderer(
        caps,
        device.generation(),
        30 + surface as u64,
        false,
        false,
        SampleCount::One,
    );
    #[cfg(debug_assertions)]
    if let Some(f) = fault {
        r.inject(f);
    }
    r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
    let px = render_once(&mut device, &mut r, &sim, &v, surface, true);
    // Clip A [10..30, 10..30]: inside (20, 20) is RED; outside (4, 20) & (40, 20) are NOT red.
    ensure!(
        near(px_at(&px, 120, 20, 20), RED, 30),
        "inside clip A must be red"
    );
    ensure!(
        !near(px_at(&px, 120, 4, 20), RED, 30) && !near(px_at(&px, 120, 40, 20), RED, 30),
        "outside clip A bled red: {:?} / {:?}",
        px_at(&px, 120, 4, 20),
        px_at(&px, 120, 40, 20)
    );
    // Clip B [60..80, 10..30]: inside (70, 20) is BLUE; outside (54, 20) is NOT blue.
    ensure!(
        near(px_at(&px, 120, 70, 20), BLUE, 30),
        "inside clip B must be blue"
    );
    ensure!(
        !near(px_at(&px, 120, 54, 20), BLUE, 30),
        "outside clip B bled blue: {:?}",
        px_at(&px, 120, 54, 20)
    );
    // Empty offscreen clip on YELLOW rect must NOT paint yellow anywhere.
    ensure!(
        !near(px_at(&px, 120, 50, 50), YELLOW, 30),
        "empty clip rect should have been skipped"
    );
    // First & final unclipped rects (GREEN at (10, 68), CYAN at (90, 68)) draw with full scissor restored.
    ensure!(
        near(px_at(&px, 120, 10, 68), GREEN, 30),
        "initial unclipped rect must draw"
    );
    ensure!(
        near(px_at(&px, 120, 90, 68), CYAN, 30),
        "unclipped rect after clipped spans must restore full scissor"
    );

    // Update clip A in-place via mode 2 ([20..40, 10..30]) -> wakes view & shifts scissor!
    if fault.is_none() {
        sim.edit(|w| {
            w.resource_mut::<HudScene>().clip_mode = 2;
        });
        r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
        ensure!(r.wants_frame(&sim, &v), "update_clip must wake view");
        let px2 = render_once(&mut device, &mut r, &sim, &v, surface, false);
        ensure!(
            !near(px_at(&px2, 120, 14, 20), RED, 30),
            "shifted clip A must clip (14,20)"
        );
        ensure!(
            near(px_at(&px2, 120, 35, 20), RED, 30),
            "shifted clip A must expose (35,20)"
        );
    }
    Ok(())
}

fn check_world_sprites_msaa_pixel_art_and_recovery() {
    let caps = Capabilities::default();
    if let Some(mut device) = open("msaa_and_recovery") {
        let cfg = HudScene {
            with_world_sprite: true,
            ..HudScene::default()
        };
        let mut sim = Sim::new::<LitHudGame>(cfg, 11, Identity::default()).unwrap();
        let mut v = view(128, 128, 1.0).lit();
        let mut r = build_lit_renderer(
            caps,
            device.generation(),
            40,
            false,
            true,
            SampleCount::Four,
        );
        r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
        let px = render_once(&mut device, &mut r, &sim, &v, 30, true);
        assert!(
            near(px_at(&px, 128, 16, 14), RED, 30),
            "HUD rect under MSAA"
        );
        let center = px_at(&px, 128, 64, 64);
        assert!(
            center[1] > 120 && center[2] > 120,
            "world sprite at center expected cyan, got {center:?}"
        );

        // Recovery via rebuild(next_gen) on a fresh device generation redraws identical HUD cleanly.
        if let Some(mut recovered) = open("recovery") {
            let next_gen = recovered.generation();
            r.rebuild(next_gen);
            let px_after = render_once(&mut recovered, &mut r, &sim, &v, 31, true);
            assert!(
                near(px_at(&px_after, 128, 16, 14), RED, 30),
                "HUD after rebuild"
            );
        }
    }

    // Letterboxed PixelArt (64x64 inside 192x128 -> 2x scale = 128x128 centered, 32px left/right bars).
    // HUD rect at top-left (4..28, 4..24) sits INSIDE the left letterbox bar — proving Screen pass
    // is excluded from pixel-art letterbox rasterization!
    if let Some(mut device) = open("pixel_art_hud") {
        let pa_cfg = HudScene {
            pixel_art: true,
            ..HudScene::default()
        };
        let mut pa_sim = Sim::new::<LitHudGame>(pa_cfg, 12, Identity::default()).unwrap();
        let mut pa_view = view(192, 128, 1.0);
        let mut pa_r = Renderer::for_post(caps, device.generation(), 41);
        pa_r.add(Sprites::new(hud_atlas()).pixel_art(PixelArt::new([64, 64])));
        pa_r.add(Post::builtins().registered::<false, false>());
        pa_r.add(Sprites::screen_hud().atlas(hud_atlas()));
        pa_r.advance(&mut pa_sim, &mut [&mut pa_view], 1, &Settings::default());
        let pa_px = render_once(&mut device, &mut pa_r, &pa_sim, &pa_view, 32, true);
        assert!(
            near(px_at(&pa_px, 192, 14, 14), RED, 30),
            "HUD rect must span outer PixelArt letterbox corner, got {:?}",
            px_at(&pa_px, 192, 14, 14)
        );
    }
}

#[test]
fn live_gpu_screen_hud_end_to_end_and_seeded_faults() {
    check_lit_hud(false, 0.0, None, 1).expect("single-pass lit 3D + HUD");
    check_lit_hud(true, 0.0, None, 2).expect("MULTI post lit 3D + HUD");
    check_lit_hud(true, FRAC_PI_4, None, 3).expect("rotated 3D camera keeps HUD fixed");
    #[cfg(debug_assertions)]
    {
        refused(
            check_lit_hud(false, FRAC_PI_4, Some(RenderFault::HudUsesViewCamera), 4),
            "HUD rect",
        );
        refused(
            check_lit_hud(false, 0.0, Some(RenderFault::HudTestsDepth), 5),
            "HUD rect",
        );
    }

    check_scale_safe_area_and_report();

    check_clips(None, 20).expect("mid-batch clips and update_clip");
    #[cfg(debug_assertions)]
    refused(
        check_clips(Some(RenderFault::HudIgnoresClip), 21),
        "outside clip A bled red",
    );

    check_world_sprites_msaa_pixel_art_and_recovery();
}

// ---------------------------------------------------------------------------
// Direct Records clip lifecycle & refusal codes (E0218, E0219, E0235, E0236, E0379)
// ---------------------------------------------------------------------------

struct ClipTestGame;
impl Game for ClipTestGame {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(hud_list())
            .list(exact_game_render_core::list())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(2.0)));
        v.instance("probe").look(DummyLook);
        v.instance("probe_b").look(DummyLookB);
        v.instance("hud")
            .look(HudRect::new(Vec2::ZERO, Vec2::splat(10.0), RED));
    }
}

type SyncHook = Rc<RefCell<Box<dyn FnMut(&Owner, &mut Records<'_>)>>>;

struct ClipHarness<L: Look> {
    name: &'static str,
    enable_clipping: bool,
    on_sync: SyncHook,
    _look: std::marker::PhantomData<L>,
}

const DUMMY_WGSL: &str = r#"
@vertex fn dummy_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i), 0.0, 0.0, 1.0);
}
@fragment fn dummy_fs() -> @location(0) vec4f {
    return vec4f(0.0);
}
"#;

impl<L: Look> Producer for ClipHarness<L> {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name(self.name);
        if self.enable_clipping {
            r.clipping();
        }
        r.look::<L>();
        r.shader(DUMMY_WGSL);
        r.pipeline(Pipeline::new(Role::Color, "dummy_vs", &[]).fragment("dummy_fs"));
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        let Some((owner, _)) = changes.of::<L>().next() else {
            return;
        };
        (self.on_sync.borrow_mut())(owner, out);
    }
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

fn run_clip_sync(enable_clipping: bool, f: impl FnMut(&Owner, &mut Records<'_>) + 'static) {
    let mut sim = Sim::new::<ClipTestGame>((), 0, Identity::default()).unwrap();
    let mut v = view(64, 64, 1.0);
    let mut r = Renderer::new(Capabilities::default(), 1, 90);
    r.add(ClipHarness::<DummyLook> {
        name: "clip_probe",
        enable_clipping,
        on_sync: Rc::new(RefCell::new(Box::new(f))),
        _look: std::marker::PhantomData,
    });
    r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
}

#[test]
fn records_clip_lifecycle_and_refusal_codes() {
    // 64 live clips succeed; 65th refuses E0218.
    expect_refusal("exceeded the clip rectangle limit", || {
        run_clip_sync(true, |_, out| {
            for i in 0..MAX_CLIPS {
                let id = out.alloc_clip([i as f32, 0.0, 10.0, 10.0]);
                assert_eq!(id.slot(), (i + 1) as u16);
            }
            let _ = out.alloc_clip([0.0, 0.0, 10.0, 10.0]);
        });
    });

    // Non-finite and negative extents refuse E0219.
    expect_refusal("invalid, stale, foreign, or still-referenced clip", || {
        run_clip_sync(true, |_, out| {
            let _ = out.alloc_clip([f32::NAN, 0.0, 10.0, 10.0]);
        });
    });
    expect_refusal("invalid, stale, foreign, or still-referenced clip", || {
        run_clip_sync(true, |_, out| {
            let _ = out.alloc_clip([0.0, 0.0, -1.0, 10.0]);
        });
    });

    // Free + reallocate bumps generation; stale ClipId in set/update/free refuses E0219.
    expect_refusal("invalid, stale, foreign, or still-referenced clip", || {
        run_clip_sync(true, |owner, out| {
            let old = out.alloc_clip([0.0, 0.0, 10.0, 10.0]);
            out.free_clip(old);
            let fresh = out.alloc_clip([1.0, 1.0, 10.0, 10.0]);
            assert_eq!(old.slot(), fresh.slot());
            assert_ne!(old, fresh);
            out.set(owner, 0, Draw::new(1).clip_id(old));
        });
    });
    expect_refusal("invalid, stale, foreign, or still-referenced clip", || {
        run_clip_sync(true, |_, out| {
            let old = out.alloc_clip([0.0, 0.0, 10.0, 10.0]);
            out.free_clip(old);
            out.free_clip(old); // double-free
        });
    });

    // Freeing a clip still referenced by a live record refuses E0219; removing record allows free.
    expect_refusal("invalid, stale, foreign, or still-referenced clip", || {
        run_clip_sync(true, |owner, out| {
            let id = out.alloc_clip([0.0, 0.0, 10.0, 10.0]);
            out.set(owner, 0, Draw::new(1).clip_id(id));
            out.free_clip(id);
        });
    });
    run_clip_sync(true, |owner, out| {
        let id = out.alloc_clip([0.0, 0.0, 10.0, 10.0]);
        out.set(owner, 0, Draw::new(1).clip_id(id));
        out.remove(owner, 0);
        out.free_clip(id);
    });

    // Raw non-zero Draw::clip(1) without ClipId when clipping installed refuses E0219.
    expect_refusal("invalid, stale, foreign, or still-referenced clip", || {
        run_clip_sync(true, |owner, out| {
            out.set(owner, 0, Draw::new(1).clip(1));
        });
    });

    // Non-clipping producer preserves E0235 for non-zero clip, and E0236 for u64::MAX sort key.
    expect_refusal("there is no clip table yet", || {
        run_clip_sync(false, |owner, out| {
            out.set(owner, 0, Draw::new(1).clip(1));
        });
    });
    expect_refusal("sort key `u64::MAX`", || {
        run_clip_sync(true, |owner, out| {
            out.set(owner, 0, Draw::new(u64::MAX));
        });
    });

    // Foreign-renderer ClipId refuses E0219.
    let stolen: Rc<RefCell<Option<ClipId>>> = Rc::new(RefCell::new(None));
    let stolen_w = stolen.clone();
    run_clip_sync(true, move |_, out| {
        *stolen_w.borrow_mut() = Some(out.alloc_clip([0.0, 0.0, 10.0, 10.0]));
    });
    let foreign = stolen.borrow().unwrap();
    expect_refusal(
        "invalid, stale, foreign, or still-referenced clip",
        move || {
            run_clip_sync(true, move |owner, out| {
                out.set(owner, 0, Draw::new(1).clip_id(foreign));
            });
        },
    );

    // Foreign-producer ClipId inside the SAME renderer refuses E0219.
    expect_refusal("invalid, stale, foreign, or still-referenced clip", || {
        let mut sim = Sim::new::<ClipTestGame>((), 0, Identity::default()).unwrap();
        let mut v = view(64, 64, 1.0);
        let shared_id: Rc<RefCell<Option<ClipId>>> = Rc::new(RefCell::new(None));
        let producer_a = shared_id.clone();
        let producer_b = shared_id.clone();
        let mut r = Renderer::new(Capabilities::default(), 1, 91);
        r.add(ClipHarness::<DummyLook> {
            name: "clip_a",
            enable_clipping: true,
            on_sync: Rc::new(RefCell::new(Box::new(move |_, out| {
                *producer_a.borrow_mut() = Some(out.alloc_clip([0.0, 0.0, 10.0, 10.0]));
            }))),
            _look: std::marker::PhantomData,
        });
        r.add(ClipHarness::<DummyLookB> {
            name: "clip_b",
            enable_clipping: true,
            on_sync: Rc::new(RefCell::new(Box::new(move |owner, out| {
                if let Some(id) = *producer_b.borrow() {
                    out.set(owner, 0, Draw::new(1).clip_id(id));
                }
            }))),
            _look: std::marker::PhantomData,
        });
        r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
    });

    // forget_view releases view-scoped record refcounts so free_clip succeeds afterwards.
    let held_id: Rc<RefCell<Option<ClipId>>> = Rc::new(RefCell::new(None));
    let phase = Rc::new(RefCell::new(0u8));
    let held_c = held_id.clone();
    let phase_c = phase.clone();
    let mut sim = Sim::new::<ClipTestGame>((), 0, Identity::default()).unwrap();
    let mut v = view(64, 64, 1.0);
    let mut r = Renderer::new(Capabilities::default(), 1, 95);
    r.add(ClipHarness::<DummyLook> {
        name: "forget_probe",
        enable_clipping: true,
        on_sync: Rc::new(RefCell::new(Box::new(move |owner, out| {
            let p = *phase_c.borrow();
            if p == 0 {
                let id = out.alloc_clip([0.0, 0.0, 10.0, 10.0]);
                out.set(owner, 0, Draw::new(1).clip_id(id));
                *held_c.borrow_mut() = Some(id);
            } else if p == 1 {
                let id = held_c.borrow_mut().take().unwrap();
                out.free_clip(id);
            }
        }))),
        _look: std::marker::PhantomData,
    });
    r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
    r.forget(ViewId(0));
    *phase.borrow_mut() = 1;
    let mut v2 = View::new(
        ViewId(1),
        Size {
            width: 64.0,
            height: 64.0,
        },
        1.0,
    );
    r.advance(&mut sim, &mut [&mut v2], 1, &Settings::default());
}

struct OmitHudSchedule;
impl Producer for OmitHudSchedule {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("omit_hud_schedule");
        r.shader(DUMMY_WGSL);
        r.pipeline(Pipeline::new(Role::Color, "dummy_vs", &[]).fragment("dummy_fs"));
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
    fn schedule(
        &mut self,
        _: ViewId,
        _: [u32; 2],
        _: bool,
        _: bool,
        _: bool,
    ) -> Option<Vec<ScheduledPass>> {
        Some(vec![ScheduledPass::color()])
    }
}

#[test]
fn missing_hud_pass_fails_closed_with_e0379() {
    // 1. Renderer::new (single pass, no Post) + Sprites::screen_hud() -> E0379.
    expect_refusal("has no `post.hud` pass", || {
        let mut sim = Sim::new::<ClipTestGame>((), 0, Identity::default()).unwrap();
        let mut v = view(64, 64, 1.0);
        let mut r = Renderer::new(Capabilities::default(), 1, 96);
        r.add(Sprites::screen_hud());
        r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
        let _ = r.frame(&sim, &v, 1.0, target(0, 1));
    });

    // 2. Custom schedule omitting "post.hud" + Sprites::screen_hud() -> E0379.
    expect_refusal("has no `post.hud` pass", || {
        let mut sim = Sim::new::<ClipTestGame>((), 0, Identity::default()).unwrap();
        let mut v = view(64, 64, 1.0);
        let mut r = Renderer::new(Capabilities::default(), 1, 97);
        r.add(OmitHudSchedule);
        r.add(Sprites::screen_hud());
        r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
        let _ = r.frame_scheduled(&sim, &v, 1.0, target(0, 1), &[ScheduledPass::color()]);
    });
}

#[test]
fn const_fn_number_bitmaps_hold_all_14_glyphs() {
    for ch in [
        '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '-', ':', '.', '%',
    ] {
        let rows = glyph_bitmap(ch).expect("number glyph must exist");
        assert!(rows.iter().any(|&r| r != 0), "glyph {ch:?} is blank");
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct BadHudArgs {
    case: u8,
}

mod bad_hud_list {
    use super::*;
    components! {
        resources: [BadHudArgs],
    }
}

struct BadHudGame;
impl Game for BadHudGame {
    type Args = BadHudArgs;
    fn registration() -> Registration {
        Registration::new()
            .list(bad_hud_list::list())
            .list(hud_list())
            .list(exact_game_render_core::list())
    }
    fn setup(w: &mut World, args: &BadHudArgs) {
        w.insert_resource(*args);
    }
    fn tick(_: &mut World, _: &Input, _: &BadHudArgs) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(w: &Read, v: &mut ViewTick) {
        let case = w.resource::<BadHudArgs>().case;
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(2.0)));
        match case {
            0 => {
                v.instance("r").look(HudRect::new(
                    Vec2::new(f32::NAN, 0.0),
                    Vec2::splat(10.0),
                    RED,
                ));
            }
            1 => {
                v.instance("s").look(HudSprite::cell(
                    0,
                    Vec2::ZERO,
                    Vec2::new(f32::INFINITY, 10.0),
                ));
            }
            2 => {
                v.instance("t")
                    .look(HudText::new("HI", Vec2::ZERO, 0.0, WHITE));
            }
            3 => {
                v.instance("n")
                    .look(HudNumber::new(42, Vec2::ZERO, f32::NAN, WHITE));
            }
            4 => {
                v.instance("r")
                    .look(HudRect::new(Vec2::ZERO, Vec2::splat(10.0), RED).clip([
                        0.0,
                        0.0,
                        f32::NAN,
                        10.0,
                    ]));
            }
            _ => {}
        }
    }
}

#[test]
fn screen_hud_forget_view_handles_clipped_views_without_panic_and_reuses_payloads() {
    use exact_gpu_device::Command;

    // 1. Clipped view forget must not panic with E0219 and must free clip slots for reuse.
    let cfg = HudScene {
        clip_mode: 1,
        ..HudScene::default()
    };
    let mut sim = Sim::new::<LitHudGame>(cfg, 1, Identity::default()).unwrap();
    let mut r = build_lit_renderer(
        Capabilities::default(),
        1,
        200,
        false,
        false,
        SampleCount::One,
    );
    // Attach + forget 80 clipped views (> MAX_CLIPS = 64) to prove clips are actually freed.
    for i in 0..80u32 {
        let mut v = View::new(
            ViewId(i),
            Size {
                width: 120.0,
                height: 100.0,
            },
            1.0,
        )
        .lit();
        r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
        r.forget(ViewId(i));
    }

    // 2. Unclipped view attach + forget cycles must free payloads instead of growing the GPU buffer.
    let cfg_unclipped = HudScene {
        clip_mode: 0,
        ..HudScene::default()
    };
    let mut sim_u = Sim::new::<LitHudGame>(cfg_unclipped, 2, Identity::default()).unwrap();
    let mut r_u = build_lit_renderer(
        Capabilities::default(),
        1,
        201,
        false,
        false,
        SampleCount::One,
    );
    for i in 0..200u32 {
        let mut v = View::new(
            ViewId(i),
            Size {
                width: 120.0,
                height: 100.0,
            },
            1.0,
        )
        .lit();
        r_u.advance(&mut sim_u, &mut [&mut v], 1, &Settings::default());
        r_u.forget(ViewId(i));
    }
    let mut final_v = View::new(
        ViewId(999),
        Size {
            width: 120.0,
            height: 100.0,
        },
        1.0,
    )
    .lit();
    r_u.advance(&mut sim_u, &mut [&mut final_v], 1, &Settings::default());
    let frame = r_u.frame(&sim_u, &final_v, 1.0, target(0, 1));
    let mut hud_payload_sizes = Vec::new();
    for cmd in &frame.commands {
        if let Command::CreateBuffer(_, desc) = cmd {
            if desc.size > 0 && desc.size % 48 == 0 {
                hud_payload_sizes.push(desc.size);
            }
        }
    }
    let max_hud_payload = hud_payload_sizes.into_iter().max().unwrap_or(0);
    // 200 leaked cycles (6 payloads * 48 B each = 57,600 B, rounded up to 2048 * 48 = 98,304 B).
    // Freeing on forget_view keeps the ScreenHud payload buffer at initial 64-slot capacity (3072 B).
    assert!(
        max_hud_payload <= 3072,
        "ScreenHud payload buffer leaked across forget_view cycles: max 48B-aligned CreateBuffer = {max_hud_payload} B"
    );
}

#[test]
fn screen_hud_refuses_non_finite_or_non_positive_look_fields() {
    for (case, needle) in [
        (0u8, "HudRect requires finite"),
        (1, "HudSprite requires finite"),
        (2, "must be positive and finite"),
        (3, "must be positive"),
        (4, "HUD clip rectangle requires finite"),
    ] {
        expect_refusal(needle, || {
            let mut sim =
                Sim::new::<BadHudGame>(BadHudArgs { case }, 1, Identity::default()).unwrap();
            let mut v = view(64, 64, 1.0);
            let mut r = Renderer::for_post(Capabilities::default(), 1, 210 + case as u64);
            r.add(Post::builtins().registered::<false, false>());
            r.add(Sprites::screen_hud().atlas(hud_atlas()));
            r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
        });
    }
}
