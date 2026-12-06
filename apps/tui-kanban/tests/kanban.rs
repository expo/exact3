//! End-to-end `Vt` verification of `apps/tui-kanban` over `exact-terminal`.

use exact_terminal::{After, Key, Mode, Vt};
use std::path::PathBuf;
use tui_kanban::{load_board_file, terminal_contract_path, terminal_links, Kanban};

fn boot_demo(cols: usize, rows: usize) -> terminal_links::TerminalHost<Kanban> {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile tui-kanban terminal.contract failed: {errs:?}"));
    terminal_links::boot(
        plan,
        "/",
        Kanban::new_demo(),
        (),
        Mode::Fullscreen,
        cols,
        rows,
    )
    .expect("boot tui-kanban")
}

fn boot_file(path: PathBuf, cols: usize, rows: usize) -> terminal_links::TerminalHost<Kanban> {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile tui-kanban terminal.contract failed: {errs:?}"));
    terminal_links::boot(
        plan,
        "/",
        Kanban::open(Some(path)),
        (),
        Mode::Fullscreen,
        cols,
        rows,
    )
    .expect("boot tui-kanban on file")
}

fn unique_board_path(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    std::env::temp_dir().join(format!(
        "tui-kanban-{}-{}-{}.json",
        std::process::id(),
        n,
        tag
    ))
}

#[test]
fn kanban_boots_with_three_columns_header_and_shortcuts() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(screen.contains("Kanban"), "header title:\n{screen}");
    assert!(screen.contains("Todo (3)"), "todo count:\n{screen}");
    assert!(screen.contains("Doing (2)"), "doing count:\n{screen}");
    assert!(screen.contains("Done (1)"), "done count:\n{screen}");
    assert!(screen.contains("Filter: All"), "filter label:\n{screen}");
    assert!(
        !screen.contains("Viewport"),
        "debug viewport readout removed:\n{screen}"
    );
    assert!(screen.contains("Ship alpha"), "todo card:\n{screen}");
    assert!(screen.contains("Board filters"), "doing card:\n{screen}");
    assert!(screen.contains("Boot screen"), "done card:\n{screen}");
    assert!(screen.contains("[H]"), "high badge:\n{screen}");
    assert!(screen.contains("[M]"), "medium badge:\n{screen}");
    assert!(screen.contains("[L]"), "low badge:\n{screen}");
    assert!(screen.contains("release"), "tag shown:\n{screen}");
    assert!(screen.contains("[q]Quit"), "shortcut bar:\n{screen}");
    assert_eq!(host.calls_mut().active_col(), 0);
    assert_eq!(host.calls_mut().selected_id(), "c1");
}

#[test]
fn kanban_selection_moves_with_hjkl_and_arrows() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    host.handle_key(Key::Char('l')).expect("next column");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().active_col(), 1);
    assert_eq!(host.calls_mut().selected_id(), "c4");

    host.handle_key(Key::Named("ArrowDown"))
        .expect("selection down");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().selected_id(), "c5");

    host.handle_key(Key::Char('k')).expect("selection up");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().selected_id(), "c4");

    host.handle_key(Key::Char('h')).expect("prev column");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().active_col(), 0);
    assert_eq!(host.calls_mut().selected_id(), "c1");

    host.handle_key(Key::Named("ArrowRight"))
        .expect("arrow right");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().active_col(), 1);

    host.handle_key(Key::Named("ArrowLeft"))
        .expect("arrow left");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().active_col(), 0);
}

#[test]
fn kanban_move_card_right_and_left_across_columns() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    assert_eq!(host.calls_mut().counts(), [3, 2, 1]);

    host.handle_key(Key::Char(']')).expect("move right");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().counts(), [2, 3, 1]);
    assert_eq!(host.calls_mut().active_col(), 1);
    assert_eq!(host.calls_mut().selected_id(), "c1");
    assert!(
        host.calls_mut()
            .titles(1, "")
            .contains(&"Ship alpha".to_string()),
        "moved card lands in Doing"
    );

    host.handle_key(Key::Char('H')).expect("Shift+H moves left");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().counts(), [3, 2, 1]);
    assert_eq!(host.calls_mut().active_col(), 0);
    assert_eq!(host.calls_mut().titles(0, "").last().unwrap(), "Ship alpha");

    // At the left edge, moving left is a no-op.
    host.handle_key(Key::Char('[')).expect("move left at edge");
    vt.render(&mut host);
    assert_eq!(host.calls_mut().counts(), [3, 2, 1]);
}

