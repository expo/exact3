//! Replay hybrid session deltas in the Android canvas and deliver the selected
//! press to the same session. Only the temporary copies of the hit tester change.

#[path = "occlusion/canvas.rs"]
mod canvas;
mod wire;

use canvas::Canvas;
use exact_android::{FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use wire::Mirror;

const OCCLUSION_APP: &str = r##"
component App:
  state covered = false
  state hiddenTaps = 0
  state clippedTaps = 0
  action bumpHidden:
    hiddenTaps = hiddenTaps + 1
  action bumpClipped:
    clippedTaps = clippedTaps + 1
  action openCover:
    covered = true
  view:
    column width="100%" height="100%" background-color="#f8fafc":
      button press=bumpHidden width=200 height=60 testId="hidden-btn":
        text `Hidden: ${hiddenTaps}` testId="hidden-count"
      button press=openCover width=200 height=48 testId="open-cover":
        text "Cover"
      scroll width=200 height=40 overflow="scroll" testId="clip-box":
        column width=200 height=60 flex-shrink=0:
          text "Above"
        button press=bumpClipped width=200 height=40 flex-shrink=0 testId="clipped-btn":
          text `Clipped: ${clippedTaps}` testId="clipped-count"
      if covered:
        column position="absolute" inset=0 background-color="#111827" testId="cover-panel":
          text "Blocking Cover" testId="cover-label"
"##;

const ROUTED_OCCLUSION_APP: &str = r##"
routes nav:
  home "/" Home:
    detail "/detail" Detail
  notfound NotFound

component App:
  view:
    main width="100%" height="100%":
      outlet

component Home:
  state homeTaps = 0
  action bumpHome:
    homeTaps = homeTaps + 1
  view:
    column width="100%" height="100%" background-color="#ffffff":
      button press=bumpHome width=200 height=60 testId="home-btn":
        text `Home: ${homeTaps}` testId="home-count"

component Detail:
  view:
    column position="absolute" inset=0 testId="detail-surface":
      text "Detail"

component NotFound:
  props:
    url: string
  view:
    text url
"##;

struct App {
    session: Session,
    scene: Mirror,
    deltas: Vec<Vec<u8>>,
}

impl App {
    fn open(source: &str) -> Self {
        let plan = contract::compile(source).unwrap().encode();
        let session = Session::boot(
            &plan,
            1,
            Viewport {
                width: 393.,
                height: 851.,
                font: 16.,
            },
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let mut app = Self {
            session,
            scene: Mirror::default(),
            deltas: vec![],
        };
        app.publish();
        app
    }

    fn publish(&mut self) {
        while let Some(bytes) = self.session.take_and_acknowledge_delta() {
            self.scene.apply(&bytes);
            self.deltas.push(bytes);
        }
        assert_eq!(self.session.last_error(), "");
    }

    fn node(&self, name: &str) -> u32 {
        let ids = self.scene.any_by_test_id(name);
        assert_eq!(ids.len(), 1, "{name}: {ids:?}");
        ids[0]
    }

    fn text(&self, name: &str) -> &str {
        &self.scene.nodes[&self.node(name)].text
    }

    fn center(&self, id: u32) -> (f32, f32) {
        let target = &self.scene.nodes[&id];
        let [x, y, w, h] = target.frame;
        let mut point = (x + w / 2., y + h / 2.);
        let mut parent = target.parent;
        while parent != 0 {
            let node = &self.scene.nodes[&parent];
            point.0 += node.frame[0];
            point.1 += node.frame[1];
            parent = node.parent;
        }
        point
    }

    fn press(&mut self, hit: (u32, u32), at: u64) -> bool {
        let accepted = self.session.press(self.scene.revision, hit.0, hit.1, at);
        self.publish();
        accepted
    }

    fn target(&self, id: u32) -> (u32, u32) {
        (id, self.scene.nodes[&id].generation)
    }
}

fn no_hit(hit: Option<(u32, u32)>, reason: &str) -> Result<(), String> {
    match hit {
        Some((id, generation)) => Err(format!("{reason} (node {id}, generation {generation})")),
        None => Ok(()),
    }
}

#[test]
fn the_session_refuses_a_direct_press_on_a_covered_route() {
    let mut app = App::open(ROUTED_OCCLUSION_APP);
    let home = app.node("home-btn");
    assert!(app.session.open_url_at("/detail", 1));
    app.publish();
    assert!(app.scene.occluded(home));
    let revision = app.scene.revision;
    assert!(!app.press(app.target(home), 2));
    assert_eq!(app.scene.revision, revision);
    assert_eq!(app.text("home-count"), "Home: 0");
}

#[test]
#[ignore = "compiles the Android canvas with Kotlin, JDK 17 and the Android 36 SDK"]
fn android_pointer_occlusion_blocks_covered_targets_and_refuses_seeds() {
    let canvas = Canvas::compile();
    let mut app = App::open(OCCLUSION_APP);
    let hidden = app.node("hidden-btn");
    let point = app.center(hidden);
    let first = canvas.hit(&app.deltas, point, "clean").unwrap();
    assert_eq!(first, app.target(hidden));
    assert!(app.press(first, 1));
    assert_eq!(app.text("hidden-count"), "Hidden: 1");

    let scroll = app.node("clip-box");
    let clipped = app.node("clipped-btn");
    let frame = app.scene.nodes[&scroll].frame;
    assert!(app.scene.nodes[&scroll].clip.is_some());
    let below = app.center(clipped);
    assert!(below.1 > app.center(scroll).1 + frame[3] / 2.);
    let clipping = "pointer hit bypassed container clip";
    no_hit(canvas.hit(&app.deltas, below, "clean"), clipping).unwrap();
    assert_eq!(app.text("clipped-count"), "Clipped: 0");
    let overflow = canvas.hit(&app.deltas, below, "overflow");
    assert_eq!(overflow, Some(app.target(clipped)));
    assert!(no_hit(overflow, clipping).unwrap_err().contains(clipping));
    assert!(app.press(overflow.unwrap(), 2));
    assert_eq!(app.text("clipped-count"), "Clipped: 1");

    let cover = app.node("open-cover");
    let open = canvas.hit(&app.deltas, app.center(cover), "clean").unwrap();
    assert_eq!(open, app.target(cover));
    assert!(app.press(open, 3));
    assert!(app.scene.by_test_id("cover-panel").is_some());
    let covered = "pointer hit bypassed opaque cover and activated hidden target";
    no_hit(canvas.hit(&app.deltas, point, "clean"), covered).unwrap();
    assert_eq!(app.text("hidden-count"), "Hidden: 1");
    let through = canvas.hit(&app.deltas, point, "transparent");
    assert_eq!(through, Some(app.target(hidden)));
    let diagnostic = no_hit(through, covered).unwrap_err();
    assert!(app.press(through.unwrap(), 4));
    assert_eq!(app.text("hidden-count"), "Hidden: 2");

    let mut routed = App::open(ROUTED_OCCLUSION_APP);
    let home = routed.node("home-btn");
    let point = routed.center(home);
    assert_eq!(
        canvas.hit(&routed.deltas, point, "clean"),
        Some(routed.target(home))
    );
    assert!(routed.session.open_url_at("/detail", 1));
    routed.publish();
    assert!(routed.scene.occluded(home));
    let route = "pointer hit bypassed covered route surface";
    no_hit(canvas.hit(&routed.deltas, point, "clean"), route).unwrap();
    let exposed = canvas.hit(&routed.deltas, point, "exposed");
    assert_eq!(exposed, Some(routed.target(home)));
    assert!(no_hit(exposed, route).unwrap_err().contains(route));
    assert!(!routed.press(exposed.unwrap(), 2));
    assert_eq!(routed.text("home-count"), "Home: 0");
    eprintln!("seed refused: android-pointer-occlusion-bypass :: {diagnostic}");
}
