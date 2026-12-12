//! Synthetic records exercise view buffers, stage budgets, pose pairs and motion.
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_render_core::*;
use exact_gpu_device::{Capabilities, Command, Frame, Handle, PresentTarget, Stages};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, PartialEq)]
struct Lamp;
#[derive(Clone, Copy, PartialEq, Data)]
struct Step(u32);
components! { looks: [Lamp], resources: [Step] }
struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_render_core::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Step(0));
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        w.resource_mut::<Step>().0 += 1;
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            out.instance("light").look(Lamp).look(Place(Pose {
                translation: Vec3::new(w.resource::<Step>().0 as f32, 0.0, -2.0),
                rotation: if w.resource::<Step>().0 == 1 {
                    Quat {
                        x: 2.0,
                        ..Quat::default()
                    }
                } else {
                    Quat {
                        w: 3.0,
                        ..Quat::default()
                    }
                },
                ..Pose::IDENTITY
            }));
        });
    }
    fn view(_: &Read, out: &mut ViewTick) {
        out.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}
#[derive(Default)]
struct Reading {
    pair: Option<(Pose, Pose)>,
    moving: bool,
}
struct Probe {
    owner: Option<Owner>,
    reading: Rc<RefCell<Reading>>,
}
impl Producer for Probe {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("frame-probe");
        r.look::<Lamp>();
        r.frame_buffer(5, 16, Stages::Vertex);
        r.frame_buffer(6, 16, Stages::Fragment);
        r.shader("@vertex fn vertex() -> @builtin(position) vec4f { return vec4f(0.0); }");
        r.pipeline(Pipeline::new(Role::DepthOnly, "vertex", &[]));
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, lamp) in changes.of::<Lamp>() {
            if lamp.is_some() {
                self.owner = Some(owner.clone());
                out.set(owner, 0, Draw::new(0).told_pose());
            } else {
                out.remove(owner, 0);
            }
        }
    }
    fn frame(&mut self, at: &FrameAt, out: &mut FrameData<'_>) {
        self.reading.borrow_mut().pair = out.pair(None, self.owner.as_ref().unwrap(), 0);
        out.write(5, 0, &at.view.0.to_le_bytes());
        out.write(6, 0, &at.phase.to_le_bytes());
        if self.reading.borrow().moving {
            out.moving();
        }
    }
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}
fn check(fault: Option<RenderFault>) -> Result<(), &'static str> {
    let mut sim = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
    let mut a = View::new(
        ViewId(1),
        Size {
            width: 32.0,
            height: 32.0,
        },
        1.0,
    );
    let mut b = View::new(
        ViewId(2),
        Size {
            width: 32.0,
            height: 32.0,
        },
        1.0,
    );
    let read = Rc::new(RefCell::new(Reading::default()));
    let mut r = Renderer::new(Capabilities::default(), 1, 1);
    #[cfg(debug_assertions)]
    if let Some(fault) = fault {
        r.inject(fault);
    }
    let _ = fault;
    r.add(Probe {
        owner: None,
        reading: read.clone(),
    });
    r.advance(&mut sim, &mut [&mut a, &mut b], 2, &Settings::default());
    let draw = |r: &mut Renderer, v: &View, phase| {
        r.frame(
            &sim,
            v,
            phase,
            PresentTarget::SharedTexture(Handle::new(v.id().0, 1)),
        )
    };
    let first = draw(&mut r, &a, 0.5);
    let (before, after) = read.borrow().pair.unwrap();
    if (before.translation.x, after.translation.x) != (1.0, 2.0) {
        return Err("pose pair");
    }
    if (before.rotation, after.rotation)
        != (
            Quat {
                x: 1.0,
                ..Quat::default()
            },
            Quat::IDENTITY,
        )
    {
        eprintln!(
            "frame rotations {:?} -> {:?}",
            before.rotation, after.rotation
        );
        return Err("frame endpoint rotations");
    }
    let second = draw(&mut r, &b, 0.5);
    let own = |f: &exact_gpu_device::Frame| {
        f.commands
            .iter()
            .filter_map(|c| match c {
                Command::CreateBindGroup(_, _, bindings) => bindings
                    .iter()
                    .find(|b| b.binding == 5)
                    .map(|b| b.resource.clone()),
                _ => None,
            })
            .next_back()
    };
    if own(&first).is_none() || own(&second).is_none() || own(&first) == own(&second) {
        return Err("view buffers");
    }
    for (binding, stage) in [(5, Stages::Vertex), (6, Stages::Fragment)] {
        if !first.commands.iter().any(|c| matches!(c, Command::CreateBindGroupLayout(_, rows) if rows.iter().any(|r| r.binding == binding && r.visibility == stage))) { return Err("stages"); }
    }
    r.advance(&mut sim, &mut [&mut a, &mut b], 0, &Settings::default());
    // Phase one settles the core poses; the producer can still request frames.
    read.borrow_mut().moving = true;
    r.frame(
        &sim,
        &a,
        1.0,
        PresentTarget::SharedTexture(Handle::new(1, 1)),
    );
    if !r.wants_frame(&sim, &a) {
        return Err("motion");
    }
    read.borrow_mut().moving = false;
    r.frame(
        &sim,
        &a,
        1.0,
        PresentTarget::SharedTexture(Handle::new(1, 1)),
    );
    if r.wants_frame(&sim, &a) {
        return Err("rest");
    }
    Ok(())
}
#[test]
fn synthetic_frame_contract() {
    assert_eq!(check(None), Ok(()));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_frame_contract_is_refused() {
    for (seed, why) in [
        (RenderFault::FramePoseRaw, "frame endpoint rotations"),
        (RenderFault::FrameBufferShared, "view buffers"),
        (RenderFault::FramePoseNowOnly, "pose pair"),
        (RenderFault::FrameMotionIgnored, "motion"),
    ] {
        assert_eq!(check(Some(seed)), Err(why));
    }
}

#[test]
fn declarations_refuse_stage_overflow_and_aliases() {
    struct Bad(u32);
    impl Producer for Bad {
        fn register(&mut self, r: &mut Registrar<'_>) {
            r.name("bad-frame-buffer");
            r.pipeline(Pipeline::new(Role::DepthOnly, "vertex", &[]));
            match self.0 {
                0 => r.frame_buffer(0, 16, Stages::Fragment),
                1 => r.frame_buffer(2, 3, Stages::Fragment),
                2 => {
                    r.frame_buffer(2, 16, Stages::Fragment);
                    r.frame_buffer(2, 16, Stages::Fragment);
                }
                3 => {
                    for b in 1..=4 {
                        r.frame_buffer(b, 16, Stages::Vertex);
                    }
                }
                4 => {
                    for b in 1..=8 {
                        r.frame_buffer(b, 16, Stages::Fragment);
                    }
                }
                _ => {
                    r.frame_buffer(2, 16, Stages::Fragment);
                    r.sampler(2, Filter::Nearest);
                }
            }
        }
        fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
        fn draw(&self, _: Role, _: &mut Pass<'_>) {}
        fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
    }
    for seed in 0..6 {
        let refused = std::panic::catch_unwind(|| {
            Renderer::new(Capabilities::default(), 1, 1).add(Bad(seed));
        });
        assert!(refused.is_err(), "invalid declaration {seed}");
    }
}

/// Each visible object has a quad. The overlay draws all its glyphs in one batch.
#[derive(Default)]
struct Visible {
    batch: Option<Batch>,
    previous: [u32; 2],
}

fn counts([width, height]: [u32; 2]) -> [u32; 2] {
    [width / height, width / 32]
}

impl Producer for Visible {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("visible");
        r.look::<exact_game_2d::Sprite>();
        r.frame_buffer(5, 24, Stages::Fragment);
        r.back_to_front();
        r.pose_order(|key, _| key);
        r.shader(
            "@group(1) @binding(5) var<storage, read> items: array<u32>;
             @vertex fn vertex(@location(0) p: vec2f) -> @builtin(position) vec4f {
                 return vec4f(p, 0.5, 1.0);
             }
             @fragment fn color() -> @location(0) vec4f {
                 return vec4f(0.0, f32(items[1]), 0.0, 1.0);
             }",
        );
        let layout = [VertexFormat::Float32x2];
        let geometry = r.geometry(&layout, crate::common::quad(1.0).repeat(3), None);
        let pipeline = r.pipeline(
            Pipeline::new(Role::Color, "vertex", &layout)
                .fragment("color")
                .back_to_front(),
        );
        self.batch = Some(Batch::new(pipeline, geometry));
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, _) in changes.of::<exact_game_2d::Sprite>() {
            out.set(owner, 0, Draw::new(0).ordered_by_pose(true));
        }
    }

    fn draw(&self, _: Role, pass: &mut Pass<'_>) {
        let [objects, glyphs] = self.previous;
        let batch = self.batch.as_ref().unwrap();
        if pass.view().is_none() {
            for i in 0..objects {
                pass.draw(batch.clone().range(6 * i, 6));
            }
        } else if glyphs != 0 {
            pass.draw(batch.clone().range(0, 6 * glyphs));
        }
    }

    fn frame(&mut self, at: &FrameAt, out: &mut FrameData<'_>) {
        self.previous = counts(at.pixels);
        let items = self.previous.iter().sum::<u32>();
        out.write(5, 4, &at.view.0.to_le_bytes().repeat(items as usize));
    }

    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

fn visible_view(id: u32, width: u32, height: u32) -> View {
    crate::common::view_of(id, width, height).with_anchor(
        "crowd",
        Rect {
            x: 1.,
            ..Rect::default()
        },
    )
}

fn ranges(frame: &Frame) -> Vec<(u32, u32)> {
    frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::Draw(vertices, instances) => {
                assert_eq!(instances.end - instances.start, 1);
                Some((vertices.start, vertices.end))
            }
            _ => None,
        })
        .collect()
}

// Only the per-view buffer is written after a reserved four-byte prefix.
fn uploads(frame: &Frame) -> Vec<u32> {
    let mut items = Vec::new();
    for command in &frame.commands {
        if let Command::WriteBuffer {
            offset: 4, bytes, ..
        } = command
        {
            let start = bytes.offset as usize;
            let data = &frame.bytes[start..start + bytes.length as usize];
            items.extend(
                data.chunks_exact(4)
                    .map(|word| u32::from_le_bytes(word.try_into().unwrap())),
            );
        }
    }
    items
}

fn first_capture(producer: Visible) -> Frame {
    let mut sim = crate::common::stage(1);
    let mut view = visible_view(1, 96, 48);
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(producer);
    crate::common::advance(&mut renderer, &mut sim, &mut [&mut view], 0);
    renderer.frame(&sim, &view, 1., crate::common::target(1, 1))
}

#[test]
fn seeded_planning_from_previous_upload_misses_first_capture() {
    let frame = first_capture(Visible::default());
    assert_eq!(uploads(&frame), [1; 5]);
    assert!(ranges(&frame).is_empty());
}
