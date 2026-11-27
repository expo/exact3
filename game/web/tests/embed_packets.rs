use exact_game_core::*;
use exact_game_web::{Bridge, HostRecord, Renderer, Session, WebGame};

#[derive(Clone, Copy, Data)]
struct Count(u32);
components! { resources: [Count] }
struct Publications;
impl Game for Publications {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new().list(list()).list(publish::list())
    }
    fn setup(w: &mut World, n: &u32) {
        w.insert_resource(Count(*n));
    }
    fn tick(_: &mut World, _: &Input, _: &u32) {}
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(math::Pose::IDENTITY, Lens::orthographic(1.)));
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let n = out.resource::<Count>(w).0;
            for i in 0..n {
                let name = Box::leak(format!("row{i}").into_boxed_str());
                out.look(Publish::new(Publication::named(name), &"x".repeat(4096)));
            }
            if n > 0 {
                out.look(Publish::new(Publication::named("small"), &7u32));
            }
        });
    }
}
impl WebGame for Publications {
    fn identity() -> Identity {
        Identity::default()
    }
    fn producers(_: &mut Renderer) {}
}
fn session(n: u32) -> Session {
    let mut s = Session::new(0, 0);
    s.bytes = [data::encode(&n), data::encode(&0u64)].concat();
    assert_eq!(s.make::<Publications>(), 0);
    assert_eq!(s.attach(0, 100., 100., 1.), 0);
    assert_eq!(s.frame(0, 1.), 0);
    s
}
fn take(s: &mut Session, b: &mut Bridge) -> Vec<HostRecord> {
    assert_eq!(b.take(s), 0);
    assert!(s.output.len() <= 65536);
    if s.output.is_empty() {
        Vec::new()
    } else {
        data::decode(&s.output).unwrap()
    }
}
#[test]
fn empty_snapshot_ends_and_large_snapshot_loses_no_publication() {
    for n in [0, 16, 32] {
        let mut s = session(n);
        let mut b = Bridge::new(&mut s, true);
        let mut rows = Vec::new();
        for _ in 0..10 {
            let part = take(&mut s, &mut b);
            if part.is_empty() {
                break;
            }
            rows.extend(part);
        }
        assert_eq!(
            rows.iter().filter(|r| r.kind == 0).count(),
            n as usize + usize::from(n > 0)
        );
        assert_eq!(
            rows.last().map(|r| r.kind),
            Some(5),
            "a whole snapshot ends with a mark"
        );
        assert!(!rows.iter().any(|r| r.kind == 4));
    }
}
#[test]
fn aggregate_limit_is_encoded_bytes_before_transfer() {
    let mut s = session(64);
    let mut b = Bridge::new(&mut s, true);
    let mut total = 0;
    let mut refusals = Vec::new();
    for _ in 0..10 {
        let part = take(&mut s, &mut b);
        if part.is_empty() {
            break;
        }
        for row in part {
            if row.kind == 0 {
                total += row.payload.len();
            }
            if row.kind == 4 {
                refusals.push(row);
            }
        }
    }
    assert!(
        total <= 262144,
        "encoded record stays bounded before transfer"
    );
    assert_eq!(total, 63 * 4100 + 4);
    assert_eq!(refusals.len(), 1);
    assert_eq!(refusals[0].name, "row63");
}
