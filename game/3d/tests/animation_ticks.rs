use crate::animation_scene;
use exact_game_3d::{Animate, AnimationState, ModelLook};
use exact_game_asset::animation::{write, AnimatedModel, Animation, Motion};
use exact_game_asset::skeleton::{compose, Matrix};
use exact_game_asset::Model;
use exact_game_clips::{Clip, ClipId, FrameClips, Library, Mode, Playback, Playing};
use exact_game_clips_indexed::{sample_nodes, InPlay};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_render_core::Renderer;
use exact_gpu_device::{BindingResource, Buffer, Command, Handle};

#[derive(Clone, Copy, Default, Data)]
struct Args {
    length: u32,
    repeating: bool,
    first: u32,
    stop: u64,
    replace: bool,
}
struct Scene;
impl Game for Scene {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_clips::list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::animation_list())
    }
    fn setup(w: &mut World, a: &Args) {
        w.insert_resource(library(a.length));
        let e = w.spawn(Transform::default());
        let mode = if a.repeating { Mode::Loop } else { Mode::Once };
        let mut p = Playing::new(ClipId::of("turn"), mode);
        p.seek(a.first);
        w.insert(e, p);
    }
    fn tick(w: &mut World, _: &Input, a: &Args) {
        if w.tick().0 == a.stop {
            w.require_mut::<Playing>(entity()).set_rate(0);
        }
        if a.replace && w.tick().0 == 1 {
            let mut playing = Playing::new(ClipId::of("other"), Mode::Once);
            playing.seek(32768);
            playing.set_rate(0);
            w.insert(entity(), playing);
        }
        exact_game_clips::advance_into(w, &mut Vec::new());
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Playing>(w, |_, playing, out| {
            out.look(ModelLook::of(Model(
                if playing.clip() == ClipId::of("other") {
                    2
                } else {
                    1
                },
            )))
            .look(Animate(FrameClips::read(
                &w.resource::<Library>(),
                Playback::Playing(playing),
            )));
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 0.0, 5.0),
                ..Pose::IDENTITY
            },
            Lens::orthographic(3.0),
        ));
    }
}
fn entity() -> Entity {
    Entity {
        index: 0,
        generation: 0,
    }
}
fn library(length: u32) -> Library {
    Library::new(
        ["turn", "other"]
            .map(|name| Clip::build(name, length).finish().unwrap())
            .to_vec(),
        vec![],
    )
    .unwrap()
}
fn record(name: &str, length: u32) -> Vec<u8> {
    let bytes = animation_scene::record();
    let m = AnimatedModel::read(&bytes).unwrap();
    let nodes: Vec<_> = (0..m.node_count()).map(|n| m.node(n).unwrap()).collect();
    let joints: Vec<_> = (0..m.joint_count()).map(|n| m.joint(n).unwrap()).collect();
    let bindings: Vec<_> = (0..m.geometry.counts()[2])
        .map(|n| m.binding(n).unwrap())
        .collect();
    let weights: Vec<_> = (0..m.geometry.counts()[0])
        .filter_map(|n| m.weights(n))
        .collect();
    let clip = m.clip(0).unwrap();
    let curves: Vec<Vec<_>> = (0..m.node_count())
        .flat_map(|node| {
            (0..3).map(move |channel| {
                let curve = clip.curve(node, channel).unwrap();
                (0..curve.len())
                    .map(|k| {
                        let mut key = curve.key(k).unwrap();
                        key.tick *= length;
                        key
                    })
                    .collect()
            })
        })
        .collect();
    let geometry_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    write(
        &bytes[40..40 + geometry_len],
        Motion {
            nodes: &nodes,
            joints: &joints,
            bindings: &bindings,
            weights: &weights,
            clips: &[Animation {
                name,
                length,
                curves: &curves,
            }],
        },
    )
    .unwrap()
}

