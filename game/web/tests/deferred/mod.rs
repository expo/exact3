use super::*;
use crate::{Renderer, WebGame};
use exact_game_core::*;

#[derive(Clone, Copy, Data)]
struct SettingsForTest([u32; 2]);
components! { resources: [SettingsForTest] }
struct Deferred;
impl Game for Deferred {
    type Args = [u32; 2];
    fn registration() -> Registration {
        Registration::new().list(list()).list(publish::list())
    }
    fn setup(w: &mut World, args: &Self::Args) {
        w.insert_resource(SettingsForTest(*args));
    }
    fn tick(_: &mut World, _: &Input, _: &Self::Args) {}
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(math::Pose::IDENTITY, Lens::orthographic(1.)));
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let [mode, waiting] = out.resource::<SettingsForTest>(w).0;
            let tick = w.tick().0;
            for i in 0..63 + waiting {
                if (mode < 3 && i == 0 && tick > 0) || (mode == 2 && i == 63 && tick > 1) {
                    continue;
                }
                let size = if i >= 63 && tick > 1 {
                    match mode {
                        0 => 4097,
                        1 => 7,
                        _ => 4096,
                    }
                } else {
                    4096
                };
                let name = Box::leak(format!("row{i}").into_boxed_str());
                let text = if mode == 3 && !tick.is_multiple_of(2) {
                    "y"
                } else {
                    "x"
                };
                out.look(Publish::new(Publication::named(name), &text.repeat(size)));
            }
        });
    }
}
impl WebGame for Deferred {
    fn identity() -> Identity {
        Identity::default()
    }
    fn producers(_: &mut Renderer) {}
}
fn start(mode: u32, waiting: u32) -> (Session, Bridge) {
    let mut s = Session::new(0, 0);
    s.bytes = [data::encode(&[mode, waiting]), data::encode(&0u64)].concat();
    assert_eq!(s.make::<Deferred>(), 0);
    assert_eq!(s.attach(0, 100., 100., 1.), 0);
    assert_eq!(s.frame(0, 1.), 0);
    let b = Bridge::new(&mut s, true);
    (s, b)
}
fn tick(s: &mut Session) {
    assert_eq!(s.advance(1), 0);
    assert_eq!(s.frame(0, 1.), 0);
}
fn take(s: &mut Session, b: &mut Bridge, page: &mut HashMap<String, Vec<u8>>) -> Vec<HostRecord> {
    assert_eq!(b.take(s), 0);
    let rows: Vec<HostRecord> = if s.output.is_empty() {
        Vec::new()
    } else {
        data::decode(&s.output).unwrap()
    };
    for row in &rows {
        match row.kind {
            0 => {
                page.insert(row.name.clone(), row.payload.clone());
            }
            3 => {
                page.remove(&row.name);
            }
            _ => {}
        }
    }
    assert_eq!(
        b.held.1,
        page.values().map(Vec::len).sum::<usize>(),
        "sum is what the page holds"
    );
    rows
}
fn drain(s: &mut Session, b: &mut Bridge, page: &mut HashMap<String, Vec<u8>>) -> Vec<HostRecord> {
    let mut rows = Vec::new();
    for _ in 0..32 {
        let part = take(s, b, page);
        if part.is_empty() {
            return rows;
        }
        rows.extend(part);
    }
    panic!("unchanged deferred names stop crossing");
}
fn current(mode: u32, captured: bool) {
    let (mut s, mut b) = start(mode, 1);
    let mut page = HashMap::new();
    let first = drain(&mut s, &mut b, &mut page);
    assert_eq!(page.len(), 63);
    assert!(first.iter().any(|r| r.name == "row63" && r.kind == 4));
    let old = HostRecord::new(0, "row63", &data::encode(&"x".repeat(4096)));
    tick(&mut s);
    assert_eq!(take(&mut s, &mut b, &mut page)[0].kind, 3);
    tick(&mut s);
    if captured {
        b.pending.push_front(old);
    }
    let next = take(&mut s, &mut b, &mut page);
    match mode {
        0 => {
            let refusal = next
                .iter()
                .find(|r| r.name == "row63" && r.kind == 4)
                .expect("the retry offers the grown value's refusal");
            assert_eq!(
                u32::from_le_bytes(refusal.payload[1..5].try_into().unwrap()),
                4097
            );
            assert!(
                !page.contains_key("row63"),
                "no captured string reaches the page"
            );
            assert_eq!(b.held.1, 62 * 4100);
        }
        1 => assert!(
            page.get("row63") == Some(&data::encode(&"x".repeat(7))),
            "the retry offers the current smaller value"
        ),
        2 => assert!(
            !next.iter().any(|r| r.name == "row63" && r.kind == 0),
            "a withdrawn deferred name is not sent"
        ),
        _ => unreachable!(),
    }
    assert!(b.held.2.is_empty());
    assert!(!drain(&mut s, &mut b, &mut page)
        .iter()
        .any(|r| r.name == "row63" && r.kind == 0));
}
#[test]
fn retries_read_growth_shrink_and_withdrawal_after_room_appears() {
    for mode in 0..3 {
        current(mode, false);
    }
}
#[test]
fn seeded_captured_payload_is_refused_through_the_bridge() {
    for mode in 0..3 {
        assert!(std::panic::catch_unwind(|| current(mode, true)).is_err());
    }
}
fn bounded(waiting: u32, duplicate: bool) {
    let (mut s, mut b) = start(3, waiting);
    let mut page = HashMap::new();
    for _ in 0..8 {
        drain(&mut s, &mut b, &mut page);
        if duplicate {
            b.held.2.push(b.held.2[0].clone());
        }
        assert_eq!(b.held.2.len(), waiting as usize);
        assert_eq!(
            std::mem::size_of_val(&b.held.2[0]),
            std::mem::size_of::<String>(),
            "deferred entries retain names only"
        );
        assert!(b.held.2.iter().map(String::len).sum::<usize>() <= waiting as usize * 6);
        tick(&mut s);
    }
    println!(
        "deferred names={waiting}, turns=8, entries={}",
        b.held.2.len()
    );
}
#[test]
fn deferred_storage_is_bounded_by_names_at_eightfold_sizes() {
    for waiting in [8, 64] {
        bounded(waiting, false);
        assert!(std::panic::catch_unwind(|| bounded(waiting, true)).is_err());
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn seeded_outgoing_names_must_fit_the_packet_refusal() {
    let refusal = HostRecord::refused("", "<packet>", 0, 65_536, 0);
    let limit = 65_536 - data::encode(&vec![refusal]).len();
    let name = std::str::from_utf8(&[b'x'; 65_536]).unwrap();
    let fits = Publication::<u8>::named(&name[..limit]);
    let over = Publication::<u8>::named(&name[..=limit]);
    crate::schema::Bridge::new(&[])
        .publication(fits)
        .message_out(fits)
        .render::<Deferred>(7)
        .unwrap();
    for bridge in [
        crate::schema::Bridge::new(&[]).publication(over),
        crate::schema::Bridge::new(&[]).message_out(over),
    ] {
        let Err(err) = bridge.render::<Deferred>(7) else {
            panic!("one byte too long");
        };
        assert!(
            err.contains(&limit.to_string()) && err.contains("fix:"),
            "{err}"
        );
    }
}
