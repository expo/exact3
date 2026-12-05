use super::harness::*;
use exact_core_engine::CoreEngine;
use exact_engine_api::*;
use exact_image_api::{ImageObservations, ImageSize};
use exact_scene::Snapshot;
use std::collections::BTreeMap;

const IMAGE_SOURCE: &str = r#"component App
  state count = 0
  state visible = true
  action add
    count = count + 1
  action hide
    visible = false
  view
    column testId="root"
      button press=add testId="add"
        text "Add"
      button press=hide testId="hide"
        text "Hide"
      if visible
        text "https://door.example/image" testId="image"
      text `${count}` testId="state"
"#;

/// Companion image-size door enforcing `(session, revision, generation, owner, source)` identity
/// over a live `CoreEngine`.
struct ImageDoor {
    engine: CoreEngine,
    shown: Snapshot,
    sources: BTreeMap<Node, String>,
    recorded: BTreeMap<Node, (f32, f32)>,
}

impl ImageDoor {
    fn new(session: u64) -> Self {
        let mut engine = core(IMAGE_SOURCE, session);
        engine.open("/").unwrap();
        let mut this = Self {
            engine,
            shown: Snapshot::default(),
            sources: BTreeMap::new(),
            recorded: BTreeMap::new(),
        };
        this.present();
        this
    }

    fn present(&mut self) {
        while let Some(r) = self.engine.take_revision().unwrap() {
            self.shown.apply(&r).unwrap();
            assert_eq!(
                self.engine.acknowledge(Acknowledgement::new(
                    r.header.session,
                    r.header.revision,
                    r.header.generation,
                )),
                Verdict::Accepted
            );
        }
        self.sources.clear();
        if let Ok(Answered::Node(Some(id))) = self.engine.sync(Question::Find {
            test_id: "image".into(),
        }) {
            if let Ok(Answered::Texts(lines)) = self.engine.sync(Question::Text { node: id }) {
                self.sources.insert(id, lines.join("\n"));
            }
        }
    }

    fn report(&mut self) -> ImageSize {
        let id = node(&mut self.engine, "image");
        ImageSize {
            session: self.shown.header.session,
            revision: self.shown.header.revision,
            node: id,
            generation: self.shown.item(id).unwrap().node.generation,
            source: self.sources.get(&id).cloned().unwrap(),
            width: 40.,
            height: 20.,
        }
    }
}

impl ImageObservations for ImageDoor {
    fn image_sizes(&mut self, reports: &[ImageSize]) -> Verdict {
        let mut changed = false;
        for r in reports {
            if r.session != self.shown.header.session {
                return Verdict::WrongSession;
            }
            if r.revision != self.shown.header.revision {
                return Verdict::Dropped;
            }
            let Some(item) = self.shown.item(r.node) else {
                return Verdict::OwnerGone;
            };
            if item.node.generation != r.generation {
                return Verdict::StaleGeneration;
            }
            if self.sources.get(&r.node) != Some(&r.source) {
                return Verdict::OwnerGone;
            }
            let dims = (r.width, r.height);
            if self.recorded.get(&r.node) != Some(&dims) {
                self.recorded.insert(r.node, dims);
                changed = true;
            }
        }
        if changed {
            Verdict::Accepted
        } else {
            Verdict::Idle
        }
    }
}

fn sizes(fault: usize, bypass: bool) -> Result<(), String> {
    let mut door = ImageDoor::new(7);
    let valid = door.report();
    let mut bad = valid.clone();
    match fault {
        0 => bad.session += 1,
        1 => bad.generation += 1,
        2 => {
            assert_eq!(press(&mut door.engine, "hide"), Verdict::Accepted);
            door.present();
        }
        3 => bad.source.push_str("/replaced"),
        4 => bad.revision += 1,
        _ => unreachable!(),
    }
    let state = door.engine.state();
    let scene = format!("{:?}", door.shown);
    let verdict = door.image_sizes(&[if bypass { valid } else { bad }]);
    door.present();
    if verdict == Verdict::Accepted {
        return Err("stale image was accepted".into());
    }
    if state != door.engine.state() {
        return Err("image refusal changed state".into());
    }
    if scene != format!("{:?}", door.shown) {
        return Err("image refusal changed scene or revision".into());
    }
    let from = door.shown.header.revision;
    assert_eq!(press(&mut door.engine, "add"), Verdict::Accepted);
    door.present();
    assert!(door.shown.header.revision > from);
    Ok(())
}

#[test]
pub(super) fn completion_image_observations_compare_identity_and_keep_the_session_usable() {
    for fault in 0..5 {
        sizes(fault, false).unwrap();
    }
    for fault in [0, 1, 3, 4] {
        assert!(sizes(fault, true).is_err());
    }
    // Dimensions are an idempotent observation: repeating the same size is Idle.
    let mut door = ImageDoor::new(7);
    let value = door.report();
    assert_eq!(
        door.image_sizes(std::slice::from_ref(&value)),
        Verdict::Accepted
    );
    let before = (
        door.engine.turns(0).len(),
        format!("{:?}", door.shown),
        door.engine.state(),
    );
    assert_eq!(door.image_sizes(&[value]), Verdict::Idle);
    assert_eq!(
        before,
        (
            door.engine.turns(0).len(),
            format!("{:?}", door.shown),
            door.engine.state(),
        )
    );
    // Verify exact_scene_images Snapshot type builds cleanly alongside image_sizes.
    let _img_snap = exact_scene_images::Snapshot::default();
}
