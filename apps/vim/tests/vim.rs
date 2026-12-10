//! Headless `vt100` verification of `apps/vim` on stateless `ibex3` `RealmTemplate`
//! + authoritative Rust buffer (LLP 1211 D9).

use exact_terminal::ibex::EngineConfig;
use exact_terminal::{After, Key, Mode, Vt};
use exact_vim::{buffer::Buffer, terminal_contract_path, terminal_links, VimHost};
use std::time::Instant;

fn send_keys(host: &mut terminal_links::TerminalHost<VimHost, ()>, keys: &[Key]) -> After {
    let mut after = After::Continue;
    for k in keys {
        after = host.handle_key(k.clone()).expect("handle_key");
        if after == After::Quit {
            return after;
        }
    }
    after
}

fn type_str(host: &mut terminal_links::TerminalHost<VimHost, ()>, s: &str) -> After {
    let keys: Vec<Key> = s.chars().map(Key::Char).collect();
    send_keys(host, &keys)
}

#[test]
fn vim_motions_editing_visual_undo_redo_and_help_in_vt100() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/vim/terminal.contract failed: {errs:?}"));

    let initial = "alpha beta gamma\nsecond line here\nthird line\nfourth line\n";
    let vim = VimHost::new(Buffer::from_text(initial, None), 80, 20).expect("init vim");
    let mut host =
        terminal_links::boot(plan, "/", vim, (), Mode::Fullscreen, 80, 20).expect("boot vim");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    let screen0 = vt.text(false);
    assert!(
        screen0.contains("NORMAL"),
        "initial NORMAL mode:\n{screen0}"
    );
    assert!(
        screen0.contains("alpha beta gamma"),
        "buffer visible:\n{screen0}"
    );

    // Motions + counts: `2j` -> line 2 ("third line"), `w` -> "line", `gg` -> line 0.
    type_str(&mut host, "2j");
    assert_eq!(host.calls_mut().modal.row, 2);
    type_str(&mut host, "w");
    assert_eq!(host.calls_mut().modal.col, 6);
    type_str(&mut host, "gg");
    assert_eq!(
        (host.calls_mut().modal.row, host.calls_mut().modal.col),
        (0, 0)
    );

    // Insert mode with Backspace (0x7f via Decoder): `i` + "helloX" + 0x7f + " " + Esc.
    let mut dec = exact_terminal::Decoder::new();
    for ev in dec.feed(b"ihelloX\x7f ") {
        if let exact_terminal::TermInput::Key(k) = ev {
            host.handle_key(k).expect("vim insert key");
        }
    }
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("INSERT"),
        "INSERT mode indicator (mode={}):\n{}",
        host.calls_mut().modal.mode,
        vt.text(false)
    );
    host.handle_key(Key::Named("Escape")).expect("esc");
    assert_eq!(host.calls_mut().buffer.lines[0], "hello alpha beta gamma");

    // Delete word `0dw` -> deletes "hello ", undo `u`, redo `Ctrl-r`.
    type_str(&mut host, "0dw");
    assert_eq!(host.calls_mut().buffer.lines[0], "alpha beta gamma");
    type_str(&mut host, "u");
    assert_eq!(host.calls_mut().buffer.lines[0], "hello alpha beta gamma");
    host.handle_key(Key::Ctrl('r')).expect("redo");
    assert_eq!(host.calls_mut().buffer.lines[0], "alpha beta gamma");

    // Linewise yank & paste: `yy` then `p`.
    type_str(&mut host, "yyp");
    assert_eq!(host.calls_mut().buffer.lines[0], "alpha beta gamma");
    assert_eq!(host.calls_mut().buffer.lines[1], "alpha beta gamma");
    assert_eq!(host.calls_mut().buffer.lines.len(), 5);

    // Delete line `dd`.
    type_str(&mut host, "dd");
    assert_eq!(host.calls_mut().buffer.lines.len(), 4);
    assert_eq!(host.calls_mut().buffer.lines[1], "second line here");

    // Visual selection delete: go to line 0 col 0, `v` + `4l` + `d` deletes "alpha".
    type_str(&mut host, "ggv4ld");
    assert_eq!(host.calls_mut().buffer.lines[0], " beta gamma");

    // Replace char `rX` at col 0.
    type_str(&mut host, "0rX");
    assert_eq!(host.calls_mut().buffer.lines[0], "Xbeta gamma");

    // Help overlay `?` and dismiss with Escape.
    type_str(&mut host, "?");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Exact Vim"),
        "help overlay visible:\n{}",
        vt.text(false)
    );
    host.handle_key(Key::Named("Escape")).expect("close help");
    vt.render(&mut host);
    assert!(vt.text(false).contains("Xbeta gamma"));

    // Verify ibex3 Pair C RealmTemplate zero-mmap resets were used on every subsequent call.
    assert!(
        host.calls_mut().template_resets() >= 10,
        "expected RealmTemplate resets >= 10, got {}",
        host.calls_mut().template_resets()
    );
}

