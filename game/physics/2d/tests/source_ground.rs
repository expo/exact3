#[path = "common/ground.rs"]
mod fixture;
use fixture::*;
const SPATIAL: bool = false;
type Gravity = Gravity2D;
type Impulses = ManifoldImpulses2D;

fn plain_field(w: &mut World, vs: Vec<Vec3>, ts: Vec<[u32; 3]>) {
    let _ = (w, vs, ts);
}

#[path = "../../sources/tests/terrain/judge.rs"]
mod judge;

#[path = "../../sources/tests/terrain/continuation.rs"]
mod continuation;
#[test]
fn pending_source_edits_continue_live_forked_and_loaded() {
    eprintln!(
        "source continuation {:#018x}",
        continuation::digest::<SPATIAL>()
    );
}
#[path = "../../sources/tests/terrain/work.rs"]
mod work;
