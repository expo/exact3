use exact_game_core::*;

const POSITION: Publication<[f32; 4]> = Publication::named("position");
fn publish<T: Data>(key: Publication<T>, value: &T) -> Publish {
    Publish::new(key, value)
}

fn read<T: Data>(looks: &Looks, key: Publication<T>) -> Result<Option<T>, String> {
    looks.read_publication(key)
}

struct Hud;

impl Game for Hud {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(publish::list())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(read: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            out.look(publish(POSITION, &[1., 2., 3., 4.]));
            if read.tick().0 == 0 {
                out.look(publish(Publication::named("switch"), &[0.0f32; 4]));
            } else {
                out.look(publish(Publication::named("switch"), &[0u32; 4]));
            }
        });
    }
}

#[test]
fn an_absent_publication_needs_no_shape_or_decoder() {
    struct Absent;
    impl Data for Absent {
        fn encode(&self, _: &mut data::Writer) {
            unreachable!()
        }
        fn decode(_: &mut data::Reader) -> Result<Self, data::DecodeError> {
            panic!("decoded an absent value")
        }
        fn shape() -> data::Shape {
            panic!("built a shape for an absent value")
        }
    }
    let mut sim = Sim::new::<Hud>((), 1, Identity::default()).unwrap();
    sim.present(&Settings::default());
    assert!(read(sim.looks(), Publication::<Absent>::named("absent"))
        .unwrap()
        .is_none());
}

#[test]
fn seeded_reader_reports_the_publication_and_both_shapes() {
    let mut sim = Sim::new::<Hud>((), 1, Identity::default()).unwrap();
    sim.present(&Settings::default());
    let looks = sim.looks();
    let before = sim.hash();
    assert_eq!(read(looks, POSITION).unwrap(), Some([1., 2., 3., 4.]));
    assert_eq!(
        looks
            .read_publication(Publication::<u8>::named("absent"))
            .unwrap(),
        None
    );
    let wrong = Publication::<[f32; 5]>::named("position");
    let error = looks.read_publication(wrong).unwrap_err().to_string();
    for detail in ["position", "Array(F32, 4)", "Array(F32, 5)", "fix:"] {
        assert!(error.contains(detail), "{error}");
    }
    let same_size = Publication::<[u32; 4]>::named("position");
    let error = read(looks, same_size).unwrap_err();
    assert!(error.contains("Array(U32, 4)"), "{error}");
    assert_eq!(sim.hash(), before);
}

#[test]
fn equal_bytes_keep_the_latest_declaration() {
    let mut sim = Sim::new::<Hud>((), 1, Identity::default()).unwrap();
    let floats = Publication::<[f32; 4]>::named("switch");
    let integers = Publication::<[u32; 4]>::named("switch");
    sim.present(&Settings::default());
    assert_eq!(read(sim.looks(), floats).unwrap(), Some([0.; 4]));
    sim.step(1);
    sim.present(&Settings::default());
    assert_eq!(read(sim.looks(), integers).unwrap(), Some([0; 4]));
    assert!(read(sim.looks(), floats).is_err());
}

#[test]
fn equality_checks_shape_without_changing_debug_output() {
    let a = publish(Publication::<f32>::named("score"), &0.);
    let b = publish(Publication::<u32>::named("score"), &0);
    assert_ne!(a, b);
    assert_eq!(
        format!("{a:?}"),
        "Publish { name: \"score\", bytes: [0, 0, 0, 0], refusal: None, born: 0 }"
    );
    assert_ne!(a, publish(Publication::<u32>::named("score"), &1));
}