#[test]
fn kanban_new_card_modal_types_backspaces_and_saves() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    host.handle_key(Key::Char('n')).expect("open new card");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("New Card"),
        "editor modal opens:\n{}",
        vt.text(false)
    );

    // Type through the keyboard, then erase one char with Backspace.
    for ch in "ABC".chars() {
        host.handle_key(Key::Char(ch)).expect("type title");
    }
    vt.render(&mut host);
    host.handle_key(Key::Named("Backspace")).expect("backspace");
    vt.render(&mut host);

    let tag = host.find_by_test_id("input-tag").expect("tag input");
    host.set_field_text(tag, "errand".into()).expect("tag");
    let desc = host.find_by_test_id("input-desc").expect("desc input");
    host.set_field_text(desc, "corner store".into())
        .expect("desc");
    vt.render(&mut host);

    // Cycle priority Medium -> Low, then save.
    let prio = host.find_by_test_id("btn-priority").expect("priority");
    host.press_node(prio).expect("cycle priority");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("[Low]"),
        "priority cycled to Low:\n{}",
        vt.text(false)
    );
    let save = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save).expect("save card");
    vt.render(&mut host);

    let screen = vt.text(false);
    assert!(screen.contains("Todo (4)"), "todo grows:\n{screen}");
    assert!(
        screen.contains("AB"),
        "typed title with backspace applied:\n{screen}"
    );
    assert!(screen.contains("errand"), "tag saved:\n{screen}");
    assert!(
        screen.contains("● Unsaved"),
        "dirty indicator without file:\n{screen}"
    );
    assert!(host.calls_mut().dirty(), "dirty flag set");
}

#[test]
fn kanban_edit_modal_prefills_and_saves() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    host.handle_key(Key::Char('e')).expect("open edit");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Edit Card"),
        "edit modal opens:\n{}",
        vt.text(false)
    );

    // Appending proves the field was pre-filled with the selected title.
    host.handle_key(Key::Char('!')).expect("append to title");
    vt.render(&mut host);
    let save = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save).expect("save edit");
    vt.render(&mut host);

    let screen = vt.text(false);
    assert!(
        screen.contains("Ship alpha!"),
        "edited title saved:\n{screen}"
    );
}

#[test]
fn kanban_delete_confirm_then_undo_restores() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    host.handle_key(Key::Char('d')).expect("ask delete");
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(
        screen.contains("Delete this card?"),
        "confirm modal:\n{screen}"
    );
    assert!(
        screen.contains("Ship alpha"),
        "confirm names the card:\n{screen}"
    );

    let del = host
        .find_by_test_id("btn-confirm-delete")
        .expect("delete button");
    host.press_node(del).expect("confirm delete");
    vt.render(&mut host);
    let after_delete = vt.text(false);
    assert!(
        !after_delete.contains("Ship alpha"),
        "card removed:\n{after_delete}"
    );
    assert!(
        after_delete.contains("Todo (2)"),
        "count drops:\n{after_delete}"
    );

    host.handle_key(Key::Char('u')).expect("undo delete");
    vt.render(&mut host);
    let restored = vt.text(false);
    assert!(
        restored.contains("Ship alpha"),
        "undo restores card:\n{restored}"
    );
    assert!(restored.contains("Todo (3)"), "count restored:\n{restored}");
}

