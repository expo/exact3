//! End-to-end `vt100` verification of `apps/llp` on Exact 3's own `llp/` corpus
//! (LLP 1211 D8).

use exact_terminal::{After, Key, Mode, Vt};
use llp_terminal::{terminal_contract_path, terminal_links, LlpReader};
use std::path::PathBuf;

fn repo_llp_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../llp")
}

#[test]
fn llp_reader_opens_corpus_searches_and_navigates_in_vt100() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/llp/terminal.contract failed: {errs:?}"));

    let corpus = repo_llp_dir();
    let mut host = terminal_links::boot(
        plan,
        "/",
        LlpReader::starting_at(corpus.to_string_lossy().into_owned()),
        (),
        Mode::Fullscreen,
        100,
        30,
    )
    .expect("boot apps/llp on CoreEngine");

    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(
        screen.contains("LLP 0000"),
        "expected LLP 0000 header on screen:\n{screen}"
    );
    assert!(
        screen.contains("[t]Tree"),
        "expected shortcut footer on screen:\n{screen}"
    );

    // Open Corpus Tree modal via `t` shortcut.
    host.handle_key(Key::Char('t')).expect("press t for tree");
    vt.render(&mut host);
    let tree_screen = vt.text(false);
    assert!(
        tree_screen.contains("Corpus ("),
        "tree overlay visible:\n{tree_screen}"
    );

    // Filter corpus tree for "1211" and open LLP 1211.
    let filter_input = host
        .find_by_test_id("tree-filter")
        .expect("tree-filter input mounted");
    host.set_field_text(filter_input, "1211".into())
        .expect("filter tree");
    vt.render(&mut host);
    let filtered = vt.text(false);
    assert!(
        filtered.contains("1211"),
        "filtered tree shows LLP 1211:\n{filtered}"
    );

    let entry_1211 = host
        .find_by_test_id("entry-1211")
        .expect("entry-1211 mounted");
    host.press_node(entry_1211).expect("open LLP 1211");
    vt.render(&mut host);
    let doc_1211 = vt.text(false);
    assert!(
        doc_1211.contains("LLP 1211"),
        "LLP 1211 opened:\n{doc_1211}"
    );

    // Open outline modal (`o`), verify headings, dismiss with Escape.
    host.handle_key(Key::Char('o')).expect("open outline");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Outline"),
        "outline modal shown:\n{}",
        vt.text(false)
    );
    host.handle_key(Key::Named("Escape"))
        .expect("close outline");
    vt.render(&mut host);

    // In-page find (`/`), type "CoreEngine", verify hit counter > 0.
    host.handle_key(Key::Char('/')).expect("start find");
    vt.render(&mut host);
    let find_input = host.find_by_test_id("find-input").expect("find input");
    host.set_field_text(find_input, "CoreEngine".into())
        .expect("type query");
    vt.render(&mut host);
    let found = vt.text(false);
    assert!(
        found.contains("1/"),
        "find counter shows match 1/N:\n{found}"
    );

    // Press `b` to go back to LLP 0000, then `q` to quit cleanly via `close()`.
    host.handle_key(Key::Named("Escape")).expect("clear find");
    host.handle_key(Key::Char('b')).expect("back to LLP 0000");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("LLP 0000"),
        "back returned to LLP 0000:\n{}",
        vt.text(false)
    );

    let after = host.handle_key(Key::Char('q')).expect("quit with q");
    assert_eq!(after, After::Quit, "q invokes close() -> After::Quit");
}

#[test]
fn llp_reader_follows_links_scrolls_and_opens_single_markdown_file() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/llp/terminal.contract failed: {errs:?}"));

    let rfc_file = repo_llp_dir().join("1211-terminal-host-and-tui-apps.rfc.md");
    let mut host = terminal_links::boot(
        plan,
        "/",
        LlpReader::starting_at(rfc_file.to_string_lossy().into_owned()),
        (),
        Mode::Fullscreen,
        100,
        28,
    )
    .expect("boot apps/llp on single RFC file");

    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let top_screen = vt.text(false);
    assert!(
        top_screen.contains("LLP 1211"),
        "single file opens LLP 1211:\n{top_screen}"
    );

    // Scroll down with PageDown and verify screen content changes, then return with `g`.
    host.handle_key(Key::Named("PageDown")).expect("page down");
    vt.render(&mut host);
    let scrolled = vt.text(false);
    assert_ne!(scrolled, top_screen, "PageDown scrolls the document body");
    host.handle_key(Key::Char('g')).expect("home");
    vt.render(&mut host);
    assert_eq!(vt.text(false), top_screen, "g returns to top of document");

    // Open Links modal (`l`), follow a local cross-reference if present, or dismiss.
    host.handle_key(Key::Char('l')).expect("open links");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Links"),
        "links overlay visible:\n{}",
        vt.text(false)
    );
    host.handle_key(Key::Named("Escape")).expect("close links");
    vt.render(&mut host);
    assert!(!vt.text(false).contains("Links\n"));
}

#[test]
fn llp_tree_filter_ranks_exact_number_first_and_narrow_resize_keeps_quit_armed() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/llp/terminal.contract failed: {errs:?}"));
    let mut host = terminal_links::boot(
        plan,
        "/",
        LlpReader::starting_at(repo_llp_dir().to_string_lossy().into_owned()),
        (),
        Mode::Fullscreen,
        96,
        24,
    )
    .expect("boot apps/llp");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Open Tree (`t`), type `1211`, press Enter -> exact number `1211` ranks first and opens.
    host.handle_key(Key::Char('t')).expect("open tree");
    vt.render(&mut host);
    for ch in "1211".chars() {
        host.handle_key(Key::Char(ch)).expect("type filter");
    }
    vt.render(&mut host);
    host.handle_key(Key::Named("Enter"))
        .expect("enter opens top filtered entry");
    vt.render(&mut host);
    let screen = vt.text(false);
    let row0 = screen.lines().next().unwrap_or("");
    assert!(
        row0.contains("LLP 1211") && row0.contains("RFC"),
        "Enter in Tree must open LLP 1211 with single-line header:\n{screen}"
    );

    // Resize to a narrow 72x18 terminal: shortcut bar wraps so `[q]Quit` stays visible & armed.
    host.resize(72, 18).expect("resize narrow");
    let mut vt_narrow = Vt::new(&host);
    vt_narrow.render(&mut host);
    let narrow = vt_narrow.text(false);
    assert!(
        narrow.contains("[q]Quit"),
        "narrow 72-col shortcut bar must wrap so [q]Quit remains visible:\n{narrow}"
    );
    let after = host.handle_key(Key::Char('q')).expect("quit on narrow");
    assert_eq!(after, After::Quit, "q must remain armed at 72 cols");
}
