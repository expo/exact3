//! Zero-cost isolation and W1 seeded verification for `host/terminal` (LLP 1211 D2–D3, P9).

use exact_core_plan::StyleColumn;
use exact_terminal::{Host, Key, Mode, Vt};

#[test]
fn non_terminal_links_refuse_terminal_surface_and_surface_sample() {
    let source = r#"
type Terminal = {
  mode: string,
  printed: string,
  seq: number,
}

component App:
  resource t = exactSurface("terminal") as shape Terminal
  view:
    column width="100%":
      text t.mode
"#;
    let plan = contract::compile_terminal(source).expect("compile terminal plan");

    // Non-terminal Web, iOS, and Material links must refuse terminal plans (`surface.non-gui`).
    // (Wave 4B admits `exactSurface("world")` via host_facts on GUI links, so P9 terminal
    // zero-cost is verified both by `surface.non-gui` refusal and by checking generated
    // GUI links never reference `with_terminal_surface` or `driver_terminal`.)
    for col in [StyleColumn::Web, StyleColumn::Ios, StyleColumn::Material] {
        let links = exact_core_link::dynamic(col);
        let admission = links.admit(&plan).expect("inspect plan");
        assert!(
            admission.missing.contains_key("surface.non-gui"),
            "expected surface.non-gui refusal for {col:?}, got {:?}",
            admission.missing
        );
    }

    let gui_plan =
        contract::compile("component Hello\n  view\n    text \"hi\"\n").expect("compile gui plan");
    let gui_links = exact_core_link::emit(&gui_plan).expect("emit gui links");
    assert!(
        !gui_links.contains("with_terminal_surface") && !gui_links.contains("driver_terminal"),
        "non-terminal links must not reference terminal hooks:\n{gui_links}"
    );

    // Terminal links admit both `surface = "terminal"` and `exactSurface("terminal")`.
    let term_links = exact_core_link::terminal();
    let term_admission = term_links.admit(&plan).expect("inspect terminal plan");
    assert!(
        term_admission.missing.is_empty(),
        "terminal links must admit terminal surface and exactSurface(\"terminal\"), missing: {:?}",
        term_admission.missing
    );
    let term_emitted = exact_core_link::emit_terminal_module(&plan).expect("emit terminal module");
    assert!(
        term_emitted.contains("with_terminal_surface"),
        "terminal links must select synchronous terminal surface projection:\n{term_emitted}"
    );
}

#[test]
fn seeded_post_flush_arming_blocks_unshown_shortcut_press() {
    let source = r#"
component App
  state open = false
  state fired = 0
  action reveal
    open = true
  action fire
    fired = fired + 1
  view
    column width="100%"
      button press=reveal aria-keyshortcuts="r" testId="reveal"
        text "Reveal"
      if open
        button press=fire aria-keyshortcuts="f" testId="fire"
          text `Fired ${fired}`
"#;
    let plan = contract::compile_terminal(source).expect("compile arming test");
    let mut host = Host::boot(plan, "/", (), (), Mode::Fullscreen, 40, 10).expect("boot");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Reveal the second button without flushing the new frame yet.
    host.handle_key(Key::Char('r')).expect("press r");
    let fire_node = host.find_by_test_id("fire").expect("fire mounted");
    assert!(
        !host.is_armed(fire_node),
        "newly mounted shortcut must not be armed before frame flush"
    );

    // Pressing `f` before flush must be ignored (seeded refusal of typed-ahead activation).
    host.handle_key(Key::Char('f')).expect("typed-ahead f");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Fired 0"),
        "unflushed shortcut must not fire:\n{}",
        vt.text(false)
    );

    // After flush, `f` is armed and increments `fired`.
    assert!(host.is_armed(fire_node));
    host.handle_key(Key::Char('f')).expect("armed f");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Fired 1"),
        "armed shortcut fires after flush:\n{}",
        vt.text(false)
    );
}