struct Run {
    sim: Sim,
    view: View,
    renderer: Renderer,
    state: AnimationState,
    record: Vec<u8>,
    buffer: Option<Handle<Buffer>>,
    uploaded: Vec<u8>,
}
impl Run {
    fn new(args: Args) -> Self {
        let bytes = record("turn", args.length);
        let (renderer, state, refused) = animation_scene::renderer_many(
            animation_scene::Args {
                count: 1,
                playing: 1,
                shadows: false,
            },
            if args.replace {
                vec![(1, bytes.clone()), (2, record("other", args.length))]
            } else {
                vec![(1, bytes.clone())]
            },
            true,
            1,
            8,
        );
        assert!(refused.is_none());
        let sim = Sim::new::<Scene>(args, 1, Identity::default()).unwrap();
        let view = View::new(
            ViewId(0),
            Size {
                width: 96.0,
                height: 64.0,
            },
            1.0,
        )
        .lit();
        let mut run = Self {
            sim,
            view,
            renderer,
            state: state.unwrap(),
            record: bytes,
            buffer: None,
            uploaded: vec![],
        };
        run.advance(0);
        run
    }
    fn advance(&mut self, ticks: u64) {
        self.renderer.advance(
            &mut self.sim,
            &mut [&mut self.view],
            ticks,
            &Settings::default(),
        );
    }
    fn playing(&self) -> Playing {
        *self.sim.world().require::<Playing>(entity())
    }
    fn draw(&mut self, phase: f32, clock: Playing, fraction: f32) {
        let frame = animation_scene::frame(
            &self.sim,
            &self.view,
            &mut self.renderer,
            phase,
            self.buffer.is_none(),
        );
        for command in &frame.commands {
            if let Command::CreateBindGroup(_, _, bindings) = command {
                for b in bindings {
                    if let BindingResource::Buffer(handle, _, _) = b.resource {
                        if b.binding == 12 {
                            self.buffer = Some(handle);
                        }
                    }
                }
            }
        }
        for command in &frame.commands {
            if let Command::WriteBuffer {
                buffer,
                offset,
                bytes,
            } = command
            {
                if Some(*buffer) == self.buffer {
                    let start = *offset as usize;
                    let end = start + bytes.length as usize;
                    self.uploaded.resize(self.uploaded.len().max(end), 0);
                    self.uploaded[start..end].copy_from_slice(
                        &frame.bytes[bytes.offset as usize..(bytes.offset + bytes.length) as usize],
                    );
                }
            }
        }
        let model = AnimatedModel::read(&self.record).unwrap();
        let world = self.sim.world();
        let library = world.resource::<Library>();
        let sampled = clock.sample(&library, fraction);
        let entries: Vec<_> = sampled
            .entries_fixed()
            .map(|(_, position, weight)| InPlay {
                clip: model.clip(0).unwrap(),
                position,
                weight,
            })
            .collect();
        let mut poses = vec![Pose::IDENTITY; model.node_count() as usize];
        let mut worlds = vec![Matrix::IDENTITY; poses.len()];
        let mut palette = vec![Matrix::IDENTITY; model.joint_count() as usize];
        sample_nodes(model, &entries, 0, &mut poses).unwrap();
        compose(model, &poses, &mut worlds, &mut palette).unwrap();
        for (i, expected) in palette
            .iter()
            .flat_map(|m| m.0.iter().flatten())
            .enumerate()
        {
            let actual = f32::from_le_bytes(self.uploaded[i * 4..i * 4 + 4].try_into().unwrap());
            assert!(
                (actual - expected).abs() < 1e-5,
                "tick {:?}, phase {phase}, palette {i}: drew {actual}, expected {expected}",
                self.sim.tick()
            );
        }
        let report = self.renderer.report(&self.sim, &self.view, phase);
        assert!(report.rejected.is_empty());
        assert_eq!(report.seen.len(), 1);
        assert_eq!(
            self.state
                .node(None, &Owner::Entity(entity()), (self.sim.tick(), phase), 1),
            Some(worlds[1])
        );
    }
    fn settled(&mut self, phase: f32) {
        let current = self.playing();
        self.draw(phase, current, 0.0);
        assert!(!self.renderer.wants_frame(&self.sim, &self.view));
        #[cfg(debug_assertions)]
        {
            self.state.clear_work();
            self.draw(0.75, current, 0.0);
            assert_eq!(self.state.work(), Default::default());
        }
    }
}
fn once() -> Args {
    Args {
        length: 4,
        repeating: false,
        first: 0,
        stop: u64::MAX,
        replace: false,
    }
}

#[test]
fn a_finished_clip_stays_at_its_endpoint_and_settles() {
    let mut run = Run::new(once());
    for _ in 0..4 {
        let previous = run.playing();
        run.advance(1);
        run.draw(0.5, previous, 0.5);
        run.draw(1.0, run.playing(), 0.0);
    }
    assert!(run.playing().done());
    let end = run.playing();
    for _ in 0..3 {
        run.advance(1);
        for phase in [0.0, 0.25, 0.5, 0.75, 1.0] {
            run.draw(phase, end, 0.0);
        }
        run.settled(1.0);
    }
}

#[test]
fn rate_zero_retires_the_old_moving_interval() {
    let mut run = Run::new(Args { stop: 2, ..once() });
    while run.playing().rate() != 0 {
        run.advance(1);
        run.draw(1.0, run.playing(), 0.0);
    }
    let stopped = run.playing();
    run.advance(1);
    for phase in [0.0, 0.5, 1.0] {
        run.draw(phase, stopped, 0.0);
    }
    run.settled(0.5);
}

