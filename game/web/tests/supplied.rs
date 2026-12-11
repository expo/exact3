//! A page whose game supplies content passes the content its history starts
//! from to `make`, before its arguments (LLP 1183.004 K19): the world starts
//! from it, a save names its digest and holds none of it, `content` adds bytes
//! to the world's source, and a load resolves from that source. A game that
//! supplies content is refused by the plain `make`, naming the form with one.
use exact_game_core::data::{encode, Hasher};
use exact_game_core::{
    components, Component, Data, Game, Identity, Input, InputEvent, InputKind, Player,
    Registration, Sim, Tick, World,
};
use exact_game_web::{Renderer, Session, WebGame};

#[derive(Clone, Debug, PartialEq, Data)]
#[data(name = "web-supplied.Blob")]
pub struct Blob {
    #[data(owned)]
    bytes: Vec<u8>,
}

components! { resources: [Blob] }

pub struct Fed;
impl Game for Fed {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .supplied::<Blob>(|b, _| Ok(b))
    }
    fn setup(w: &mut World, _: &u32) {
        assert_eq!(
            w.resource::<Blob>().bytes,
            b"bundle",
            "setup reads the supplied content"
        );
    }
    fn tick(_: &mut World, _: &Input, _: &u32) {}
}
impl WebGame for Fed {
    fn producers(_: &mut Renderer) {}
    fn identity() -> Identity {
        Identity {
            logic: 0x7375_7070_6c69,
            content: 0,
        }
    }
}
exact_game_web::export!(Fed, supplied);

fn given(s: &mut Session, bytes: &[u8]) {
    let at = s.allocate(bytes.len() as u32);
    assert!(!at.is_null());
    s.bytes.copy_from_slice(bytes);
}

#[test]
fn content_passed_to_make_starts_the_world_and_a_load_resolves_it() {
    let blob = encode(&Blob {
        bytes: b"bundle".to_vec(),
    });
    let mut digest = Hasher::new();
    digest.bytes(&blob);
    let digest = digest.finish();
    let args = [encode(&3u32), 7u64.to_le_bytes().to_vec()].concat();

    let mut plain = Session::new(0, 0);
    given(&mut plain, &args);
    assert_eq!(plain.make::<Fed>(), 1);
    assert!(plain.message.contains("new_with"), "{}", plain.message);

    let mut s = Session::new(0, 0);
    let start = [1u32.to_le_bytes().to_vec(), Blob::ID.to_le_bytes().to_vec()];
    let blob_len = (blob.len() as u32).to_le_bytes().to_vec();
    given(
        &mut s,
        &[start.concat(), blob_len, blob.clone(), args].concat(),
    );
    assert_eq!(s.make_supplied::<Fed>(), 0, "{}", s.message);
    given(&mut s, b"more");
    assert_eq!(s.supply(), 0, "{}", s.message);
    let mut more = Hasher::new();
    more.bytes(b"more");
    assert_eq!(s.output, more.finish().to_le_bytes());
    assert_eq!(s.save(), 0);
    let save = s.output.clone();
    assert_eq!(Sim::inspect(&save).unwrap().content, [(Blob::ID, digest)]);
    assert!(!save.windows(blob.len()).any(|w| w == blob));

    let queue_press = |s: &mut Session| {
        let press = InputEvent {
            at: Tick(s.next_tick()),
            player: Player(0),
            kind: InputKind::Pressed("jump".into()),
        };
        given(s, &encode(&press));
        s.stamp(1.0);
        assert_eq!(s.input(), 0);
    };
    queue_press(&mut s);
    given(&mut s, &[]);
    assert_eq!(s.load_supplied(), 1);
    assert_eq!(s.advance(1), 0);
    assert_eq!(s.world().unwrap().holding().len(), 1);

    queue_press(&mut s);
    given(&mut s, &save);
    assert_eq!(s.load_supplied(), 0, "{}", s.message);
    assert_eq!(s.advance(1), 0);
    assert!(s.world().unwrap().holding().is_empty());
}
