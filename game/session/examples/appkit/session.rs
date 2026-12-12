//! A window owns each returned session on its main thread. Only the copied picture crosses to AppKit.
use exact_game_core::*;
use exact_game_session::{Bindings, DeviceEvent, Origin, Session};

#[derive(Clone, Copy, Data)]
struct Actor {
    x: u32,
    coins: u32,
}

const ACTOR: Publication<Actor> = Publication::named("actor");
components! { resources: [Actor] }

struct Walk;
impl Game for Walk {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .hz(60)
            .list(list())
            .list(publish::list())
    }
    fn setup(world: &mut World, _: &()) {
        let x = (world.roll(0u64, "start") % 32) as u32;
        world.insert_resource(Actor { x, coins: 0 });
    }
    fn tick(world: &mut World, input: &Input, _: &()) {
        let player = input.player(Player(0));
        let mut actor = world.resource_mut::<Actor>();
        actor.x = actor.x.wrapping_add(u32::from(player.held("walk")));
        actor.coins = actor
            .coins
            .saturating_add(u32::from(player.pressed("collect")));
    }
    fn present(read: &Read, present: &mut Present, _: &Settings) {
        present.global(|out| {
            let actor = *out.resource::<Actor>(read);
            out.look(Publish::new(ACTOR, &actor));
        });
    }
}

#[repr(C)]
pub struct ScenePicture {
    tick: u64,
    x: u32,
    coins: u32,
}

fn start(seed: u64) -> Result<Session, String> {
    let mut session = Session::new(1, 1);
    session.make(|| {
        Ok(Origin::of::<Walk>(
            Identity::default(),
            data::encode(&()),
            seed,
            |_| {},
        ))
    })?;
    let mut bindings = Bindings::new();
    bindings
        .bind_action(Player(0), "walk", "ArrowRight")
        .map_err(|e| e.to_string())?;
    bindings
        .bind_action(Player(0), "collect", "Space")
        .map_err(|e| e.to_string())?;
    session.devices(bindings)?;
    session.advance(0)?;
    Ok(session)
}

fn checked<T, E: std::fmt::Display>(result: Result<T, E>) -> Option<T> {
    result.map_err(|error| eprintln!("{error}")).ok()
}

#[no_mangle]
pub extern "C" fn scene_start(seed: u64) -> *mut Session {
    checked(start(seed)).map_or(std::ptr::null_mut(), |s| Box::into_raw(Box::new(s)))
}

#[no_mangle]
pub extern "C" fn scene_focus(scene: &mut Session, focused: bool) -> bool {
    if !focused {
        scene.stop();
    }
    checked(scene.device(DeviceEvent::Focus(focused))).is_some()
}

#[no_mangle]
pub extern "C" fn scene_key(scene: &mut Session, code: u16, down: bool) -> bool {
    let key = match code {
        49 => "Space",
        124 => "ArrowRight",
        _ => return false,
    };
    checked(scene.device(DeviceEvent::Key(key.into(), down))).is_some()
}

#[no_mangle]
pub extern "C" fn scene_advance(scene: &mut Session, now_ns: u64) -> i64 {
    checked(scene.live(now_ns)).map_or(-1, |turn| turn.ticks as i64)
}

#[no_mangle]
pub extern "C" fn scene_present(scene: &mut Session, out: &mut ScenePicture) -> bool {
    let picture = scene.read(|sim| {
        let record = sim
            .looks()
            .publication("actor")
            .ok_or("missing actor publication")?;
        let actor: Actor = data::decode(record.bytes()).map_err(|_| "invalid actor publication")?;
        Ok::<_, &str>(ScenePicture {
            tick: sim.tick().0,
            x: actor.x,
            coins: actor.coins,
        })
    });
    let Some(picture) = checked(picture).and_then(checked) else {
        return false;
    };
    *out = picture;
    true
}

/// # Safety
/// The view invalidated its display link and gives back the pointer from one `scene_start` once.
#[no_mangle]
pub unsafe extern "C" fn scene_close(scene: *mut Session) {
    drop(unsafe { Box::from_raw(scene) });
}