#[test]
fn kanban_priority_filter_and_search_filter() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    host.handle_key(Key::Char('f')).expect("filter high");
    vt.render(&mut host);
    let high = vt.text(false);
    assert!(high.contains("Filter: High"), "filter label:\n{high}");
    assert!(high.contains("Ship alpha"), "high card shown:\n{high}");
    assert!(high.contains("Board filters"), "high card shown:\n{high}");
    assert!(
        !high.contains("Draft help text"),
        "medium card hidden:\n{high}"
    );
    assert!(!high.contains("Tidy backlog"), "low card hidden:\n{high}");

    for _ in 0..3 {
        host.handle_key(Key::Char('f')).expect("cycle filter");
    }
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Filter: All"),
        "filter wraps to All:\n{}",
        vt.text(false)
    );

    host.handle_key(Key::Char('/')).expect("open search");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Find:"),
        "search bar opens:\n{}",
        vt.text(false)
    );
    let search = host.find_by_test_id("search-input").expect("search");
    host.set_field_text(search, "undo".into()).expect("query");
    vt.render(&mut host);
    let searched = vt.text(false);
    assert!(
        searched.contains("Undo history"),
        "search match shown:\n{searched}"
    );
    assert!(
        !searched.contains("Ship alpha"),
        "non-match hidden:\n{searched}"
    );

    host.handle_key(Key::Named("Escape")).expect("clear search");
    vt.render(&mut host);
    let cleared = vt.text(false);
    assert!(
        cleared.contains("Ship alpha"),
        "Escape restores cards:\n{cleared}"
    );
    assert!(
        !cleared.contains("Find:"),
        "Escape closes search bar:\n{cleared}"
    );
}

#[test]
fn kanban_help_opens_and_quit_is_clean() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    host.handle_key(Key::Char('?')).expect("open help");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Kanban Keys"),
        "help modal:\n{}",
        vt.text(false)
    );
    host.handle_key(Key::Named("Escape")).expect("close help");
    vt.render(&mut host);

    let after = host.handle_key(Key::Char('q')).expect("quit");
    assert_eq!(after, After::Quit, "q quits via close()");
}

