#[path = "../play.rs"]
mod game_play;
mod scene;

#[cfg(not(test))]
fn main() {
    println!(
        "{:#018x} {:#018x} {:#018x} {:#018x} {:#018x}",
        scene::digest(),
        scene::swept::digest(),
        scene::query_digest(),
        game_play::digest(),
        scene::obstacles::digest::<false>()
    );
    println!("{:#018x}", scene::packs::digest());
}
