//! The installed shader is compared with the table, through device readback.
mod common;
#[path = "../../fx/tests/corpus/mod.rs"]
mod corpus;
#[path = "particle_density/mod.rs"]
mod density;
#[path = "particle_quad/mod.rs"]
mod quad;
#[path = "particle_regions/mod.rs"]
mod regions;
#[path = "particle_surface/mod.rs"]
mod surface;
use common::*;
use exact_game_2d::Sprites;
use exact_game_core::{math::Pose, *};
use exact_game_fx::{Emit, Id, Named, Particles, Ring, Table, Time};
use exact_game_render_core::*;
use exact_gpu_device::{Command, Frame};

const WIDTH: u32 = 12;
fn compact_surface(frame: &Frame) {
    let mut found = false;
    for command in &frame.commands {
        if let Command::CreateShaderModule(_, bytes, _) = command {
            let text = std::str::from_utf8(
                &frame.bytes[bytes.offset as usize..(bytes.offset + bytes.length) as usize],
            )
            .unwrap();
            if let Some(start) = text.find("fn fx_word") {
                found = true;
                assert!(
                    !text[start..].contains("  "),
                    "surface shader retains whitespace"
                );
            }
        }
    }
    assert!(found, "installed frame has no particle shader");
}
#[test]
fn installed_surface_is_compact() {
    let (_, frame, _) = regions::frames(false).remove(0);
    compact_surface(&frame);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_padded_surface_is_refused() {
    let (_, mut frame, _) = regions::frames(false).remove(0);
    for command in &mut frame.commands {
        if let Command::CreateShaderModule(_, bytes, _) = command {
            let text = std::str::from_utf8(
                &frame.bytes[bytes.offset as usize..(bytes.offset + bytes.length) as usize],
            )
            .unwrap()
            .replace("fn fx_word", "fn fx_word  ");
            *bytes = exact_gpu_device::ByteRange {
                offset: frame.bytes.len() as u32,
                length: text.len() as u32,
            };
            frame.bytes.extend(text.bytes());
        }
    }
    assert!(std::panic::catch_unwind(|| compact_surface(&frame)).is_err());
}
#[derive(Clone, Copy, Data)]
struct Cause;
components! { saved: [Cause], }
struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list()).list(exact_game_fx::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((Cause, Transform(Pose::IDENTITY)));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Cause>(w, |_, _, out| {
            out.look(Emit::burst(Id(0)));
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}
struct Probe {
    source: String,
    effect: [u8; 192],
    look: exact_game_fx::Generation,
    ring: Option<Ring>,
    slots: u32,
    batch: Option<Batch>,
}
impl Producer for Probe {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("particle table readback");
        r.look::<Emit>();
        r.displayed_tick();
        r.payload(48);
        r.shader(self.source.clone());
        let quad = r.geometry(&[VertexFormat::Float32], vec![0; 4], None);
        let plain = r.pipeline(
            Pipeline::new(Role::Color, "dump_vertex", &[VertexFormat::Float32])
                .fragment("dump_fragment"),
        );
        let counted = r.pipeline(
            Pipeline::new(Role::Color, "dump_vertex", &[])
                .fragment("dump_fragment")
                .procedural(),
        );
        self.batch = Some(Batch::new(plain, quad).counted(counted, 6));
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, _) in c.of::<Emit>() {
            let effect = out.payloads(4);
            for (at, bytes) in self.effect.chunks_exact(48).enumerate() {
                out.payload_at(effect, at as u32, bytes);
            }
            let ring = self.ring.as_ref().map(|r| {
                let bytes = r.payload();
                let run = out.payloads(bytes.len() as u32);
                for (at, bytes) in bytes.iter().enumerate() {
                    out.payload_at(run, at as u32, bytes);
                }
                (run.index(), r.capacity() as u32)
            });
            let bytes = self.look.payload(owner, ring).unwrap();
            let generation = out.payloads(2);
            for (at, bytes) in bytes.chunks_exact(48).enumerate() {
                out.payload_at(generation, at as u32, bytes);
            }
            out.set(
                owner,
                0,
                Draw::new(0)
                    .payload(generation)
                    .words([effect.index(), 0])
                    .count(self.slots),
            );
        }
    }
    fn draw(&self, _: Role, p: &mut Pass<'_>) {
        p.draw(self.batch.clone().unwrap());
    }
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

const DUMP: &str = r#"
struct DumpOut {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) a: vec4u,
    @location(1) @interpolate(flat) b: vec4u,
    @location(2) @interpolate(flat) c: vec4u,
}
@vertex fn dump_vertex(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> DumpOut {
    let slot = v / 6u;
    let value = fx_read(exact_record(i), slot, exact_globals.time.xyz);
    let corners = array(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1));
    let corner = corners[v % 6u];
    var out: DumpOut;
    out.position = vec4f(corner.x * 2.0 - 1.0, 1.0 - (f32(slot) + corner.y) * 2.0 / exact_globals.viewport.y, 0.5, 1.0);
    out.a = vec4u(value.alive, value.birth, value.frame, bitcast<u32>(value.size));
    out.b = vec4u(bitcast<u32>(value.position.x), bitcast<u32>(value.position.y), bitcast<u32>(value.position.z), value.colour);
    out.c = vec4u(bitcast<u32>(value.velocity.x), bitcast<u32>(value.velocity.y), bitcast<u32>(value.velocity.z), bitcast<u32>(value.spin));
    return out;
}
@fragment fn dump_fragment(in: DumpOut) -> @location(0) vec4f {
    let column = u32(in.position.x);
    var words = array(in.a, in.b, in.c);
    let word = words[column / 4u][column % 4u];
    return vec4f(f32(word & 255u), f32((word >> 8u) & 255u), f32((word >> 16u) & 255u), f32(word >> 24u)) / 255.0;
}
"#;