#[test]
fn kanban_persists_json_round_trip_to_file() {
    let path = unique_board_path("roundtrip");
    let _ = std::fs::remove_file(&path);

    let mut host = boot_file(path.clone(), 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Ship alpha"),
        "starter cards on new path"
    );

    host.handle_key(Key::Char('n')).expect("new card");
    vt.render(&mut host);
    let title = host.find_by_test_id("input-title").expect("title");
    host.set_field_text(title, "Persist me".into())
        .expect("title text");
    let save = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save).expect("save");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Persist me"),
        "saved card on screen:\n{}",
        vt.text(false)
    );
    assert!(!host.calls_mut().dirty(), "file-backed save clears dirty");

    let stored = load_board_file(&path).expect("read board file");
    assert!(
        stored.todo.iter().any(|c| c.title == "Persist me"),
        "JSON file holds the new card"
    );

    let mut reopened = boot_file(path.clone(), 100, 30);
    let mut vt2 = Vt::new(&reopened);
    vt2.render(&mut reopened);
    assert!(
        vt2.text(false).contains("Persist me"),
        "rebooted board loads file:\n{}",
        vt2.text(false)
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn kanban_narrow_resize_keeps_quit_armed() {
    let mut host = boot_demo(96, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    host.resize(72, 18).expect("resize narrow");
    let mut narrow = Vt::new(&host);
    narrow.render(&mut host);
    let screen = narrow.text(false);
    assert!(
        screen.contains("[q]Quit"),
        "narrow shortcut bar wraps with [q]Quit visible:\n{screen}"
    );
    let after = host.handle_key(Key::Char('q')).expect("quit on narrow");
    assert_eq!(after, After::Quit, "q stays armed at 72 cols");
}

#[test]
fn kanban_malformed_json_is_not_overwritten_and_displays_error() {
    let path = unique_board_path("malformed");
    let raw = "{not valid json!!";
    std::fs::write(&path, raw).expect("write malformed file");

    let mut host = boot_file(path.clone(), 96, 26);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    assert!(
        host.calls_mut().is_read_only_recovery(),
        "malformed JSON enters read-only recovery"
    );
    assert!(
        host.calls_mut().load_error().is_some(),
        "load_error is populated"
    );
    let initial = vt.text(false);
    assert!(
        initial.contains("Read-only recovery"),
        "error banner shown on boot:\n{initial}"
    );

    // Attempt a mutation: add a card. Disk file must NOT be overwritten, and error stays visible
    // alongside the dirty indicator.
    host.handle_key(Key::Char('n')).expect("open new card");
    vt.render(&mut host);
    let title = host.find_by_test_id("input-title").expect("title");
    host.set_field_text(title, "Should not overwrite".into())
        .expect("type title");
    let save = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save).expect("save in recovery");
    vt.render(&mut host);

    let after = vt.text(false);
    assert!(
        after.contains("● Unsaved"),
        "dirty indicator shown:\n{after}"
    );
    assert!(
        after.contains("Save blocked (read-only)"),
        "error banner stays visible alongside dirty flag:\n{after}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("read malformed file"),
        raw,
        "malformed file must NEVER be overwritten"
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn kanban_external_modification_detected_and_refused() {
    let path = unique_board_path("conflict");
    let initial_json = r#"{
  "todo": [
    {"id": "c1", "title": "Alpha", "tag": "t1", "priority": "High", "desc": "initial"}
  ],
  "doing": [],
  "done": []
}"#;
    std::fs::write(&path, initial_json).expect("write initial board");

    let mut host = boot_file(path.clone(), 96, 26);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Simulate another session modifying the file on disk.
    let external_json = r#"{
  "todo": [
    {"id": "c1", "title": "Alpha", "tag": "t1", "priority": "High", "desc": "initial"},
    {"id": "c99", "title": "External Card", "tag": "peer", "priority": "Medium", "desc": "saved by session B"}
  ],
  "doing": [],
  "done": []
}"#;
    std::fs::write(&path, external_json).expect("write external change");

    // Session A attempts to add a card and persist.
    host.handle_key(Key::Char('n')).expect("open new card");
    vt.render(&mut host);
    let title = host.find_by_test_id("input-title").expect("title");
    host.set_field_text(title, "Session A card".into())
        .expect("type title");
    let save = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save).expect("attempt save");
    vt.render(&mut host);

    let screen = vt.text(false);
    assert!(
        screen.contains("File modified externally"),
        "conflict banner shown:\n{screen}"
    );
    assert!(host.calls_mut().dirty(), "conflict leaves board dirty");

    // Verify external card was NOT clobbered.
    let on_disk = load_board_file(&path).expect("read disk board");
    assert!(
        on_disk.todo.iter().any(|c| c.title == "External Card"),
        "external card preserved on disk"
    );
    assert!(
        !on_disk.todo.iter().any(|c| c.title == "Session A card"),
        "stale overwrite aborted"
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn kanban_search_targets_only_visible_cards_and_escape_clears_retained_search() {
    let mut host = boot_demo(100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    assert_eq!(host.calls_mut().selected_id(), "c1");

    // Search for "Tidy" and press Enter to close input while retaining search.
    host.handle_key(Key::Char('/')).expect("open search");
    vt.render(&mut host);
    let search = host.find_by_test_id("search-input").expect("search input");
    host.set_field_text(search, "Tidy".into())
        .expect("enter query");
    vt.render(&mut host);
    host.handle_key(Key::Named("Enter"))
        .expect("close search input keeping query");
    vt.render(&mut host);

    let after_enter = vt.text(false);
    assert!(
        after_enter.contains("Search: \"Tidy\""),
        "retained search query stays visible after Enter:\n{after_enter}"
    );
    assert_eq!(
        host.calls_mut().selected_id(),
        "c3",
        "selection resolves to visible matching card c3, not hidden c1"
    );

    // Edit must target "Tidy backlog" (c3), NEVER hidden "Ship alpha" (c1).
    host.handle_key(Key::Char('e')).expect("edit under search");
    vt.render(&mut host);
    let edit_screen = vt.text(false);
    assert!(
        edit_screen.contains("Edit Card"),
        "editor opened:\n{edit_screen}"
    );
    assert!(
        edit_screen.contains("Tidy backlog"),
        "editor prefilled with visible card Tidy backlog:\n{edit_screen}"
    );
    assert!(
        !edit_screen.contains("Ship alpha"),
        "hidden card Ship alpha not targeted:\n{edit_screen}"
    );
    host.handle_key(Key::Char('!')).expect("append !");
    vt.render(&mut host);
    let save = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save).expect("save edit");
    vt.render(&mut host);
    assert!(
        host.calls_mut()
            .titles(0, "")
            .contains(&"Ship alpha".to_string()),
        "hidden card Ship alpha untouched after edit"
    );
    assert!(
        host.calls_mut()
            .titles(0, "")
            .contains(&"Tidy backlog!".to_string()),
        "visible card Tidy backlog updated"
    );

    // Delete must target "Tidy backlog!" (c3), NEVER hidden "Ship alpha".
    host.handle_key(Key::Char('d')).expect("ask delete");
    vt.render(&mut host);
    let del_screen = vt.text(false);
    assert!(
        del_screen.contains("Tidy backlog!"),
        "confirm names visible card:\n{del_screen}"
    );
    let del = host
        .find_by_test_id("btn-confirm-delete")
        .expect("confirm delete");
    host.press_node(del).expect("delete visible card");
    vt.render(&mut host);
    assert_eq!(
        host.calls_mut().counts()[0],
        2,
        "only Tidy backlog! deleted"
    );
    assert!(
        host.calls_mut()
            .titles(0, "")
            .contains(&"Ship alpha".to_string()),
        "hidden card Ship alpha still intact"
    );
    assert_eq!(
        host.calls_mut().selected_id(),
        "",
        "no visible cards left in Todo under search Tidy"
    );

    // With 0 visible cards in Todo, e / d / ] / [ must be safe no-ops!
    host.handle_key(Key::Char('e'))
        .expect("edit on 0 visible cards");
    vt.render(&mut host);
    assert!(
        !vt.text(false).contains("Edit Card"),
        "e must not open editor when 0 visible cards"
    );
    host.handle_key(Key::Char('d'))
        .expect("delete on 0 visible cards");
    vt.render(&mut host);
    assert!(
        !vt.text(false).contains("Delete this card?"),
        "d must not open confirm when 0 visible cards"
    );
    host.handle_key(Key::Char(']'))
        .expect("move right on 0 visible cards");
    vt.render(&mut host);
    host.handle_key(Key::Char('['))
        .expect("move left on 0 visible cards");
    vt.render(&mut host);
    assert_eq!(
        host.calls_mut().counts(),
        [2, 2, 1],
        "no hidden cards mutated or moved"
    );

    // Pressing Escape on the main screen clears the retained search.
    host.handle_key(Key::Named("Escape"))
        .expect("Escape clears retained search");
    vt.render(&mut host);
    let cleared = vt.text(false);
    assert!(
        !cleared.contains("Search: \"Tidy\""),
        "retained search bar cleared:\n{cleared}"
    );
    assert!(
        cleared.contains("Ship alpha"),
        "cards visible again after clearing search:\n{cleared}"
    );
}

#[test]
fn kanban_u64_max_id_and_dirty_ids_boot_and_allocate_safely() {
    let path = unique_board_path("u64max");
    let json = r#"{
  "todo": [
    {"id": "c18446744073709551615", "title": "Max ID card", "tag": "edge", "priority": "high", "desc": "u64 max"},
    {"id": "c1", "title": "First c1", "tag": "dup", "priority": "LOW", "desc": "first"},
    {"id": "c1", "title": "Dup c1", "tag": "dup", "priority": "unknown", "desc": "second"},
    {"id": "", "title": "Empty ID", "tag": "empty", "priority": "medium", "desc": "blank id"}
  ],
  "doing": [],
  "done": []
}"#;
    std::fs::write(&path, json).expect("write u64 max board");

    let mut host = boot_file(path.clone(), 100, 30);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    let screen = vt.text(false);
    assert!(
        screen.contains("Max ID card"),
        "u64::MAX card rendered:\n{screen}"
    );
    assert!(
        screen.contains("[H]"),
        "lowercase high normalized:\n{screen}"
    );
    assert!(
        screen.contains("[L]"),
        "uppercase LOW normalized:\n{screen}"
    );
    assert!(
        screen.contains("[M]"),
        "unknown/medium normalized:\n{screen}"
    );

    // Add a new card: must allocate a fresh unused ID without panicking.
    host.handle_key(Key::Char('n')).expect("open new card");
    vt.render(&mut host);
    let title = host.find_by_test_id("input-title").expect("title");
    host.set_field_text(title, "Fresh card".into())
        .expect("type title");
    let save = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save).expect("save fresh card");
    vt.render(&mut host);

    let stored = load_board_file(&path).expect("reload persisted board");
    assert_eq!(stored.todo.len(), 5, "all 5 cards persisted");
    let ids: std::collections::HashSet<&str> = stored.todo.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids.len(), 5, "all 5 card IDs are distinct: {ids:?}");
    assert!(
        stored.todo.iter().all(|c| !c.id.is_empty()),
        "no empty card IDs"
    );
    assert!(
        stored
            .todo
            .iter()
            .any(|c| c.id == "c18446744073709551615" && c.priority == "High"),
        "u64 max card preserved with normalized priority"
    );
    assert!(
        stored.todo.iter().any(|c| c.title == "Fresh card"),
        "fresh card saved"
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn kanban_reopening_modals_repeatedly_works_every_time() {
    let mut host = boot_demo(96, 26);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    for round in 0..3 {
        host.handle_key(Key::Char('e')).expect("open edit");
        vt.render(&mut host);
        assert!(
            vt.text(false).contains("Edit Card"),
            "edit modal round {round}:\n{}",
            vt.text(false)
        );
        host.handle_key(Key::Named("Escape")).expect("close edit");
        vt.render(&mut host);
        assert!(
            !vt.text(false).contains("Edit Card"),
            "edit closed round {round}"
        );

        host.handle_key(Key::Char('d')).expect("open confirm");
        vt.render(&mut host);
        assert!(
            vt.text(false).contains("Delete this card?"),
            "confirm modal round {round}:\n{}",
            vt.text(false)
        );
        host.handle_key(Key::Named("Escape"))
            .expect("close confirm");
        vt.render(&mut host);
        assert!(
            !vt.text(false).contains("Delete this card?"),
            "confirm closed round {round}"
        );

        host.handle_key(Key::Char('?')).expect("open help");
        vt.render(&mut host);
        assert!(
            vt.text(false).contains("Kanban Keys"),
            "help modal round {round}:\n{}",
            vt.text(false)
        );
        host.handle_key(Key::Named("Escape")).expect("close help");
        vt.render(&mut host);
        assert!(
            !vt.text(false).contains("Kanban Keys"),
            "help closed round {round}"
        );
    }
}

#[test]
fn kanban_modals_show_all_buttons_at_96x26_72x18_and_60x14() {
    for (cols, rows) in [(96, 26), (72, 18), (60, 14)] {
        let mut host = boot_demo(cols, rows);
        let mut vt = Vt::new(&host);
        vt.render(&mut host);

        if cols >= 72 {
            let main_screen = vt.text(false);
            assert!(
                main_screen.contains("Todo (3)")
                    && main_screen.contains("Doing (2)")
                    && main_screen.contains("Done (1)")
                    && main_screen.contains("Filter: All"),
                "header unclipped at {cols}x{rows}:\n{main_screen}"
            );
            assert!(
                !main_screen.contains("Viewport"),
                "no debug viewport at {cols}x{rows}:\n{main_screen}"
            );
        }

        // Editor modal: Title, Tag, Desc, Priority, Save, Cancel all visible.
        host.handle_key(Key::Char('n')).expect("open editor");
        vt.render(&mut host);
        let editor = vt.text(false);
        assert!(
            editor.contains("Title:")
                && editor.contains("Tag:")
                && editor.contains("Desc:")
                && editor.contains("Priority:")
                && editor.contains("Save")
                && editor.contains("Cancel"),
            "editor fields and buttons visible at {cols}x{rows}:\n{editor}"
        );
        host.handle_key(Key::Named("Escape")).expect("close editor");
        vt.render(&mut host);

        // Confirm modal: Delete and Cancel buttons visible.
        host.handle_key(Key::Char('d')).expect("open confirm");
        vt.render(&mut host);
        let confirm = vt.text(false);
        assert!(
            confirm.contains("Delete this card?")
                && confirm.contains("Delete")
                && confirm.contains("Cancel"),
            "confirm Delete/Cancel visible at {cols}x{rows}:\n{confirm}"
        );
        host.handle_key(Key::Named("Escape"))
            .expect("close confirm");
        vt.render(&mut host);

        // Help modal: Close button visible.
        host.handle_key(Key::Char('?')).expect("open help");
        vt.render(&mut host);
        let help = vt.text(false);
        assert!(
            help.contains("Kanban Keys") && help.contains("Close"),
            "help Close visible at {cols}x{rows}:\n{help}"
        );
    }
}

#[test]
fn kanban_whitespace_title_keeps_editor_open_and_preserves_draft() {
    let mut host = boot_demo(96, 26);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    host.handle_key(Key::Char('n')).expect("open new card");
    vt.render(&mut host);
    let title = host.find_by_test_id("input-title").expect("title");
    host.set_field_text(title, "   ".into())
        .expect("whitespace title");
    let tag = host.find_by_test_id("input-tag").expect("tag");
    host.set_field_text(tag, "ops".into()).expect("tag");
    let desc = host.find_by_test_id("input-desc").expect("desc");
    host.set_field_text(desc, "keep my draft".into())
        .expect("desc");
    let prio = host.find_by_test_id("btn-priority").expect("priority");
    host.press_node(prio).expect("cycle priority to Low");
    vt.render(&mut host);

    let save = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save)
        .expect("attempt save with blank title");
    vt.render(&mut host);

    let screen = vt.text(false);
    assert!(screen.contains("New Card"), "editor stays open:\n{screen}");
    assert!(
        screen.contains("Title is required"),
        "inline validation error shown:\n{screen}"
    );
    assert!(
        screen.contains("ops") && screen.contains("keep my draft") && screen.contains("[Low]"),
        "other draft fields preserved:\n{screen}"
    );
    assert_eq!(host.calls_mut().counts()[0], 3, "no blank card created");

    // Now enter a real title and save: preserved tag/desc/priority should land on the card.
    let title2 = host.find_by_test_id("input-title").expect("title");
    host.set_field_text(title2, "Real task".into())
        .expect("real title");
    let save2 = host.find_by_test_id("btn-save").expect("save");
    host.press_node(save2).expect("save real card");
    vt.render(&mut host);

    let done = vt.text(false);
    assert!(!done.contains("New Card"), "editor closes on valid save");
    assert!(
        done.contains("Real task") && done.contains("ops") && done.contains("keep my draft"),
        "preserved draft fields saved:\n{done}"
    );
    assert_eq!(host.calls_mut().counts()[0], 4);
}

