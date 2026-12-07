//! Materialize descriptors through the renderer's first frame with no device.
use exact_game_core::{
    Game, Identity, Input, Registration, Settings, Sim, Size, View, ViewId, World,
};
use exact_game_render_core::{PassTarget, Renderer, ScheduledPass};
use exact_gpu_device::{Frame, Handle, PresentTarget, SurfaceId};

struct Empty;

impl Game for Empty {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn view(_: &exact_game_core::Read, v: &mut exact_game_core::ViewTick) {
        v.camera(exact_game_core::Camera::new(
            exact_game_core::math::Pose::IDENTITY,
            exact_game_core::Lens::orthographic(4.),
        ));
    }
}

pub fn capture(renderer: &mut Renderer, linear_clear: bool) -> Frame {
    renderer.materialize_pipelines();
    let mut world = Sim::new::<Empty>((), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 8.,
            height: 8.,
        },
        1.,
    );
    renderer.advance(&mut world, &mut [&mut view], 0, &Settings::default());
    let target = PresentTarget::Surface {
        surface: SurfaceId(0),
        texture: Handle::new(0, 1),
    };
    let pass = ScheduledPass::color();
    let passes = if linear_clear {
        vec![
            pass.named("post.scene")
                .target(PassTarget::Linear("post.scene", [8; 2])),
            pass,
        ]
    } else {
        vec![pass]
    };
    renderer.frame_scheduled(&world, &view, 1., target, &passes)
}

/// Writes the frame, the format its mount states for its target, and the name of each
/// module it creates, in order: the producers' and, when a pixel view is attached, the
/// renderer's pixel clear for each kind of target the frame clears (encoded, and linear
/// when the frame has a linear pass).
///
/// Beside them, each module's selection, in the same order, as a record of lengths
/// (`selections`). A renderer whose producers attach pixel views and whose frame
/// clears none has the pixel clear's modules captured beside it (`<case>.clear`),
/// which its game's bundle needs. With `EXACT_SHADER_KEYS` naming a table from
/// selection to key, it installs the table instead and writes the frame the keyed
/// session makes, or the refusal of the install.
pub fn record(out: &std::path::Path, case: &str, r: &mut Renderer, linear: bool, pixel: bool) {
    let mut names = r.shaders().into_iter().map(|s| s.name).collect::<Vec<_>>();
    let mut recorded = r
        .selections()
        .into_iter()
        .map(|s| s.map(|s| (s.name, s.words)))
        .collect::<Vec<_>>();
    let clear = || Some((exact_game_render_core::PIXEL_CLEAR.to_string(), Vec::new()));
    if pixel {
        names.push("pixel-clear");
        recorded.push(clear());
        if linear {
            names.push("pixel-clear");
            recorded.push(clear());
        }
    }
    if let Some(table) = std::env::var_os("EXACT_SHADER_KEYS") {
        // `EXACT_KEYED_GAME` names the game whose own table is installed: a case
        // that does not register its producers writes nothing, and one that does
        // writes beside its name the game's.
        let case = match std::env::var("EXACT_KEYED_GAME") {
            Ok(game) => {
                let games = std::fs::read_to_string(out.join(format!("{case}.games")));
                if !games.unwrap_or_default().lines().any(|g| g == game) {
                    return;
                }
                format!("{case}.{game}")
            }
            Err(_) => case.to_string(),
        };
        let bytes = std::fs::read(table).unwrap();
        let (keys, rest) = exact_game_render_core::ShaderKeys::decode(&bytes).unwrap();
        assert!(rest.is_empty(), "the census's table is a table alone");
        if let Err(refusal) = r.install_shader_keys(keys) {
            std::fs::write(out.join(format!("{case}.refused")), refusal).unwrap();
            return;
        }
        let frame = capture(r, linear);
        let bytes = exact_gpu_device::encode(&frame);
        std::fs::write(out.join(format!("{case}.keyed")), bytes).unwrap();
        return;
    }
    let write = |extension: &str, bytes: &[u8]| {
        std::fs::write(out.join(format!("{case}.{extension}")), bytes).unwrap()
    };
    write("selections", &selections(&recorded));
    if r.requires_pixel_clear() && !pixel {
        let (frame, names) = pixel_clear();
        write("clear", &exact_gpu_device::encode(&frame));
        write("clear.names", names.join("\n").as_bytes());
    }
    let frame = creations(capture(r, linear));
    // The format the mount states for the frame's target (LLP 1187.000 A13).
    write(
        "mount",
        format!("{:?}", exact_game_render_core::TARGET_FORMAT).as_bytes(),
    );
    write("names", names.join("\n").as_bytes());
    write("frame", &exact_gpu_device::encode(&frame));
}

/// The creation commands of a frame, and the bytes they read.
fn creations(mut frame: Frame) -> Frame {
    let mut arena = Vec::new();
    let mut copy = |range: &mut exact_gpu_device::ByteRange| {
        let data = &frame.bytes[range.offset as usize..][..range.length as usize];
        range.offset = u32::try_from(arena.len()).unwrap();
        arena.extend_from_slice(data);
    };
    use exact_gpu_device::Command::*;
    frame.commands.retain_mut(|c| {
        match c {
            CreateShaderModule(_, code, _) => copy(code),
            CreateRenderPipeline(_, desc) => {
                copy(&mut desc.vertex_entry);
                if let Some(r) = &mut desc.fragment_entry {
                    copy(r);
                }
            }
            CreatePipelineLayout(..) | CreateBindGroupLayout(..) => (),
            _ => return false,
        }
        true
    });
    frame.bytes = arena;
    frame
}

/// The pixel clear's modules and pipelines, for both kinds of target, as a renderer
/// that attaches a pixel view creates them, with each module's name.
fn pixel_clear() -> (Frame, Vec<&'static str>) {
    let pixel = exact_game_2d::PixelArt::new([4; 2]).integer_scale([0; 4]);
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(exact_game_2d::Sprites::without_atlas().pixel_art(pixel.clone()));
    pixel.attach(&mut r, exact_game_core::ViewId(0));
    let mut names = r.shaders().into_iter().map(|s| s.name).collect::<Vec<_>>();
    names.extend(["pixel-clear", "pixel-clear"]);
    (creations(capture(&mut r, true)), names)
}

/// Each module's selection as the census reads it (`tests/corpus/keys.rs`): a
/// little-endian u32 count, then a byte for each, 0 for none and 1 for one, and
/// for one the name's length and bytes, the word count and the words.
fn selections(recorded: &[Option<(String, Vec<u32>)>]) -> Vec<u8> {
    let mut out = (recorded.len() as u32).to_le_bytes().to_vec();
    for s in recorded {
        let Some((name, words)) = s else {
            out.push(0);
            continue;
        };
        out.push(1);
        out.extend((name.len() as u32).to_le_bytes());
        out.extend(name.as_bytes());
        out.extend((words.len() as u32).to_le_bytes());
        words.iter().for_each(|w| out.extend(w.to_le_bytes()));
    }
    out
}