#[test]
fn vim_search_and_ex_file_commands_round_trip() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/vim/terminal.contract failed: {errs:?}"));

    let tmp_path = std::env::temp_dir().join(format!("exact_vim_test_{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&tmp_path);

    let content = "one needle\ntwo plain\nthree needle again\n";
    let vim =
        VimHost::new(Buffer::from_text(content, Some(tmp_path.clone())), 80, 20).expect("init vim");
    let mut host =
        terminal_links::boot(plan, "/", vim, (), Mode::Fullscreen, 80, 20).expect("boot vim");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Search `/needle` + Enter -> jumps to row 0 col 4, `n` -> row 2 col 6, `N` -> row 0 col 4.
    type_str(&mut host, "/needle");
    host.handle_key(Key::Named("Enter")).expect("submit search");
    assert_eq!(
        (host.calls_mut().modal.row, host.calls_mut().modal.col),
        (0, 4)
    );
    type_str(&mut host, "n");
    assert_eq!(
        (host.calls_mut().modal.row, host.calls_mut().modal.col),
        (2, 6)
    );
    type_str(&mut host, "N");
    assert_eq!(
        (host.calls_mut().modal.row, host.calls_mut().modal.col),
        (0, 4)
    );

    // Make dirty via `x`, verify `:q` refuses with E37.
    type_str(&mut host, "x");
    assert!(host.calls_mut().buffer.dirty);
    type_str(&mut host, ":q");
    let after = host.handle_key(Key::Named("Enter")).expect("run :q");
    assert_eq!(after, After::Continue, ":q must refuse when dirty");
    assert!(
        host.calls_mut().message.contains("E37"),
        "expected E37 message, got {}",
        host.calls_mut().message
    );

    // `:wq` saves file to disk and returns `After::Quit`.
    type_str(&mut host, ":wq");
    let after = host.handle_key(Key::Named("Enter")).expect("run :wq");
    assert_eq!(after, After::Quit, ":wq must save and quit");
    let saved = std::fs::read_to_string(&tmp_path).expect("saved file exists");
    assert_eq!(saved, "one eedle\ntwo plain\nthree needle again\n");
    let _ = std::fs::remove_file(&tmp_path);
}

#[test]
fn vim_containment_fault_preserves_authoritative_buffer() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/vim/terminal.contract failed: {errs:?}"));

    let mut cfg = EngineConfig::default();
    cfg.runaway_timeout_ms = 50;
    let vim = VimHost::with_module(
        Buffer::from_text("keep this text safe\nsecond line\n", None),
        80,
        20,
        exact_vim::precompiled_app_module(),
        cfg,
    )
    .expect("init vim");
    let mut host =
        terminal_links::boot(plan, "/", vim, (), Mode::Fullscreen, 80, 20).expect("boot vim");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Make a real edit first.
    type_str(&mut host, "iSAVED: ");
    host.handle_key(Key::Named("Escape")).expect("esc");
    assert_eq!(
        host.calls_mut().buffer.lines[0],
        "SAVED: keep this text safe"
    );

    // Inject a runaway reducer to simulate a JS containment fault.
    let runaway = exact_js_ibex_compile::compile_module(
        "app.ts",
        "export function step() { while (true) {} }",
    )
    .expect("compile runaway reducer");
    host.calls_mut().replace_module(runaway);
    host.handle_key(Key::Char('j'))
        .expect("fault handled cleanly");
    vt.render(&mut host);

    assert_eq!(host.calls_mut().js_faults, 1);
    assert!(
        host.calls_mut().message.contains("[js:timeout]"),
        "expected timeout diagnostic, got {}",
        host.calls_mut().message
    );
    assert_eq!(
        host.calls_mut().buffer.lines[0],
        "SAVED: keep this text safe",
        "authoritative Rust buffer survived JS containment fault untouched"
    );

    // Restore normal reducer and verify session continues seamlessly on fresh VM.
    host.calls_mut()
        .replace_module(exact_vim::precompiled_app_module());
    type_str(&mut host, "j");
    assert_eq!(host.calls_mut().modal.row, 1);
}