#[test]
fn kanban_selection_scrolls_into_view_on_tall_column() {
    let path = unique_board_path("scroll12");
    let cards: Vec<String> = (1..=12)
        .map(|i| {
            format!(
                r#"{{"id":"c{i}","title":"Task {i:02}","tag":"t{i}","priority":"Medium","desc":"card number {i}"}}"#
            )
        })
        .collect();
    let json = format!(r#"{{"todo":[{}],"doing":[],"done":[]}}"#, cards.join(","));
    std::fs::write(&path, json).expect("write 12-card board");

    let mut host = boot_file(path.clone(), 96, 20);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    let top = vt.text(false);
    assert!(
        top.contains("Task 01"),
        "top card visible initially:\n{top}"
    );
    assert!(
        !top.contains("Task 12"),
        "bottom card initially below fold:\n{top}"
    );

    for _ in 0..11 {
        host.handle_key(Key::Char('j')).expect("select down");
        vt.render(&mut host);
    }
    assert_eq!(host.calls_mut().selected_id(), "c12");
    let bottom = vt.text(false);
    assert!(
        bottom.contains("Task 12"),
        "12th card scrolled into view:\n{bottom}"
    );

    for _ in 0..11 {
        host.handle_key(Key::Char('k')).expect("select up");
        vt.render(&mut host);
    }
    assert_eq!(host.calls_mut().selected_id(), "c1");
    let back_top = vt.text(false);
    assert!(
        back_top.contains("Task 01"),
        "1st card scrolled back into view:\n{back_top}"
    );

    let _ = std::fs::remove_file(&path);
}
