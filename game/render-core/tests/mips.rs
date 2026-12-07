use exact_game_render_core::*;
use exact_gpu_device::{AddressMode, Capabilities, Command, Filter, Format};

struct Pool {
    pixels: [Vec<u8>; 2],
}
impl Producer for Pool {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("mip-pool");
        r.shader("@vertex fn v(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{return vec4f(f32(i),0,0,1);}@fragment fn f()->@location(0) vec4f{return vec4f(1);}");
        r.pipeline(Pipeline::new(Role::Color, "v", &[]).fragment("f"));
        r.mip_array(0, "model-pool", [4, 4], 2, Format::Rgba8UnormSrgb, 3);
        r.sampler_address(1, Filter::Linear, AddressMode::Repeat, Filter::Linear);
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
    fn layer(&mut self, _: u32, layer: u32) -> &mut [u8] {
        &mut self.pixels[layer as usize]
    }
}

#[test]
fn a_mip_write_and_rebuild_keep_the_level_layer_colour_space_and_sampler() {
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(Pool {
        pixels: [vec![0; 84], vec![0; 84]],
    });
    let colour = [32, 64, 128, 255].repeat(4);
    renderer.write_layer_mip("model-pool", 1, 1, [0, 0, 2, 2], &colour);
    let frame = renderer.upload();
    assert!(frame.commands.iter().any(|c| matches!(c, Command::CreateMipTexture(_, d, 3) if d.format == Format::Rgba8UnormSrgb && d.layers == 2)));
    assert!(frame.commands.iter().any(|c| matches!(c, Command::CreateSampler(_, d) if d.address == AddressMode::Repeat && d.mipmap == Filter::Linear)));
    assert!(has_colour(&frame, &colour));
    assert!(renderer.upload().commands.is_empty());
    renderer.rebuild(2);
    let replay = renderer.upload();
    assert!(has_colour(&replay, &colour));
    let written: u32 = replay
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::WriteTexture(_, _, b, _, _) | Command::WriteTextureMip(_, _, b, _, _, _) => {
                Some(b.length)
            }
            _ => None,
        })
        .sum();
    assert_eq!(written, 168);
}

fn has_colour(frame: &exact_gpu_device::Frame, colour: &[u8]) -> bool {
    frame.commands.iter().any(|c| match c {
        Command::WriteTextureMip(_, r, b, _, 1, 1) if r.width == 2 && r.height == 2 => {
            &frame.bytes[b.offset as usize..(b.offset + b.length) as usize] == colour
        }
        _ => false,
    })
}

#[test]
fn sampler_anisotropic_emits_and_replays_anisotropy_and_panics_on_invalid() {
    struct AnisoProducer {
        filter: Filter,
        mipmap: Filter,
        anisotropy: u8,
        pixels: Vec<u8>,
    }
    impl Producer for AnisoProducer {
        fn register(&mut self, r: &mut Registrar<'_>) {
            r.name("aniso-test");
            r.shader("@vertex fn v(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{return vec4f(f32(i),0,0,1);}@fragment fn f()->@location(0) vec4f{return vec4f(1);}");
            r.pipeline(Pipeline::new(Role::Color, "v", &[]).fragment("f"));
            r.mip_array(2, "aniso-pool", [2, 2], 1, Format::Rgba8UnormSrgb, 1);
            r.sampler_anisotropic(
                1,
                self.filter,
                AddressMode::Repeat,
                self.mipmap,
                self.anisotropy,
            );
        }
        fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
        fn draw(&self, _: Role, _: &mut Pass<'_>) {}
        fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
        fn layer(&mut self, _: u32, _: u32) -> &mut [u8] {
            &mut self.pixels
        }
    }

    // anisotropy == 1 emits plain CreateSampler (even with Nearest).
    let mut r1 = Renderer::new(Capabilities::default(), 1, 1);
    r1.add(AnisoProducer {
        filter: Filter::Nearest,
        mipmap: Filter::Nearest,
        anisotropy: 1,
        pixels: vec![0; 16],
    });
    r1.write_layer_mip("aniso-pool", 0, 0, [0, 0, 2, 2], &[255; 16]);
    let f1 = r1.upload();
    assert!(f1
        .commands
        .iter()
        .any(|c| matches!(c, Command::CreateSampler(_, d) if d.address == AddressMode::Repeat)));
    assert!(!f1
        .commands
        .iter()
        .any(|c| matches!(c, Command::CreateAnisotropicSampler(..))));

    // anisotropy == 8 emits CreateAnisotropicSampler and survives rebuild().
    let mut r8 = Renderer::new(Capabilities::default(), 1, 1);
    r8.add(AnisoProducer {
        filter: Filter::Linear,
        mipmap: Filter::Linear,
        anisotropy: 8,
        pixels: vec![0; 16],
    });
    r8.write_layer_mip("aniso-pool", 0, 0, [0, 0, 2, 2], &[255; 16]);
    let f8 = r8.upload();
    assert!(f8.commands.iter().any(|c| matches!(
        c,
        Command::CreateAnisotropicSampler(_, d, 8) if d.address == AddressMode::Repeat
    )));
    r8.rebuild(2);
    let replay = r8.upload();
    assert!(replay.commands.iter().any(|c| matches!(
        c,
        Command::CreateAnisotropicSampler(_, d, 8) if d.address == AddressMode::Repeat
    )));

    // Seeded invalid registrations panic eagerly.
    for (filter, mipmap, aniso) in [
        (Filter::Linear, Filter::Linear, 0),
        (Filter::Linear, Filter::Linear, 17),
        (Filter::Nearest, Filter::Linear, 4),
        (Filter::Linear, Filter::Nearest, 4),
    ] {
        assert!(
            std::panic::catch_unwind(|| {
                let mut r = Renderer::new(Capabilities::default(), 1, 1);
                r.add(AnisoProducer {
                    filter,
                    mipmap,
                    anisotropy: aniso,
                    pixels: vec![0; 16],
                });
            })
            .is_err(),
            "expected panic for ({filter:?}, {mipmap:?}, {aniso})"
        );
    }
}
