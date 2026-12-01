mod free;
#[path = "../play.rs"]
mod game_play;
mod scene;

#[cfg(not(test))]
fn main() {
    eprintln!("heightfield {:#018x}", scene::earlier_save());
    println!(
        "{:#018x} {:#018x} {:#018x} {:#018x} {:#018x} {:#018x} {:#018x} {:#018x}",
        scene::digest(),
        scene::swept::digest(),
        scene::query_digest(),
        game_play::digest(),
        scene::added_shapes::prism(),
        scene::added_shapes::point_hull(),
        free::read_family(1000, |_| {}).unwrap(),
        scene::obstacles::digest::<true>()
    );
    println!("{:#018x}", scene::packs::digest());
}
