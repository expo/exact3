//! A frame past its sheet warns once in a development build (LLP 1183.006
//! §2), naming its picture and its frame, as a renamed rectangle does; a frame
//! of a picture that has not arrived, past its sheet or not, does not warn.
//! The sprites run in a child of this test, whose standard error is read; with
//! the seed that warns before arrival.

mod support;

use exact_game_2d::{Atlas, Sprite, Sprites};
#[cfg(debug_assertions)]
use exact_game_asset::record::ReadSeed;
use exact_game_asset::{assets, Picture, Shelf};
use exact_game_asset_bake::Seeds;
use exact_game_core::math::{Pose, Vec2};
use exact_game_core::{
    components, Camera, Data, Game, Identity, Input, Lens, Present, Read, Registration, Settings,
    ViewTick, World,
};
use exact_game_native::{Start, VIEW};
use exact_game_render_core::Renderer;
use std::path::Path;

assets! {
    SHEET: Picture = "sheet.png";
    LATER: Picture = "later.png";
}

/// A sprite of a frame of a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
struct Shows {
    picture: Picture,
    frame: u32,
}

impl Default for Shows {
    fn default() -> Shows {
        Shows {
            picture: SHEET,
            frame: 0,
        }
    }
}

components! { saved: [Shows], }

struct Warn;

impl Game for Warn {
    type Args = Shows;
    fn registration() -> Registration {
        let registration = Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_render_core::list());
        exact_game_asset::register(registration)
    }
    fn setup(w: &mut World, shows: &Shows) {
        w.spawn((*shows,));
    }
    fn tick(_: &mut World, _: &Input, _: &Shows) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Shows>(w, |_, s, out| {
            let sprite = Sprite::of(s.picture).frame(s.frame);
            out.look(sprite.size(Vec2::splat(4.0)));
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(16.0)));
    }
}

const IDENTITY: Identity = Identity {
    logic: 0x7761_726e,
    content: 0,
};

/// A sheet of two frames in `start`, and one of two in a group that is never
/// asked for, so never arrives.
fn baked(tag: &str) -> std::path::PathBuf {
    let sheet = || support::png(16, 8, &support::pixels(16, 8));
    let files = [
        ("manifest", b"layer 16\nfilter nearest\n".to_vec()),
        ("sheet.png", sheet()),
        ("sheet.png.import", b"grid 2 1\n".to_vec()),
        ("later.png", sheet()),
        ("later.png.import", b"grid 2 1\ngroup \"later\"\n".to_vec()),
    ];
    let done = support::bake::<Warn>(tag, &files, ASSETS, vec![], Seeds::default());
    done.unwrap_or_else(|e| panic!("{e:?}")).0
}

fn add(renderer: &mut Renderer, shelf: &Shelf) {
    renderer.add(Sprites::new(Atlas::flat(1, 1, &[[255; 4]])).pictures(shelf));
}

#[cfg(debug_assertions)]
fn warn_unarrived(renderer: &mut Renderer, shelf: &Shelf) {
    shelf.seed(ReadSeed::WarnUnarrived);
    add(renderer, shelf);
}

/// Three frames of `shows`, once `start` has arrived.
fn frames(out: &Path, shows: Shows, add: fn(&mut Renderer, &Shelf)) {
    let start = Start::<Warn>::new(IDENTITY, shows).pictures(out, add);
    let mut s = start.session(None).expect("a session");
    s.attach(VIEW, [64.0; 2], 1.0).expect("a view");
    while !s.arrived() {
        s.advance(0).expect("a step");
        s.upload().expect("an upload");
    }
    for _ in 0..3 {
        s.frame(VIEW, 1.0).expect("a frame");
        s.advance(1).expect("a tick");
    }
}

/// What the check below runs as its child: frame 5 of the picture that never
/// arrives, frame 1 of the sheet, and frame 2 of the sheet, past its last.
#[test]
fn child_frames_of_pictures_arrived_and_not() {
    if std::env::var_os("EASEL_WARN_CHILD").is_none() {
        return;
    }
    let seeded = std::env::var_os("EASEL_WARN_SEED").is_some();
    let out = baked(&format!("child-{seeded}"));
    #[cfg(debug_assertions)]
    let add: fn(&mut Renderer, &Shelf) = if seeded { warn_unarrived } else { add };
    let shows = |picture, frame| Shows { picture, frame };
    frames(&out, shows(LATER, 5), add);
    frames(&out, shows(SHEET, 1), add);
    frames(&out, shows(SHEET, 2), add);
}

/// The warnings the child writes, planting the seed with `seeded`.
fn warnings(seeded: bool) -> Vec<String> {
    let test = "child_frames_of_pictures_arrived_and_not";
    let mut child = std::process::Command::new(std::env::current_exe().expect("this test"));
    child
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env("EASEL_WARN_CHILD", "1");
    if seeded {
        child.env("EASEL_WARN_SEED", "1");
    }
    let done = child.output().expect("the child runs");
    let err = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "the child failed: {err}");
    let found = err.lines().filter(|l| l.starts_with("warning: a sprite"));
    found.map(str::to_owned).collect()
}

#[cfg(debug_assertions)]
#[test]
fn a_frame_past_its_sheet_warns_once_naming_its_picture_and_frame() {
    let found = warnings(false);
    assert_eq!(found.len(), 1, "{found:?}");
    let picture = format!("{:#018x}", SHEET.0);
    assert!(
        found[0].contains("frame 2 ") && found[0].contains(&picture),
        "{found:?}"
    );
}

#[cfg(not(debug_assertions))]
#[test]
fn a_delivery_warns_of_nothing() {
    assert_eq!(warnings(false), Vec::<String>::new());
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_warning_before_its_picture_has_arrived_is_refused() {
    let found = warnings(true);
    let later = format!("{:#018x}", LATER.0);
    assert!(
        found.len() == 2 && found.iter().any(|w| w.contains(&later)),
        "the seed warns as the design does: {found:?}"
    );
}
