use exact_apple_images::ImageScene;
use exact_apple_session::{CoreEngine, DEFAULT_VIEWPORT};
use exact_engine_api::*;
use exact_image_api::*;
use exact_scene_images::{ImageSource, Revision, Snapshot};

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: size,
            height: size,
            baseline: size,
        }
    }
}

struct Imaged {
    core: CoreEngine,
    images: ImageScene,
}

impl Imaged {
    fn new(source: &str, session: u64) -> Self {
        let plan = contract::compile(source).unwrap().encode();
        let mut core =
            exact_apple_session::core_engine(&plan, session, Box::new(Fixed), DEFAULT_VIEWPORT)
                .unwrap();
        core.open("/").unwrap();
        let images = ImageScene::new(session).unwrap();
        Self { core, images }
    }

    fn take(&mut self, snapshot: &mut Snapshot) -> Option<Revision> {
        let rev = self.images.take(&mut self.core).unwrap()?;
        snapshot.apply(&rev).unwrap();
        let h = rev.header;
        assert_eq!(
            self.images.acknowledge(
                &mut self.core,
                Acknowledgement::new(h.session, h.revision, h.generation),
            ),
            Verdict::Accepted
        );
        Some(rev)
    }

    fn image_sizes(&mut self, sizes: &[ImageSize]) -> Verdict {
        self.images.sizes::<0>(&mut self.core, sizes)
    }

    fn turns(&self) -> Vec<Turn> {
        self.core.turns(0)
    }
}

fn observations(s: &Snapshot) -> Vec<ImageSize> {
    s.tables()
        .items
        .iter()
        .filter_map(|i| {
            let (_, source) = s.row::<ImageSource>(i.node.node)?;
            Some(ImageSize {
                session: s.header.session,
                revision: s.header.revision,
                node: i.node.node,
                generation: i.node.generation,
                source: source.clone(),
                width: 40.,
                height: 20.,
            })
        })
        .collect()
}

fn twelve_images() -> Imaged {
    Imaged::new(
        "component App\n  view\n    column align-items=\"flex-start\"\n      for i in [0,1,2,3,4,5,6,7,8,9,10,11] key=i\n        image `http://localhost/image-${i}` aria-label=`Image ${i}`\n",
        83,
    )
}

#[test]
fn natural_size_batches_twelve_and_repeated_dimensions_make_no_turn() {
    let mut e = twelve_images();
    let mut s = Snapshot::default();
    e.take(&mut s).unwrap();
    let sizes = observations(&s);
    assert_eq!(sizes.len(), 12);
    let before = e.turns().len();
    assert_eq!(e.image_sizes(&sizes), Verdict::Accepted);
    assert!(
        e.take(&mut s).is_some(),
        "natural size did not publish layout"
    );
    for i in s
        .tables()
        .items
        .iter()
        .filter(|i| s.row::<ImageSource>(i.node.node).is_some())
    {
        assert_eq!((i.node.width, i.node.height), (40., 20.));
    }
    assert_eq!(e.image_sizes(&observations(&s)), Verdict::Idle);
    assert_eq!(e.turns().len(), before + 1);
    assert!(e.take(&mut s).is_none());
}

#[test]
fn twelve_independent_arrivals_in_any_order_have_twelve_turns_and_no_echo() {
    for order in [
        vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        vec![11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0],
        vec![4, 0, 11, 8, 1, 10, 5, 2, 9, 6, 3, 7],
    ] {
        let mut e = twelve_images();
        let mut s = Snapshot::default();
        e.take(&mut s);
        let before = e.turns().len();
        for index in order {
            let report = observations(&s)[index].clone();
            assert_eq!(
                e.image_sizes(std::slice::from_ref(&report)),
                Verdict::Accepted
            );
            assert!(e.take(&mut s).is_some());
        }
        assert_eq!(e.turns().len(), before + 12);
        assert_eq!(e.image_sizes(&observations(&s)), Verdict::Idle);
        assert_eq!(e.turns().len(), before + 12);
    }
}

#[test]
fn stale_source_generation_session_and_invalid_dimensions_do_not_mutate_layout() {
    let mut e = twelve_images();
    let mut s = Snapshot::default();
    e.take(&mut s);
    let base = observations(&s)[0].clone();
    let before = e.turns().len();
    for (bad, expected) in [
        (
            ImageSize {
                session: 84,
                ..base.clone()
            },
            Verdict::WrongSession,
        ),
        (
            ImageSize {
                revision: 99,
                ..base.clone()
            },
            Verdict::Dropped,
        ),
        (
            ImageSize {
                generation: base.generation + 1,
                ..base.clone()
            },
            Verdict::Dropped,
        ),
        (
            ImageSize {
                source: "http://localhost/other".into(),
                ..base.clone()
            },
            Verdict::Dropped,
        ),
        (
            ImageSize {
                width: 0.,
                ..base.clone()
            },
            Verdict::AppRefused,
        ),
        (
            ImageSize {
                height: f32::NAN,
                ..base.clone()
            },
            Verdict::AppRefused,
        ),
    ] {
        assert_eq!(e.image_sizes(&[bad]), expected);
    }
    assert_eq!(e.turns().len(), before);
    assert!(e.take(&mut s).is_none());
}
