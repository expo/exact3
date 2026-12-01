//! The ordinary view/sync callback split at the post-present tick boundary.
use super::*;
use crate::cubes::Spin;
use crate::frame::paired::{self, Driver, Row};
use crate::frame::DrawnCubes;
use exact_game_core::{math::Quat, Transform};

pub fn paired_cell(args: DrawnArgs, probe: bool, lit: bool) -> Result<(), String> {
    let sim = if lit {
        Sim::new::<DrawnCubes<true, true>>(args, SEED, Identity::default())
    } else {
        Sim::new::<DrawnCubes<true>>(args, SEED, Identity::default())
    }
    .map_err(|e| format!("register the cube scene: {e:?}"))?;
    let mut scene = Scene::with_sim(sim, SIDE, SIZE, lit, None)?;
    println!("path {}", if lit { "lit" } else { "unlit" });
    let adapter = scene.device.adapter();
    println!("cell {} {}", args.cubes.n, args.turning.name());
    println!(
        "adapter {:?} {} {} {}",
        adapter.backend, adapter.vendor, adapter.device, adapter.name
    );
    let desc = &scene.target_desc;
    assert_eq!(desc.samples, SampleCount::One);
    println!(
        "target {} {} {:?} 1",
        desc.size.width, desc.size.height, desc.format
    );
    scene.renderer.advance(
        &mut scene.sim,
        &mut [&mut scene.view],
        0,
        &Settings::default(),
    );
    let inputs = probe.then(|| submitted::Inputs::new(lit));
    paired::run(
        &mut Capture { scene, inputs },
        probe,
        args.cubes.n,
        SIZE[0] as usize,
        SIZE[1] as usize,
    )
}

struct Capture {
    scene: Scene,
    inputs: Option<submitted::Inputs>,
}

impl Driver for Capture {
    type Rotation = Quat;
    fn tick(&self) -> u64 {
        self.scene.sim.tick().0
    }
    fn rotations(&self) -> Vec<Quat> {
        self.scene
            .sim
            .world()
            .query::<(&Spin, &Transform)>()
            .iter()
            .map(|(_, (_, t))| t.0.rotation)
            .collect()
    }
    fn picture(&mut self) -> Result<paired::Picture, String> {
        let depth = self.inputs.as_ref().and_then(|i| i.depth);
        Ok(paired::Picture {
            rgba: self.scene.texture_bytes(TARGET)?,
            reversed_depth: depth
                .map(|texture| self.scene.texture_bytes(texture))
                .transpose()?,
        })
    }
    fn frame(&mut self, probe: bool) -> Result<Row, String> {
        let scene = &mut self.scene;
        let settings = Settings::default();
        let renderer = &mut scene.renderer;
        let mut post_present = 0;
        let elapsed = Instant::now();
        let process = crate::frame::clocks::process();
        let start = cpu();
        scene
            .sim
            .advance_views(&mut [&mut scene.view], 1, &settings, &mut |sim, views| {
                post_present = cpu();
                let view = &mut views[0];
                sim.view(view, &settings);
                renderer.sync(sim, &[view]);
            });
        let mut frame = scene
            .renderer
            .frame(&scene.sim, &scene.view, 1.0, scene.target());
        if let Some(inputs) = &mut self.inputs {
            inputs.prepare_coverage(scene.sim.tick().0, &mut frame);
        }
        scene.submitted += 1;
        scene.device.submit(SubmissionId(scene.submitted), &frame);
        let fence = Instant::now();
        let submitted = cpu();
        let process_cpu = crate::frame::clocks::process() - process;
        scene.wait()?;
        let completed = Instant::now();
        let mut row = Row {
            tick_cpu: post_present - start,
            draw_cpu: submitted - post_present,
            wait_ns: (completed - fence).as_nanos(),
            elapsed_ns: (completed - elapsed).as_nanos(),
            process_cpu,
            ..Row::default()
        };
        if probe {
            self.inputs
                .as_mut()
                .unwrap()
                .observe(scene.sim.tick().0, &frame);
            let (camera, _) = scene
                .view
                .camera()
                .ok_or("the frame needs its orbit camera")?;
            row.clip = *exact_game_render_core::ViewMath::of(camera, SIZE).matrix();
            row.draws = draws(&frame);
            row.upload = written(&frame);
            for command in &frame.commands {
                if let Command::DrawIndexed(indices, _, instances) = command {
                    let count = u64::from(instances.end - instances.start);
                    row.visible += count;
                    row.triangles += count * u64::from(indices.end - indices.start) / 3;
                }
            }
            row.retained = row.visible;
        }
        Ok(row)
    }
}
