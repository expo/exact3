#[path = "common/ground.rs"]
mod fixture;
use fixture::*;
const SPATIAL: bool = true;
type Gravity = Gravity3D;
type Impulses = ManifoldImpulses3D;

fn plain_field(w: &mut World, vs: Vec<Vec3>, ts: Vec<[u32; 3]>) {
    let mesh = TriMesh3D::seal(vs, ts).unwrap();
    w.insert_resource(Shapes3D::seal(vec![], vec![mesh]).unwrap());
    let e = body(w, 0., 0., 0, circle(1.));
    w.insert(
        e,
        ShapeRef {
            table_kind: 2,
            ordinal: 0,
        },
    );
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
