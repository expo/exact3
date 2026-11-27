#![cfg(debug_assertions)]
use exact_game_core::*;
use exact_game_web::{Bridge, HostRecord, Renderer, Session, WebGame};

#[derive(Clone, Copy, Data)]
struct Mode(u8);
#[derive(Clone, Data)]
struct Tuple(#[data(owned)] String);
#[derive(Clone, Data)]
enum Detailed {
    Value {
        #[data(owned)]
        text: String,
    },
}
components! { resources: [Mode] }
struct Room;
impl Game for Room {
    type Args = u8;
    fn registration() -> Registration {
        Registration::new().list(list()).list(publish::list())
    }
    fn setup(w: &mut World, mode: &u8) {
        w.insert_resource(Mode(*mode));
    }
    fn tick(_: &mut World, _: &Input, _: &u8) {}
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(math::Pose::IDENTITY, Lens::orthographic(1.)));
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let mode = out.resource::<Mode>(w).0;
            for i in 0..64 {
                if i == 0 && w.tick().0 > 0 && mode == 0 {
                    continue;
                }
                let text = if i == 63 && w.tick().0 > 0 && mode == 4 {
                    "x".repeat(4097)
                } else if i == 0 && w.tick().0 > 0 {
                    "".into()
                } else {
                    "x".repeat(4096)
                };
                let name = Box::leak(format!("row{i}").into_boxed_str());
                if mode == 2 && i == 0 {
                    out.look(Publish::new(Publication::named(name), &Tuple(text)));
                } else if mode == 3 && i == 0 {
                    out.look(Publish::new(
                        Publication::named(name),
                        &Detailed::Value { text },
                    ));
                } else {
                    out.look(Publish::new(Publication::named(name), &text));
                }
            }
        });
    }
}
impl WebGame for Room {
    fn identity() -> Identity {
        Identity::default()
    }
    fn producers(_: &mut Renderer) {}
}
fn session(mode: u8) -> Session {
    let mut s = Session::new(0, 0);
    s.bytes = [data::encode(&mode), data::encode(&0u64)].concat();
    assert_eq!(s.make::<Room>(), 0);
    assert_eq!(s.attach(0, 100., 100., 1.), 0);
    assert_eq!(s.frame(0, 1.), 0);
    s
}
fn drain(s: &mut Session, b: &mut Bridge) -> Vec<HostRecord> {
    let mut rows = Vec::new();
    for _ in 0..16 {
        assert_eq!(b.take(s), 0);
        if s.output.is_empty() {
            return rows;
        }
        rows.extend(data::decode::<Vec<HostRecord>>(&s.output).unwrap());
    }
    panic!("unchanged publications must stop crossing");
}
fn room(mode: u8, hole: bool) {
    let mut s = session(mode);
    let mut b = Bridge::new(&mut s, true);
    let first = drain(&mut s, &mut b);
    assert_eq!(first.iter().filter(|r| r.kind == 0).count(), 63);
    assert!(first.iter().any(|r| r.name == "row63" && r.kind == 4));
    assert_eq!(s.advance(1), 0);
    assert_eq!(s.frame(0, 1.), 0);
    let mut next = drain(&mut s, &mut b);
    if hole {
        next.retain(|r| r.name != "row63");
    }
    assert_eq!(
        next.iter()
            .filter(|r| r.name == "row63" && r.kind == 0)
            .count(),
        1,
        "room reoffers the unchanged refused name"
    );
    assert!(drain(&mut s, &mut b).is_empty());
}
#[test]
fn withdrawal_and_shrink_reoffer_refused_names_and_refuse_the_hole_seed() {
    for mode in [0, 1] {
        room(mode, false);
        assert!(std::panic::catch_unwind(|| room(mode, true)).is_err());
    }
}
fn plain(mode: u8, sum_with_omitted: bool) {
    let mut s = session(mode);
    let mut b = Bridge::new(&mut s, true);
    if !sum_with_omitted {
        s.bytes = data::encode(&"row0".to_owned());
        assert_eq!(b.omit(&mut s), 0);
    }
    let rows = drain(&mut s, &mut b);
    assert!(
        rows.iter().any(|r| r.name == "row63" && r.kind == 0),
        "an omitted tuple holds no room in the record"
    );
}
#[test]
fn omitted_plain_form_holds_no_room_and_refuses_the_counted_seed() {
    for mode in [2, 3] {
        plain(mode, false);
        assert!(std::panic::catch_unwind(|| plain(mode, true)).is_err());
    }
}

#[test]
fn a_changed_refusal_replaces_the_bound_refused_value() {
    let mut s = session(4);
    let mut b = Bridge::new(&mut s, true);
    drain(&mut s, &mut b);
    assert_eq!(s.advance(1), 0);
    assert_eq!(s.frame(0, 1.), 0);
    let rows = drain(&mut s, &mut b);
    assert!(rows.iter().any(|row| row.name == "row63" && row.kind == 4));
    assert!(!rows.iter().any(|row| row.name == "row63" && row.kind == 0));
}
