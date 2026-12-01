//! One opaque primitive batch on the predecessor's ordinary renderer and queue.
use super::*;
use exact_game::{Color, Environment, Material, Quat, ToneMapping};
use paired::{Driver, Row};

#[path = "../src/frame/paired.rs"]
mod paired;

struct Capture {
    scene: Scene<false>,
    fence: wgpu::Texture,
}

pub fn cell(n: u32, mode: &str, verb: &str) -> Result<(), String> {
    let probe = verb == "draw-probe";
    let samples = SceneSamples::One;
    let mut scene = Scene::<false>::new(n, moving(n, mode), samples, SIZE);
    let w = scene.sim.world_mut();
    for (_, (orbit,)) in w.query::<(&mut Orbit,)>().iter() {
        orbit.radius *= paired::ORBIT_SCALE;
        orbit.height *= paired::ORBIT_SCALE;
    }
    for (_, (material,)) in w.query::<(&mut Material,)>().iter() {
        *material = Material::rgb(1.0, 1.0, 1.0).rough(0.6);
    }
    {
        let mut env = w.resource_mut::<Environment>();
        env.background = Some(Color([0.0; 3]));
        env.tone_mapping = ToneMapping::None;
    }
    scene.renderer.count_culled(probe);
    let adapter = scene.gpu.adapter.get_info();
    println!("path primitive-lit");
    println!("cell {n} {mode}");
    println!(
        "adapter {:?} {} {} {}",
        adapter.backend, adapter.vendor, adapter.device, adapter.name
    );
    println!(
        "target {} {} {:?} {}",
        scene.texture.width(),
        scene.texture.height(),
        scene.texture.format(),
        samples.count()
    );
    let fence = scene.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("frame completion"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: scene.texture.format(),
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut capture = Capture { scene, fence };
    if verb == "draw-split" {
        for tick in 1..=400 {
            let (_, split) = capture.draw::<true>(false)?;
            if tick > 100 {
                let [feed, frame, draw] = split;
                println!("split {tick} {feed} {frame} {draw}");
            }
        }
        return Ok(());
    }
    paired::run(&mut capture, probe, n, SIZE.0 as usize, SIZE.1 as usize)
}

impl Driver for Capture {
    type Rotation = Quat;
    fn tick(&self) -> u64 {
        self.scene.sim.world().tick()
    }
    fn rotations(&self) -> Vec<Quat> {
        self.scene
            .sim
            .world()
            .query::<(&Spin, &Transform)>()
            .iter()
            .map(|(_, (_, t))| t.rotation)
            .collect()
    }
    fn picture(&mut self) -> Result<paired::Picture, String> {
        Ok(paired::Picture {
            rgba: fixture::read(&self.scene.gpu, &self.scene.texture)?.data,
            reversed_depth: None,
        })
    }
    fn frame(&mut self, probe: bool) -> Result<Row, String> {
        self.draw::<false>(probe).map(|(row, _)| row)
    }
}

impl Capture {
    fn draw<const SPLIT: bool>(&mut self, probe: bool) -> Result<(Row, [u64; 3]), String> {
        let s = &mut self.scene;
        let diagnostic_clock = || if SPLIT { cpu() } else { 0 };
        let mut feed_cpu = 0;
        s.now += TICK;
        let mut post_present = 0;
        let elapsed = Instant::now();
        let process = clocks::process();
        let start = cpu();
        let ran = s.sim.advance_with(s.now, Clock::Live, |w, _| {
            post_present = cpu();
            let feed_start = diagnostic_clock();
            s.feed
                .feed(w, &mut s.renderer)
                .expect("feed the cube scene");
            feed_cpu = diagnostic_clock() - feed_start;
        });
        let aspect = s.size.0 as f32 / s.size.1 as f32;
        let frame_start = diagnostic_clock();
        let input = s.feed.frame(s.sim.world(), 1.0, aspect);
        let draw_start = diagnostic_clock();
        let stats = s.renderer.draw(&s.view, s.size, &input);
        let fence = Instant::now();
        let submitted = cpu();
        let process_cpu = clocks::process() - process;
        fixture::read(&s.gpu, &self.fence)?;
        let completed = Instant::now();
        let mut row = Row {
            tick_cpu: post_present - start,
            draw_cpu: submitted - post_present,
            wait_ns: (completed - fence).as_nanos(),
            elapsed_ns: (completed - elapsed).as_nanos(),
            process_cpu,
            ..Row::default()
        };
        assert_eq!(ran, 1);
        if probe {
            row.clip = (input.proj * input.view).to_cols_array();
            let counts = s
                .renderer
                .culled()
                .ok_or("need the completed indirect camera count")?;
            assert_eq!(counts[1..], [0; 3], "a cube must cast no shadow");
            assert_eq!(
                stats.direct_frames,
                s.sim.world().tick(),
                "use the single-sample direct colour pass"
            );
            row.visible = counts[0];
            row.retained = stats.instances;
            row.triangles = s
                .renderer
                .culled_triangles()
                .ok_or("need the camera triangle count")?;
            row.draws = stats.draws.into();
            row.upload = s.pages_written();
            if paired::snapshot(s.sim.world().tick()) {
                evidence(s)?;
            }
        }
        Ok((
            row,
            [
                feed_cpu,
                draw_start - frame_start,
                if SPLIT { submitted - draw_start } else { 0 },
            ],
        ))
    }
}

fn evidence(s: &Scene<false>) -> Result<(), String> {
    let tick = s.sim.world().tick();
    let mut data = Vec::new();
    for (source, offset, size) in s.renderer.camera_buffers() {
        let buffer = s.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("submitted cube inputs"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = s.gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(source, offset, &buffer, 0, size);
        s.gpu.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (send, receive) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        s.gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| e.to_string())?;
        receive
            .recv()
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        data.push(
            slice
                .get_mapped_range()
                .map_err(|e| e.to_string())?
                .to_vec(),
        );
    }
    let [slots, poses, materials, indices, vertices] = data.as_slice() else {
        unreachable!()
    };
    let float = |data: &[u8], i| f32::from_bits(paired::word(data, i));
    for i in 0..slots.len() / 4 {
        let slot = paired::word(slots, i);
        let p = std::array::from_fn(|k| {
            let v = float(poses, slot as usize * 10 + k);
            if k >= 7 {
                v.abs() * float(materials, slot as usize * 12 + 9 + k - 7)
            } else {
                v
            }
        });
        paired::pose(tick, slot, p);
    }
    for triangle in indices.chunks_exact(12) {
        paired::triangle(
            tick,
            std::array::from_fn(|k| {
                let base =
                    paired::word(triangle, k) as usize * size_of::<exact_game_render::Vertex>() / 4;
                std::array::from_fn(|axis| float(vertices, base + axis))
            }),
        );
    }
    Ok(())
}