#[test]
fn vim_keystroke_latency_on_2000_line_file() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/vim/terminal.contract failed: {errs:?}"));

    let mut doc = String::with_capacity(2000 * 48);
    for i in 1..=2000 {
        doc.push_str(&format!(
            "line {i:04}: the quick brown fox jumps over lazy dog\n"
        ));
    }
    let vim = VimHost::new(Buffer::from_text(&doc, None), 100, 30).expect("init 2000L vim");
    let mut host =
        terminal_links::boot(plan, "/", vim, (), Mode::Fullscreen, 100, 30).expect("boot");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Warm up RealmTemplate.
    type_str(&mut host, "j");
    vt.render(&mut host);

    let keys = [
        Key::Char('j'),
        Key::Char('j'),
        Key::Char('w'),
        Key::Char('e'),
        Key::Char('b'),
        Key::Char('i'),
        Key::Char('x'),
        Key::Named("Escape"),
        Key::Char('u'),
        Key::Char('j'),
    ];
    let mut samples_us = Vec::with_capacity(30);
    for _ in 0..3 {
        for k in &keys {
            let t0 = Instant::now();
            host.handle_key(k.clone()).expect("key");
            vt.render(&mut host);
            samples_us.push(t0.elapsed().as_micros());
        }
    }
    samples_us.sort_unstable();
    let median_us = samples_us[samples_us.len() / 2];
    eprintln!(
        "exact-vim 2000L median keystroke-to-vt100 latency: {} µs (min {} µs, max {} µs, resets={})",
        median_us,
        samples_us[0],
        samples_us[samples_us.len() - 1],
        host.calls_mut().template_resets()
    );
    assert!(
        host.calls_mut().template_resets() >= 25,
        "RealmTemplate resets should cover steady-state keystrokes"
    );
}

#[test]
fn vim_resize_reprojects_viewport_and_preserves_unclipped_status_bar() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/vim/terminal.contract failed: {errs:?}"));
    let vim = VimHost::new(
        Buffer::from_text("line one\nline two\nline three\n", None),
        80,
        20,
    )
    .expect("init vim");
    let mut host =
        terminal_links::boot(plan, "/", vim, (), Mode::Fullscreen, 80, 20).expect("boot vim");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    let initial = vt.text(false);
    let initial_lines: Vec<&str> = initial.lines().collect();
    assert!(
        initial_lines
            .get(18)
            .is_some_and(|l| l.contains("NORMAL") && l.contains("1:1 (1/3)")),
        "initial 20-row viewport places unclipped status bar on row 18:\n{initial}"
    );

    // Resize to 64x14 -> `exactViewport()` triggers immediate `frame(...)` re-projection
    // so status bar moves directly to row 12 without waiting for a keystroke.
    host.resize(64, 14).expect("resize vim");
    let mut vt_small = Vt::new(&host);
    vt_small.render(&mut host);
    let resized = vt_small.text(false);
    let resized_lines: Vec<&str> = resized.lines().collect();
    assert!(
        resized_lines
            .get(12)
            .is_some_and(|l| l.contains("NORMAL") && l.contains("1:1 (1/3)")),
        "resized 14-row viewport places unclipped status bar on row 12:\n{resized}"
    );
}

