//! The wood's producer (LLP 1208.010): it is drawn while its look is shown, and
//! again when the look is shown after being withdrawn; it fits its cascades
//! only while shown; and a gust is written to the records the wind moves. No
//! device: a frame's draws and passes, and the renderer's count of records
//! written, show what the producer does. Each `seeded_` test is a failure a
//! check must refuse.

use exact_game_beechwood::grove::{self, Grove, GroveFault, Woods};
use exact_game_beechwood::{look_pose, path};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::Renderer;
use exact_gpu_device::{Capabilities, Command, Handle, PresentTarget};

/// Whether the wood is shown, and the tick its last gust began.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Shown {
    on: bool,
    gust: u32,
}

components! { resources: [Shown], }

/// Shows the wood or not, from where the walk stands at five seconds.
struct Toggle;

impl Game for Toggle {
    type Args = ();

    fn registration() -> Registration {
        Registration::new()
            .hz(path::HZ)
            .list(list())
            .list(grove::list())
    }

    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Shown { on: true, gust: 0 });
    }

    fn tick(_: &mut World, _: &Input, _: &()) {}

    fn present(read: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let shown = *out.resource::<Shown>(read);
            if shown.on {
                out.instance("woods").look(Woods {
                    gust: shown.gust,
                    ..Woods::CALM
                });
            }
        });
    }

    fn view(_: &Read, v: &mut ViewTick) {
        let pose = look_pose(path::eye(5.0), path::target(5.0));
        v.camera(Camera::new(
            pose,
            Lens::perspective(path::FOV_Y, path::NEAR),
        ));
    }
}

/// What one frame drew: its draws, its passes, and the records written to
/// make it.
#[derive(Clone, Copy, Debug)]
struct Seen {
    draws: usize,
    passes: usize,
    records: u64,
}

/// The frames of the wood shown, withdrawn, shown again, and shown with a gust.
fn frames(fault: Option<GroveFault>) -> [Seen; 4] {
    let mut sim = Sim::new::<Toggle>((), 1, Identity::default()).unwrap();
    let size = Size {
        width: 64.0,
        height: 48.0,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(fault.map_or_else(Grove::new, Grove::seeded));
    renderer.add(Post::new().lit());
    let edits: [fn(&mut Shown); 4] = [|_| {}, |s| s.on = false, |s| s.on = true, |s| s.gust = 90];
    edits.map(|edit| {
        sim.edit(|w| edit(&mut w.resource_mut::<Shown>()));
        let before = renderer.counters().records_written;
        renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let records = renderer.counters().records_written - before;
        let target = PresentTarget::SharedTexture(Handle::new(0, 1));
        let frame = renderer.frame(&sim, &view, 1.0, target);
        let count = |f: fn(&Command) -> bool| frame.commands.iter().filter(|c| f(c)).count();
        Seen {
            draws: count(|c| matches!(c, Command::Draw(..) | Command::DrawIndexed(..))),
            passes: count(|c| matches!(c, Command::BeginRenderPass(..))),
            records,
        }
    })
}

fn drawn_again(fault: Option<GroveFault>) -> Result<(), String> {
    let [shown, hidden, again, _] = frames(fault);
    if shown.draws < hidden.draws + 8 || again.draws != shown.draws {
        return Err(format!(
            "the wood drew {} times shown, {} withdrawn, {} shown again",
            shown.draws, hidden.draws, again.draws
        ));
    }
    Ok(())
}

fn fitted_while_shown(fault: Option<GroveFault>) -> Result<(), String> {
    let [shown, hidden, again, _] = frames(fault);
    if shown.passes != hidden.passes + 2 || again.passes != shown.passes {
        return Err(format!(
            "frames ran {} passes shown, {} withdrawn, {} shown again: the two cascades are not fitted only while shown",
            shown.passes, hidden.passes, again.passes
        ));
    }
    Ok(())
}

fn gust_written(fault: Option<GroveFault>) -> Result<(), String> {
    let [_, _, _, gusted] = frames(fault);
    if gusted.records < 4 {
        return Err(format!(
            "a gust wrote {} records: the wind's records do not carry it",
            gusted.records
        ));
    }
    Ok(())
}

#[test]
fn the_wood_is_drawn_again_when_shown_again() {
    drawn_again(None).unwrap();
}

#[test]
fn seeded_forgotten_wood_is_refused() {
    let found = drawn_again(Some(GroveFault::ForgetsTheWood)).expect_err("passed a seeded failure");
    assert!(found.contains("shown again"), "{found}");
}

#[test]
fn the_cascades_are_fitted_only_while_shown() {
    fitted_while_shown(None).unwrap();
}

#[test]
fn seeded_fits_while_hidden_is_refused() {
    let found =
        fitted_while_shown(Some(GroveFault::FitsWhileHidden)).expect_err("passed a seeded failure");
    assert!(found.contains("only while shown"), "{found}");
}

#[test]
fn a_gust_is_written_to_the_records() {
    gust_written(None).unwrap();
}

#[test]
fn seeded_unwritten_gust_is_refused() {
    let found = gust_written(Some(GroveFault::GustUnwritten)).expect_err("passed a seeded failure");
    assert!(found.contains("do not carry it"), "{found}");
}