fn repeating(first: u32) {
    let mut run = Run::new(Args {
        length: 1,
        repeating: true,
        first,
        ..once()
    });
    run.draw(0.5, run.playing(), 0.0);
    for _ in 0..4 {
        let previous = run.playing();
        run.advance(1);
        for phase in [0.25, 0.75] {
            run.draw(phase, previous, phase);
        }
        run.draw(1.0, run.playing(), 0.0);
    }
}
#[test]
fn a_loop_first_seen_in_its_repeating_state_still_moves() {
    repeating(32768);
}

#[test]
fn a_repeating_clock_requests_frames_before_it_is_evaluated() {
    let mut run = Run::new(Args {
        length: 1,
        repeating: true,
        first: 32768,
        ..once()
    });
    run.draw(1.0, run.playing(), 0.0);
    run.draw(1.0, run.playing(), 0.0);
    run.advance(1);
    let before = run.renderer.wants_frame(&run.sim, &run.view);
    run.draw(1.0, run.playing(), 0.0);
    run.draw(1.0, run.playing(), 0.0);
    let after = run.renderer.wants_frame(&run.sim, &run.view);
    assert_eq!((before, after), (true, true));
}

#[test]
fn a_finished_clock_releases_its_frame_deadline() {
    let mut run = Run::new(once());
    for _ in 0..4 {
        run.advance(1);
        assert!(run.renderer.wants_frame(&run.sim, &run.view));
        run.draw(1.0, run.playing(), 0.0);
    }
    run.advance(1);
    run.draw(1.0, run.playing(), 0.0);
    assert!(!run.renderer.wants_frame(&run.sim, &run.view));
}

#[test]
fn a_zero_rate_clock_holds_no_frame_deadline() {
    let mut run = Run::new(once());
    run.sim
        .edit(|w| w.require_mut::<Playing>(entity()).set_rate(0));
    run.advance(1);
    run.draw(1.0, run.playing(), 0.0);
    run.advance(1);
    run.draw(1.0, run.playing(), 0.0);
    run.draw(1.0, run.playing(), 0.0);
    assert!(!run.renderer.wants_frame(&run.sim, &run.view));
}
#[test]
fn a_loop_retires_an_earlier_distinct_interval() {
    let mut run = Run::new(Args {
        length: 1,
        repeating: true,
        ..once()
    });
    run.sim
        .edit(|w| w.require_mut::<Playing>(entity()).set_rate(32768));
    run.advance(0);
    run.advance(1);
    run.draw(1.0, run.playing(), 0.0);
    run.sim
        .edit(|w| w.require_mut::<Playing>(entity()).set_rate(65536));
    run.advance(0);
    for _ in 0..3 {
        let previous = run.playing();
        run.advance(1);
        run.draw(0.25, previous, 0.25);
        run.draw(0.75, previous, 0.75);
    }
}

#[test]
fn one_half_phase_frame_per_tick_still_turns_the_pair() {
    let mut run = Run::new(once());
    for _ in 0..4 {
        let previous = run.playing();
        run.advance(1);
        run.draw(0.5, previous, 0.5);
    }
    run.advance(1);
    run.draw(0.5, run.playing(), 0.0);
    run.settled(0.5);
}

#[test]
fn two_ticks_between_frames_retire_the_finished_interval() {
    let mut run = Run::new(once());
    run.advance(3);
    run.draw(1.0, run.playing(), 0.0);
    run.advance(2);
    run.draw(0.5, run.playing(), 0.0);
    run.settled(0.5);
}

#[test]
fn a_replaced_models_missing_old_clip_cannot_veto_the_current_pose() {
    let mut run = Run::new(Args {
        length: 1,
        replace: true,
        ..once()
    });
    run.draw(0.5, run.playing(), 0.0);
    let rest = run
        .state
        .node(None, &Owner::Entity(entity()), (run.sim.tick(), 0.5), 1)
        .unwrap();
    run.advance(2);
    assert_eq!(run.playing().clip(), ClipId::of("other"));
    run.record = record("other", 1);
    for phase in [0.25, 0.5, 1.0] {
        run.draw(phase, run.playing(), 0.0);
        let wrist = run
            .state
            .node(None, &Owner::Entity(entity()), (run.sim.tick(), phase), 1)
            .unwrap();
        assert_ne!(wrist, rest, "the current pose must visibly leave rest");
        assert!((wrist.point(Vec3::ZERO).y - core::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
    }
    run.advance(1);
    run.draw(0.5, run.playing(), 0.0);
    run.settled(0.5);
}
