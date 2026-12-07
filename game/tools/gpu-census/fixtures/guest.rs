//! Link once per game because several crates export the same page ABI.
mod frame;
use exact_game_render_core::Renderer;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().unwrap());
    let name = args.next().unwrap();
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.record_selections().unwrap();
    #[cfg(any(bridge, belfry, web_fixture, cubes, sounding, guide, lantern, look_rows, look_literal, greybox))]
    use exact_game_web::WebGame;
    #[cfg(bridge)]
    game::CounterGame::producers(&mut r);
    #[cfg(belfry)]
    game::Belfry::producers(&mut r);
    #[cfg(web_fixture)]
    game::Drift::producers(&mut r);
    #[cfg(cubes)]
    game::Drawn::producers(&mut r);
    #[cfg(sounding)]
    game::Sounding::producers(&mut r);
    #[cfg(guide)]
    game::GuideGame::producers(&mut r);
    #[cfg(greybox)]
    game::Greybox::producers(&mut r);
    #[cfg(any(look_rows, look_literal))]
    game::Picture::producers(&mut r);
    #[cfg(lantern)]
    if name == "native-lantern-field" {
        // The native example's producers: its particles without the page's vignette.
        r.add(game::sprites());
    } else {
        game::LanternField::producers(&mut r);
    }
    // Assets as the scene check baked them from the game's own description.
    #[cfg(easel)]
    {
        let catalogue = std::fs::read(out.join("easel-baked/catalogue")).unwrap();
        let shelf = exact_game_asset::Shelf::default();
        let _arrival = exact_game_asset::Arrival::begin(&shelf, catalogue, 65536).unwrap();
        game::pictures(&mut r, &shelf);
    }
    #[cfg(garden)]
    {
        let art = game::art::baked(&out.join("plant-life-baked")).unwrap();
        if name == "native-plant-life" {
            game::window::producers(&art, &mut r);
        } else {
            game::host::producers(&mut r);
            let shelf = exact_game_asset::Shelf::default();
            game::art::add(&mut r, &shelf, &art.0).unwrap();
        }
    }
    frame::record(&out, &name, &mut r, false, false);
}
