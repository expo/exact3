//! `STORM_CAMERA=barn ./game inspect --example review --shot barn:60 --report`
#![forbid(unsafe_code)]

use exact_game_core::math::{Pose, Vec3};
use exact_game_core::{
    Camera, Game, Input, Lens, Present, Read, Registration, Settings, ViewTick, World,
};
use exact_game_storm::{ApproachingStorm, StormArgs};

// Each camera looks down -Z. Selecting a type at launch keeps the eye out
// of StormArgs and lets a single binary render a save from any of the three.
struct Review<const X: i32, const Y: i32, const Z: i32>;

type Farmhouse = Review<-18, 4, -18>;
type Barn = Review<24, 4, -21>;
type Windmill = Review<15, 8, -12>;

impl<const X: i32, const Y: i32, const Z: i32> Game for Review<X, Y, Z> {
    type Args = StormArgs;

    fn registration() -> Registration {
        ApproachingStorm::registration()
    }

    fn setup(world: &mut World, args: &StormArgs) {
        ApproachingStorm::setup(world, args);
    }

    fn tick(world: &mut World, input: &Input, args: &StormArgs) {
        ApproachingStorm::tick(world, input, args);
    }

    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        ApproachingStorm::present(read, out, settings);
    }

    fn view(read: &Read, view: &mut ViewTick) {
        // Keep the storm's post effects and replace only the road camera.
        ApproachingStorm::view(read, view);
        let eye = Pose {
            translation: Vec3::new(X as f32, Y as f32, Z as f32),
            ..Pose::IDENTITY
        };
        view.camera(Camera::new(eye, Lens::perspective(0.78, 0.25)));
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn main() -> std::process::ExitCode {
    use exact_game_native::{run, Options, Start};
    use exact_game_storm::{producers, IDENTITY};

    fn capture<G: Game<Args = StormArgs>>() -> std::process::ExitCode {
        run(Options {
            title: "Approaching Storm",
            start: Start::<G>::new(IDENTITY, StormArgs)
                .seed(1228)
                .producers(producers),
            bindings: None,
            size: [1280.0, 720.0],
        })
    }

    match std::env::var("STORM_CAMERA").as_deref() {
        Ok("farmhouse") => capture::<Farmhouse>(),
        Ok("barn") => capture::<Barn>(),
        Ok("windmill") => capture::<Windmill>(),
        _ => {
            eprintln!("fix: set STORM_CAMERA to farmhouse, barn or windmill");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn main() {}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_game_core::{Sim, Size, View, ViewId};
    use exact_game_replay::{Capsule, Recorder, Replay};
    use exact_game_storm::IDENTITY;

    fn snapshot<G: Game>(tape: &Capsule, world: &Sim, width: f32, height: f32) -> Camera {
        let mut replay = Replay::open::<G>(tape, IDENTITY).unwrap();
        replay.step_to(world.tick()).unwrap();
        assert_eq!(replay.sim().hash(), world.hash());

        let mut review = Sim::load::<G>(&replay.sim().save()).unwrap();
        let settings = Settings::default();
        let mut view = View::new(ViewId(0), Size { width, height }, 1.0).lit();
        review.present(&settings);
        review.view(&mut view, &settings);
        assert_eq!(review.hash(), world.hash());
        assert_eq!(review.save(), world.save());
        *view.camera().unwrap().0
    }

    #[test]
    fn seeded_road_camera_fails_to_centre_each_landmark_on_replay() {
        let mut world = Sim::new::<ApproachingStorm>(StormArgs, 1228, IDENTITY).unwrap();
        let mut recorder = Recorder::start(&world, 10).unwrap();
        for _ in 0..60 {
            world.step(1);
            recorder.observe(&world).unwrap();
        }
        let tape = recorder.finish().unwrap();
        let road = snapshot::<ApproachingStorm>(&tape, &world, 640.0, 360.0);
        for (camera, landmark) in [
            (
                snapshot::<Farmhouse>(&tape, &world, 640.0, 360.0),
                Vec3::new(-18.0, 4.0, -38.0),
            ),
            (
                snapshot::<Barn>(&tape, &world, 640.0, 360.0),
                Vec3::new(23.6, 3.0, -45.0),
            ),
            (
                snapshot::<Windmill>(&tape, &world, 360.0, 640.0),
                Vec3::new(14.8, 8.0, -39.5),
            ),
        ] {
            let centred = |c: Camera| {
                let ray = (landmark - c.pose.translation).normalize_or_zero();
                ray.dot(c.pose.rotation.rotate(-Vec3::Z)) > 0.99
            };
            assert!(!centred(road));
            assert!(centred(camera), "{landmark:?} is off centre");
        }
    }
}
