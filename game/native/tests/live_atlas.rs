//! The live editor's layers on the direct Metal executor, with the previous draws outstanding.
#![cfg(all(target_os = "macos", feature = "wgpu"))]
mod bundle;
#[path = "../examples/atlas/preview.rs"]
mod preview;
#[path = "../examples/atlas/scene.rs"]
mod scene;
use exact_game_core::{Identity, Size};
use exact_game_native::{Options, Start};
use exact_game_render_core::ShaderKeys;
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, PresentTarget, ReplyBody, SubmissionId, SurfaceId,
};
use exact_gpu_manifest::decode_metal_manifest;
use exact_gpu_metal::MetalDevice;
use preview::Preview;
use std::collections::BTreeMap;

fn shaders(name: &str) -> Vec<u8> {
    let options = Options {
        title: "Sprite editor",
        start: Start::<scene::Scene>::new(Identity::default(), ()).producers(scene::producers),
        bindings: None,
        size: [40., 24.],
    };
    bundle::bundle(&options, scene::producers, 1, name)
}

#[test]
#[ignore = "bakes the editor's Metal shaders with Xcode"]
fn bake_live_atlas() {
    bundle::beside_examples("live-atlas", &shaders("live-atlas-bake"));
}

fn capture(frame: &mut Frame, id: u64) {
    let Some(Command::Present {
        target: PresentTarget::Surface { texture, .. },
        ..
    }) = frame.commands.last()
    else {
        panic!("missing final present")
    };
    frame.commands.insert(
        frame.commands.len() - 1,
        Command::ReadTexture {
            texture: *texture,
            into: id,
        },
    );
}

const RED: [u8; 4] = [240, 64, 48, 255];
const PURPLE: [u8; 4] = [160, 64, 232, 255];
const SKY: [u8; 4] = [32, 136, 168, 255];
const GRASS: [u8; 4] = [96, 176, 56, 255];
const BAR: [u8; 4] = [9, 19, 29, 255];
const LIGHT: [u8; 4] = [255, 225, 80, 255];

struct Picture {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}
impl Picture {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        self.bytes[i..i + 4].try_into().unwrap()
    }
    fn check(&self, ink: [u8; 4], cell: u32, scale: u32) {
        let left = (self.width - 16 * scale) / 2;
        let top = (self.height - 8 * scale) / 2;
        assert_eq!(self.at(0, 0), BAR);
        assert_eq!(self.at(left - 1, top), BAR);
        assert_eq!(self.at(left, top), SKY);
        assert_eq!(self.at(left + 16 * scale - 1, top), GRASS);
        assert_eq!(self.at(left + 16 * scale, top), BAR);
        // The pivot places the left of the four-texel strip one texel left of center.
        let actor = left + 7 * scale;
        for x in 0..4 * scale {
            assert_eq!(self.at(actor + x, top + 3 * scale), ink);
            assert_eq!(
                self.at(actor + x, top + 4 * scale) == ink,
                x / scale == 1 + cell
            );
        }
        let count = |color: [u8; 4]| self.bytes.chunks_exact(4).filter(|p| *p == color).count();
        assert_eq!(count(ink), 5 * (scale * scale) as usize);
        assert_eq!(count(LIGHT), (scale * scale) as usize);
        for shadow in [[16, 68, 84, 255], [48, 88, 28, 255]] {
            assert!(count(shadow) > 0, "shadow over both background colors");
        }
    }
}

fn recolored(before: &Picture, after: &Picture, old: [u8; 4], new: [u8; 4]) {
    assert_eq!((before.width, before.height), (after.width, after.height));
    for (a, b) in before
        .bytes
        .chunks_exact(4)
        .zip(after.bytes.chunks_exact(4))
    {
        assert_eq!(
            b,
            if a == old { &new[..] } else { a },
            "edit changed another pixel or lost its frame"
        );
    }
}

#[test]
#[ignore = "bakes shaders and reads back frames from an Apple GPU"]
fn live_edits_keep_the_animation_and_cached_background() {
    let bundle = shaders("live-atlas-check");
    let (keys, manifest) = ShaderKeys::decode(&bundle).unwrap();
    let mut gpu = MetalDevice::new(Capabilities::BASE_INSTANCE).unwrap();
    gpu.register_shaders(decode_metal_manifest(manifest).unwrap())
        .unwrap();
    gpu.attach_surface(SurfaceId(0));
    let mut preview = Preview::new(
        Size {
            width: 40.,
            height: 24.,
        },
        1.,
        gpu.generation(),
        keys,
    )
    .unwrap();
    #[cfg(debug_assertions)]
    let mut texture_bytes = 0;
    for step in 0..12 {
        let edit = step == 2 || step >= 5;
        if step == 4 {
            preview.resize(
                Size {
                    width: 42.,
                    height: 26.,
                },
                2.,
            );
        }
        if edit {
            preview.edit();
        }
        let mut frame = preview.frame(u64::from(!edit)).unwrap();
        if step > 0 {
            let mut layers = vec![];
            let mut creates = 0;
            for command in &frame.commands {
                match command {
                    Command::CreateTexture(..) => creates += 1,
                    Command::WriteTexture(_, _, _, _, layer) => layers.push(*layer),
                    _ => {}
                }
            }
            assert_eq!(
                layers,
                if edit { &[1][..] } else { &[][..] },
                "cached background uploaded at frame {step}"
            );
            if step != 4 {
                assert_eq!(creates, 0, "texture allocated at frame {step}");
            }
        }
        capture(&mut frame, step);
        gpu.submit(SubmissionId(step + 1), &frame);
        #[cfg(debug_assertions)]
        {
            let textures = gpu.memory().textures;
            assert!(textures > 0);
            if step != 0 && step != 4 {
                assert_eq!(
                    textures, texture_bytes,
                    "live texture storage changed at frame {step}"
                );
            }
            texture_bytes = textures;
        }
    }
    let mut pictures = BTreeMap::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while pictures.len() != 12 {
        for reply in gpu.poll() {
            match reply.body {
                ReplyBody::Readback {
                    id,
                    width,
                    height,
                    bytes,
                    ..
                } => {
                    assert_eq!(reply.submission, SubmissionId(id + 1));
                    assert!(pictures
                        .insert(
                            id,
                            Picture {
                                width,
                                height,
                                bytes
                            }
                        )
                        .is_none());
                }
                ReplyBody::Fault { .. } | ReplyBody::Refused(_) | ReplyBody::DeviceLost { .. } => {
                    panic!("Metal refused {reply:?}")
                }
                _ => {}
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "received {} of 12 readbacks",
            pictures.len()
        );
        std::thread::yield_now();
    }
    #[cfg(debug_assertions)]
    assert_eq!(
        gpu.memory().retired,
        0,
        "resized target survived the last completed draw"
    );
    pictures[&0].check(RED, 0, 2);
    pictures[&1].check(RED, 1, 2);
    pictures[&2].check(PURPLE, 1, 2);
    recolored(&pictures[&1], &pictures[&2], RED, PURPLE);
    pictures[&3].check(PURPLE, 1, 2);
    assert_ne!(
        pictures[&2].bytes, pictures[&3].bytes,
        "light did not advance with the simulation"
    );
    assert_eq!((pictures[&4].width, pictures[&4].height), (84, 52));
    for i in 4..12 {
        let (old, new) = if i % 2 == 0 {
            (RED, PURPLE)
        } else {
            (PURPLE, RED)
        };
        pictures[&i].check(new, 0, 5);
        if i > 4 {
            recolored(&pictures[&(i - 1)], &pictures[&i], old, new);
        }
    }
}
