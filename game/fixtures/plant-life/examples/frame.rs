//! The opening garden's frames as a held page draws them, drawn natively: a
//! session made from the facts, the catalogue and the records a page's bake
//! wrote, with the page's arguments and seed; its art shelved; its view
//! attached at the size and ratio the page attached it at; its art arrived an
//! advance and an upload at a time; the frame that shows it arrived; the view
//! resized to where the page's layout settled; and the next frame. Each frame,
//! encoded, is written for the browser check to compare with the page's.
//!
//! `cargo run -p exact-game-plant-life --example frame -- <assets> <width> <height> <ratio> <width> <height> <ratio> <first> <opening>`
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use exact_game_core::{data, Component, ViewId};
    use exact_game_plant_life::{art, host, Args, Drawn, IDENTITY, SEED};
    use exact_game_session::{Arrives, Origin, Session};
    use std::path::Path;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let [assets, width, height, ratio, settled @ .., first, opening] = &args[..] else {
        panic!("give the assets a page's bake wrote, the view's width, height and ratio as attached and as settled, and where to write each frame");
    };
    let [w, h, r] = settled else {
        panic!("give the settled view's width, height and ratio");
    };
    let number = |s: &String| s.parse::<f32>().expect("a number");
    let assets = Path::new(assets);
    let read = |name: &str| std::fs::read(assets.join(name)).expect("a file the bake wrote");
    // A page makes the world from its facts, then its arguments and seed (`web/assets.mjs`).
    let mut content = data::Writer::new();
    content.u32(1);
    content.u64(<exact_game_asset::Facts as Component>::ID);
    content.bytes(&read("facts"));
    content.raw(&data::encode(&Args::default()));
    let content = content.into_bytes();
    let mut s = Session::new(1, 1);
    let origin = || {
        Ok(Origin::supplied::<Drawn>(
            IDENTITY,
            content,
            SEED,
            host::producers,
        ))
    };
    s.make(origin).expect("the garden is made");
    s.shelve_with(read("catalogue"), art::add)
        .expect("the art is shelved");
    let wanted = s.arrives(|m: &mut art::Models| m.wanted()).unwrap();
    for digest in wanted {
        let record = read(&format!("records/{digest:016x}"));
        s.arrives(|m: &mut art::Models| m.record(digest, record))
            .unwrap()
            .expect("a baked record is taken");
    }
    let size = [number(width), number(height)];
    s.attach(ViewId(0), size, number(ratio))
        .expect("the view is attached");
    while !s.arrived() {
        s.advance(0).expect("a step of arrival");
        s.upload().expect("its upload");
    }
    let write = |path: &String, s: &mut Session| {
        let (frame, _) = s.frame(ViewId(0), 1.0).expect("a frame");
        std::fs::write(path, exact_gpu_device::encode(&frame)).expect("the frame is written");
    };
    write(first, &mut s);
    if [w, h, r] != [width, height, ratio] {
        s.resize(ViewId(0), [number(w), number(h)], number(r))
            .expect("the view is resized");
    }
    write(opening, &mut s);
}

#[cfg(target_arch = "wasm32")]
fn main() {}