fn source(seed: u8) -> String {
    let r = new_renderer(Sprites::without_atlas().particles(&[]), 1);
    let shader = r.shaders().remove(0).text;
    let start = shader.find("struct Payload2d").unwrap();
    let mut shader = shader[start..].to_owned();
    let (from, to) = match seed {
        1 => ("2146121005u", "2146121007u"),
        2 => ("time.x,time.y,time.z", "time.x,0u,time.z"),
        3 => (
            "(draw>>16u)<density",
            "(f32(draw) / 4294967296.0 < f32(density) / 65536.0)",
        ),
        4 => ("if length!=0u", "if false"),
        5 => (
            "let seconds=ticks/f32(fx_word(e,4u));",
            "let seconds = ticks / f32(fx_word(e, 4u)) * fx_float(g, 10u);",
        ),
        6 => ("fx_frame(fx_word(e,28u),fx_word(e,29u),fraction)", "0u"),
        _ => ("", ""),
    };
    if seed != 0 {
        assert!(shader.contains(from), "seed {seed} matched nothing");
        shader = shader.replace(from, to);
    }
    shader.push_str(DUMP);
    shader
}

fn expected(p: Option<exact_game_fx::Particle>) -> [u32; 12] {
    p.map_or([0; 12], |p| {
        [
            1,
            p.generation,
            p.frame,
            p.size.to_bits(),
            p.position.x.to_bits(),
            p.position.y.to_bits(),
            p.position.z.to_bits(),
            u32::from_le_bytes(p.colour),
            p.velocity.x.to_bits(),
            p.velocity.y.to_bits(),
            p.velocity.z.to_bits(),
            p.spin.to_bits(),
        ]
    })
}
fn compare(actual: &[u8], want: &[[u32; 12]], reach: f32) -> Check {
    ensure!(actual.len() == want.len() * 48, "readback length");
    for (slot, (bytes, want)) in actual.chunks_exact(48).zip(want).enumerate() {
        let got: [u32; 12] = std::array::from_fn(|i| {
            u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        });
        ensure!(
            got[0] == want[0],
            "admission at slot {slot}: {} != {}",
            got[0],
            want[0]
        );
        if want[0] == 0 {
            continue;
        }
        ensure!(
            got[1..3] == want[1..3],
            "birth count and frame at slot {slot}"
        );
        for i in [3, 4, 5, 6, 8, 9, 10, 11] {
            let (a, b) = (f32::from_bits(got[i]), f32::from_bits(want[i]));
            let bound = if (4..=6).contains(&i) {
                reach / 1024.0
            } else if i == 3 {
                b.abs() / 256.0
            } else {
                b.abs().max(1.0) / 256.0
            };
            ensure!(
                a.is_finite() && (a - b).abs() <= bound,
                "float field {i} at slot {slot}: {a} != {b}"
            );
        }
        ensure!(
            got[7]
                .to_le_bytes()
                .iter()
                .zip(want[7].to_le_bytes())
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "colour at slot {slot}"
        );
    }
    Ok(())
}