#[test]
fn vim_failed_alternate_write_and_undo_redo_save_point_quit_semantics() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/vim/terminal.contract failed: {errs:?}"));

    let dir = std::env::temp_dir().join(format!(
        "exact_vim_ex_regress_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let orig_path = dir.join("orig.txt");
    std::fs::write(&orig_path, "original\n").unwrap();

    // 1. Failed `:w missing-directory/out` must preserve original path so `:w` saves to orig_path.
    let vim = VimHost::open_file(&orig_path, 80, 20).expect("open orig");
    let mut host =
        terminal_links::boot(plan.clone(), "/", vim, (), Mode::Fullscreen, 80, 20).expect("boot");
    type_str(&mut host, "iA");
    host.handle_key(Key::Named("Escape")).expect("esc");
    assert!(host.calls_mut().buffer.dirty);

    let missing_path = dir.join("missing-directory").join("out.txt");
    type_str(&mut host, &format!(":w {}", missing_path.display()));
    host.handle_key(Key::Named("Enter")).expect("failed :w");
    assert_eq!(
        host.calls_mut().buffer.path.as_deref(),
        Some(orig_path.as_path()),
        "failed alternate :w must not overwrite buffer path"
    );
    assert!(host.calls_mut().buffer.dirty);

    type_str(&mut host, ":w");
    host.handle_key(Key::Named("Enter")).expect("save orig");
    assert_eq!(
        std::fs::read_to_string(&orig_path).unwrap(),
        "Aoriginal\n",
        "ordinary :w after failed alternate write must write to original file"
    );
    assert!(!host.calls_mut().buffer.dirty);

    // 2. Edit -> undo returns to clean save point and `:q` succeeds.
    type_str(&mut host, "x");
    assert!(host.calls_mut().buffer.dirty);
    type_str(&mut host, "u");
    assert!(!host.calls_mut().buffer.dirty);
    type_str(&mut host, ":q");
    let after = host
        .handle_key(Key::Named("Enter"))
        .expect(":q after undo to saved state");
    assert_eq!(after, After::Quit);

    // 3. Edit -> save -> undo (dirty, `:q` refused) -> redo (clean, `:q` succeeds).
    let vim2 = VimHost::open_file(&orig_path, 80, 20).expect("reopen orig");
    let mut host2 =
        terminal_links::boot(plan, "/", vim2, (), Mode::Fullscreen, 80, 20).expect("boot 2");
    type_str(&mut host2, "iB");
    host2.handle_key(Key::Named("Escape")).expect("esc");
    type_str(&mut host2, ":w");
    host2.handle_key(Key::Named("Enter")).expect("save v2");
    assert!(!host2.calls_mut().buffer.dirty);

    type_str(&mut host2, "u");
    assert!(host2.calls_mut().buffer.dirty);
    type_str(&mut host2, ":q");
    let after = host2
        .handle_key(Key::Named("Enter"))
        .expect(":q while undone");
    assert_eq!(after, After::Continue, ":q must refuse while undone");

    host2.handle_key(Key::Ctrl('r')).expect("redo to saved");
    assert!(!host2.calls_mut().buffer.dirty);
    type_str(&mut host2, ":q");
    let after = host2
        .handle_key(Key::Named("Enter"))
        .expect(":q after redo to saved");
    assert_eq!(after, After::Quit);

    let _ = std::fs::remove_dir_all(&dir);
}
