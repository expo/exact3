//! The page's sound names: each bus's and sound's id to its name.
#![forbid(unsafe_code)]

fn main() {
    let audio = exact_game_plant_life::host::sounds();
    let mut rows = Vec::new();
    for (id, name) in audio.buses() {
        rows.push(format!("\"{:#018x}\":{name:?}", id.0));
    }
    for (id, name) in audio.sounds() {
        rows.push(format!("\"{:#018x}\":{name:?}", id.0));
    }
    println!("{{{}}}", rows.join(","));
}