fn law(seed: u8) -> Check {
    let source = source(seed);
    let owner = Owner::Entity(Entity {
        index: 0,
        generation: 0,
    });
    let mut recordings = Vec::<Frame>::new();
    let mut expectations = Vec::new();
    for case in 0..26 {
        let mut device =
            gpu::open("particle table readback").ok_or("no device for shader parity")?;
        let effect = corpus::readback(case < 4);
        let rows = [Named::new("readback", effect.definition())];
        let table = Table::build(&rows, 60, 4).unwrap();
        let e = table.effect(Id(0)).unwrap();
        let mut look = if case < 4 {
            Emit::burst(Id(0))
        } else {
            Emit::stream(Id(0))
        }
        .seed(9871)
        .at(Tick(5));
        let (tick, phase) = match case {
            0 => (5, 0),
            1 => (11, 128),
            2 => (19, 0),
            3 => {
                look = look.phase(128);
                (5, 128)
            }
            4 => {
                look = look.until(Tick(10));
                (9, 192)
            }
            5 => (20, 0),
            6 => (5 + (1u64 << 32), 128),
            7 => (17, 128),
            8 => {
                look = look.density(0.5);
                (12, 0)
            }
            9 => {
                look = look.extent(2.0);
                (11, 0)
            }
            _ => (u64::from(case) - 5, 128),
        };
        if case == 8 {
            let (seed, draw) = (0..100_000)
                .map(|s| (s, exact_game_fx::definition::fx_draw(s, 0, 0, 0)))
                .find(|(_, d)| *d > 0x80000000 && (*d & 65535) > 65520)
                .unwrap();
            look = look.seed(seed).density(((draw >> 16) + 1) as f32 / 65536.0);
        }
        let ring = if case >= 10 {
            let mut ring = table.ring(Id(0)).unwrap();
            for t in 5..=tick {
                let density = 65536 - ((t - 5).min(15) as u32 * 49152 / 15);
                ring.sample(Tick(t), Tick(t), Pose::IDENTITY, density, false);
                look = look.density(density as f32 / 65536.0);
            }
            Some(ring)
        } else if case == 7 {
            let mut ring = table.ring(Id(0)).unwrap();
            for (tick, density) in [(5, 65536), (8, 49152), (11, 32768), (14, 16384)] {
                ring.sample(Tick(tick), Tick(tick), Pose::IDENTITY, density, false);
            }
            look = look.density(0.25);
            Some(ring)
        } else {
            None
        };
        let at = Particles {
            effect: e,
            look: &look.now,
            owner: &owner,
            pose: Pose::IDENTITY,
            ring: ring.as_ref(),
            dimensions: 2,
        };
        let want: Vec<_> = (0..e.slots)
            .map(|slot| {
                expected(
                    at.at(
                        slot,
                        Time {
                            tick: Tick(tick),
                            phase,
                        },
                    )
                    .unwrap(),
                )
            })
            .collect();
        let mut r = new_renderer(
            Probe {
                source: source.clone(),
                effect: e.payload(),
                look: look.now,
                ring,
                slots: e.slots,
                batch: None,
            },
            case as u64 + 2,
        );
        let mut s = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
        let mut v = view(WIDTH, e.slots, 1.0);
        r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
        let mut frame = r.frame(
            &s,
            &v,
            0.0,
            exact_gpu_device::PresentTarget::SharedTexture(exact_gpu_device::Handle::new(case, 1)),
        );
        for c in &frame.commands {
            if let Command::WriteBuffer { bytes, .. } = c {
                if bytes.length == 352 {
                    let start = bytes.offset as usize + 336;
                    for (i, word) in [tick as u32, (tick >> 32) as u32, u32::from(phase), 0]
                        .into_iter()
                        .enumerate()
                    {
                        frame.bytes[start + i * 4..start + i * 4 + 4]
                            .copy_from_slice(&word.to_le_bytes());
                    }
                }
            }
        }
        let target = make_target(case, 1, [WIDTH, e.slots]);
        gpu::submit(&mut device, &target)?;
        frame.commands.pop();
        frame.commands.push(Command::ReadTexture {
            texture: exact_gpu_device::Handle::new(case, 1),
            into: 1,
        });
        let actual = gpu::submit(&mut device, &frame)?.ok_or("no particle readback")?;
        let reach = e.reach(look.now.extent).into_iter().fold(0.0f32, f32::max);
        compare(&actual, &want, reach).map_err(|e| format!("case {case}: {e}"))?;
        expectations.push(format!("{{\"reach\":{reach},\"words\":{want:?}}}"));
        recordings.extend([target, frame]);
    }
    for (target, frame, want, reach) in density::frames(seed) {
        check_producer_frame(&target, &frame, &want, reach)?;
        expectations.push(format!("{{\"reach\":{reach},\"words\":{want:?}}}"));
        recordings.extend([target, frame]);
    }
    for (target, frame, bounds) in quad::frames(0) {
        let mut device = gpu::open("particle quad corners").ok_or("no device for quad corners")?;
        gpu::submit(&mut device, &target)?;
        let actual = gpu::submit(&mut device, &frame)?.ok_or("no quad readback")?;
        quad::compare(&actual, bounds)?;
        expectations.push(format!("{{\"quad\":{bounds:?}}}"));
        recordings.extend([target, frame]);
    }
    for (target, frame, pixels) in surface::frames(0).into_iter().chain(regions::frames(false)) {
        let mut device = gpu::open("particle surfaces").ok_or("no surface device")?;
        gpu::submit(&mut device, &target)?;
        let actual = gpu::submit(&mut device, &frame)?.ok_or("no surface readback")?;
        surface::compare(&actual, &pixels)?;
        expectations.push(format!("{{\"pixels\":{pixels:?}}}"));
        recordings.extend([target, frame]);
    }
    if seed == 0 {
        if let Ok(dir) = std::env::var("PARTICLE_RECORD") {
            std::fs::create_dir_all(&dir).unwrap();
            let mut bytes = Vec::new();
            for frame in recordings {
                let frame = exact_gpu_device::encode(&frame);
                bytes.extend((frame.len() as u32).to_le_bytes());
                bytes.extend(frame);
            }
            std::fs::write(format!("{dir}/frames.bin"), bytes).unwrap();
            std::fs::write(
                format!("{dir}/expected.json"),
                format!("[{}]", expectations.join(",")),
            )
            .unwrap();
        }
    }
    Ok(())
}
#[test]
fn shader_means_the_table_on_device() {
    law(0).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_shader_constant_is_refused() {
    refused(law(1), "float field");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_tick_low_word_only_is_refused() {
    refused(law(2), "birth count and frame");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_display_density_is_refused() {
    refused(law(4), "admission");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_fractional_density_is_refused() {
    refused(law(3), "admission");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_extent_scales_speed_is_refused() {
    refused(law(5), "float field");
}

fn check_producer_frame(target: &Frame, frame: &Frame, want: &[[u32; 12]], reach: f32) -> Check {
    let mut device =
        gpu::open("producer density history").ok_or("no device for producer history")?;
    gpu::submit(&mut device, target)?;
    let actual = gpu::submit(&mut device, frame)?.ok_or("no producer history readback")?;
    compare(&actual, want, reach)
}
#[cfg(debug_assertions)]
#[test]
fn seeded_producer_density_at_display_time_is_refused() {
    let check = || {
        for (target, frame, want, reach) in density::frames(4) {
            check_producer_frame(&target, &frame, &want, reach)?;
        }
        Ok(())
    };
    refused(check(), "admission");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_picture_frame_zero_is_refused() {
    refused(law(6), "birth count and frame");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_quad_size_is_refused() {
    let check = || {
        for (target, frame, bounds) in quad::frames(1) {
            let mut device = gpu::open("quad size seed").ok_or("no device")?;
            gpu::submit(&mut device, &target)?;
            let bytes = gpu::submit(&mut device, &frame)?.ok_or("no readback")?;
            quad::compare(&bytes, bounds)?;
        }
        Ok(())
    };
    refused(check(), "quad corners");
}

fn surface_law(seed: u8) -> Check {
    for (target, frame, expected) in surface::frames(seed) {
        let mut device = gpu::open("particle surfaces").ok_or("no device")?;
        gpu::submit(&mut device, &target)?;
        let actual = gpu::submit(&mut device, &frame)?.ok_or("no surface readback")?;
        surface::compare(&actual, &expected)?;
    }
    Ok(())
}
#[test]
fn soft_dot_and_animated_atlas_cells_match_their_pixels() {
    surface_law(0).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_soft_dot_without_opaque_center_is_refused() {
    refused(surface_law(1), "particle surface");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_picture_column_zero_is_refused() {
    refused(surface_law(2), "particle surface");
}

fn regions_law(seed: bool) -> Check {
    for (target, frame, expected) in regions::frames(seed) {
        let mut device = gpu::open("particle regions").ok_or("no device")?;
        gpu::submit(&mut device, &target)?;
        let actual = gpu::submit(&mut device, &frame)?.ok_or("no region readback")?;
        surface::compare(&actual, &expected)?;
    }
    Ok(())
}
#[test]
fn kept_atlas_is_sampled_by_particle_and_sprite() {
    regions_law(false).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_lost_kept_atlas_anchor_is_refused() {
    refused(regions_law(true), "particle surface");
}
