use exact_terminal::{After, Key, Mode, Vt};
use tui_fire::{terminal_links, FireHost, Palette};

const PLAN_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/terminal.plan"));

fn boot(cols: usize, rows: usize) -> (terminal_links::TerminalHost<FireHost, ()>, Vt) {
    let plan = exact_plan::Plan::decode_terminal(PLAN_BYTES).expect("decode terminal.plan");
    let data = FireHost::deterministic(cols, rows, 42);
    let host = terminal_links::boot(plan, "/", data, (), Mode::Fullscreen, cols, rows)
        .expect("boot apps/tui-fire on exact-terminal");
    let vt = Vt::new(&host);
    (host, vt)
}

#[test]
fn doom_fire_boots_paints_half_blocks_and_hud() {
    let (mut host, mut vt) = boot(80, 24);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(
        screen.contains('▀'),
        "fire canvas must paint half-block pixels:\n{screen}"
    );
    assert!(
        screen.contains("DOOM FIRE") && screen.contains("DOOM") && screen.contains("80×46px"),
        "HUD must show title, palette, and 2x vertical pixel dimensions:\n{screen}"
    );
}

#[test]
fn doom_fire_palette_wind_heat_extinguish_hud_help_and_quit() {
    let (mut host, mut vt) = boot(80, 24);
    vt.render(&mut host);

    // Cycle palette p -> Plasma, then pick 3 -> BFG.
    host.handle_key(Key::Char('p')).unwrap();
    vt.render(&mut host);
    assert_eq!(host.calls().palette(), Palette::Plasma);
    assert!(vt.text(false).contains("Plasma"));

    host.handle_key(Key::Char('3')).unwrap();
    vt.render(&mut host);
    assert_eq!(host.calls().palette(), Palette::Bfg);
    assert!(vt.text(false).contains("BFG"));

    // Shift wind right and bump heat to 5/5.
    host.handle_key(Key::Named("ArrowRight")).unwrap();
    host.handle_key(Key::Named("ArrowUp")).unwrap();
    vt.render(&mut host);
    assert_eq!(host.calls().wind(), 1);
    assert_eq!(host.calls().intensity(), 5);
    assert!(vt.text(false).contains("Heat 5/5"));

    // Extinguish: after enough ticks, flames cool down completely to 0.
    host.handle_key(Key::Char('e')).unwrap();
    assert!(!host.calls().is_lit());
    for _ in 0..120 {
        host.bump_seq().unwrap();
    }
    assert_eq!(host.calls().max_heat(), 0);

    // Re-ignite: flames roar back up.
    host.handle_key(Key::Char('e')).unwrap();
    assert!(host.calls().is_lit());
    for _ in 0..30 {
        host.bump_seq().unwrap();
    }
    assert_eq!(host.calls().max_heat(), 36);

    // Toggle HUD off -> full-bleed 80x48px fire (no HUD text).
    host.handle_key(Key::Char('f')).unwrap();
    vt.render(&mut host);
    assert!(!vt.text(false).contains("DOOM FIRE"));

    // Open and close help dialog.
    host.handle_key(Key::Char('?')).unwrap();
    vt.render(&mut host);
    assert!(vt.text(false).contains("DOOM Fire — Controls"));
    host.handle_key(Key::Named("Escape")).unwrap();
    vt.render(&mut host);
    assert!(!vt.text(false).contains("DOOM Fire — Controls"));

    // Resize updates pixel buffer cleanly.
    host.resize(60, 16).unwrap();
    vt.render(&mut host);
    assert!(vt.text(false).contains('▀'));

    // Quit cleanly.
    let after = host.handle_key(Key::Char('q')).unwrap();
    assert_eq!(after, After::Quit);
}
