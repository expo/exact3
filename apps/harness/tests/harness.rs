//! End-to-end `vt100` regression suite for `apps/harness` inline scrollback,
//! synchronous `exactSurface("terminal")` retirement, post-flush arming, and
//! modals (LLP 1211 D6–D7; LLP 1101.002 regressions).

use exact_terminal::{CallHandler, Key, Mode, Vt};
use harness_terminal::{
    terminal_contract_path, terminal_links, HarnessData, Options, INLINE_ENTRIES,
};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

fn submit_prompt(host: &mut terminal_links::TerminalHost<HarnessData, ()>, text: &str) {
    let prompt = host
        .find_by_test_id("prompt")
        .expect("prompt input mounted");
    host.set_field_text(prompt, text.to_string())
        .expect("type prompt");
    let send = host.find_by_test_id("btn-send").expect("btn-send mounted");
    host.press_node(send).expect("press send");
}

#[test]
fn inline_scrollback_retires_settled_entries_and_handles_stress_burst() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/harness/terminal.contract failed: {errs:?}"));

    let data = HarnessData::new(Options::offline(None));
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 90, 20)
        .expect("boot harness inline");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Banner is settled and printed into scrollback; synchronous retirement clears it.
    assert!(
        vt.text(true).contains("Exact Harness"),
        "banner printed:\n{}",
        vt.text(true)
    );
    assert!(
        data.retired_count() >= 1,
        "banner retired synchronously via exactSurface(\"terminal\").printed"
    );

    // Emit a burst of 80 settled entries (taller than screen and > INLINE_ENTRIES).
    submit_prompt(&mut host, "/stress 80");
    // Mounted transcript stays bounded at <= INLINE_ENTRIES while draining through scrollback.
    for _ in 0..8 {
        assert!(
            host.transcript().len() <= INLINE_ENTRIES,
            "mounted inline transcript exceeded INLINE_ENTRIES ({})",
            host.transcript().len()
        );
        vt.render(&mut host);
        if data.entry_count() == 0 {
            break;
        }
    }

    let full = vt.text(true);
    assert!(
        full.contains("stress line 0001"),
        "first burst line in scrollback:\n{full}"
    );
    assert!(
        full.contains("stress line 0080"),
        "last burst line in scrollback:\n{full}"
    );
    assert!(
        data.retired_count() >= 81,
        "expected >= 81 retired entries, got {}",
        data.retired_count()
    );
    assert_eq!(
        data.entry_count(),
        0,
        "all settled burst entries retired cleanly"
    );
    assert_eq!(vt.unanswered(), 0);
}

#[test]
fn clear_resets_screen_without_erasing_prior_shell_scrollback() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/harness/terminal.contract failed: {errs:?}"));

    let data = HarnessData::new(Options::offline(None));
    let mut host = terminal_links::boot(plan, "/", data, (), Mode::Inline, 80, 16)
        .expect("boot harness inline");
    let mut vt = Vt::new(&host);

    // Simulate pre-existing shell output already scrolled into scrollback before harness started.
    for i in 1..=20 {
        vt.feed(&format!("prior-shell-history-{i:02}\r\n"));
    }
    vt.render(&mut host);

    submit_prompt(&mut host, "hello before clear");
    vt.render(&mut host);
    assert!(vt.text(true).contains("hello before clear"));

    // `/clear` mounts a fresh `role="log"` epoch and clears only the visible screen.
    submit_prompt(&mut host, "/clear");
    vt.render(&mut host);

    let all = vt.text(true);
    assert!(
        all.contains("prior-shell-history-01"),
        "prior shell scrollback must survive /clear:\n{all}"
    );
    let visible = vt.text(false);
    assert!(
        !visible.contains("hello before clear"),
        "visible screen cleared on /clear:\n{visible}"
    );
}

#[test]
fn typed_ahead_key_cannot_approve_unshown_tool_prompt() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/harness/terminal.contract failed: {errs:?}"));

    let data = HarnessData::new(Options::offline(None));
    let mut host = terminal_links::boot(plan, "/", data, (), Mode::Inline, 90, 22)
        .expect("boot harness inline");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Trigger a tool approval without flushing the approval frame yet.
    submit_prompt(&mut host, "run ls -la");
    // Approval node exists in snapshot, but has NOT been flushed to screen yet!
    let yes_node = host
        .find_by_test_id("approve-yes")
        .expect("approve-yes mounted");
    assert!(
        !host.is_armed(yes_node),
        "unflushed approval control must not be armed"
    );

    // Typed-ahead '1' before frame flush MUST NOT approve the unshown prompt.
    host.handle_key(Key::Char('1')).expect("typed-ahead 1");
    assert!(
        host.find_by_test_id("approve-yes").is_some(),
        "typed-ahead '1' must not dismiss unshown approval prompt"
    );

    // Now render/flush the approval frame so the user actually sees it.
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Allow Bash to run?"),
        "approval visible on screen:\n{}",
        vt.text(false)
    );
    assert!(
        host.is_armed(yes_node),
        "approval control is armed after flush"
    );

    // Pressing '1' AFTER flush approves the tool and settles the reply.
    host.handle_key(Key::Char('1'))
        .expect("press 1 after flush");
    vt.render(&mut host);
    let full = vt.text(true);
    assert!(
        full.contains("Completed") && full.contains("ls -la"),
        "tool completed after post-flush approval:\n{full}"
    );
}

#[test]
fn model_dialog_inline_anchors_downward_answers_cursor_query_and_preserves_turn_attribution() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/harness/terminal.contract failed: {errs:?}"));

    let data = HarnessData::new(Options::offline(None));
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 90, 24)
        .expect("boot harness inline");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Start a tool turn under `mock`.
    submit_prompt(&mut host, "run echo attr-test");
    vt.render(&mut host);

    // Open `/model` via Ctrl+O while the turn is active, verify ESC[6n answered (`unanswered == 0`).
    host.handle_key(Key::Ctrl('o')).expect("open models modal");
    vt.render(&mut host);
    assert_eq!(
        vt.unanswered(),
        0,
        "inline ESC[6n cursor query must be answered"
    );
    assert!(
        vt.text(false).contains("Choose a model"),
        "model dialog visible:\n{}",
        vt.text(false)
    );

    // Switch active model to `mock-fast`.
    let fast_btn = host
        .find_by_test_id("model-mock-fast")
        .expect("model-mock-fast mounted");
    host.press_node(fast_btn).expect("pick mock-fast");
    vt.render(&mut host);
    assert_eq!(data.active_model(), "mock-fast");

    // Approve the in-flight tool turn and verify it keeps `"mock"` (the model it started with!).
    host.handle_key(Key::Char('1')).expect("approve tool");
    vt.render(&mut host);
    let full = vt.text(true);
    assert!(
        full.contains("Completed") && full.contains("mock"),
        "in-flight turn preserves original model attribution:\n{full}"
    );
    assert!(
        !full.contains("on mock-fast"),
        "in-flight turn must not be re-attributed to mock-fast:\n{full}"
    );
}

#[test]
fn key_dialog_masks_password_saves_0600_and_drops_draft_on_escape_cancel() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/harness/terminal.contract failed: {errs:?}"));

    let dir = std::env::temp_dir().join(format!("exact3-harness-keys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let data = HarnessData::new(Options::offline(Some(dir.clone())));
    let mut host = terminal_links::boot(plan, "/", data, (), Mode::Inline, 90, 24)
        .expect("boot harness inline");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Open `/key`, type a secret, verify it is masked on screen, then cancel with Escape.
    submit_prompt(&mut host, "/key");
    vt.render(&mut host);
    assert!(vt.text(false).contains("Add an API key"));

    let key_input = host
        .find_by_test_id("key-input")
        .expect("key-input mounted");
    host.set_field_text(key_input, "sk-ant-secret-123456".into())
        .expect("type secret");
    vt.render(&mut host);
    let masked_screen = vt.text(false);
    assert!(
        !masked_screen.contains("sk-ant-secret-123456"),
        "password field must never expose plaintext key on screen:\n{masked_screen}"
    );
    assert!(
        masked_screen.contains("••••"),
        "password field shows bullet mask:\n{masked_screen}"
    );

    // Escape cancels the dialog and runs `cancel=dropKey` clearing draft.
    host.handle_key(Key::Named("Escape"))
        .expect("cancel keys modal");
    vt.render(&mut host);

    // Reopen `/key`: select Anthropic, enter key, save -> mode 0600 file on disk.
    submit_prompt(&mut host, "/key");
    vt.render(&mut host);
    let ant_btn = host
        .find_by_test_id("key-anthropic")
        .expect("key-anthropic mounted");
    host.press_node(ant_btn).expect("select anthropic");
    let key_input = host.find_by_test_id("key-input").expect("key-input");
    host.set_field_text(key_input, "sk-ant-saved-999999".into())
        .expect("type saved key");
    let save_btn = host.find_by_test_id("key-save").expect("key-save");
    host.press_node(save_btn).expect("save key");
    vt.render(&mut host);

    let key_file = dir.join("keys");
    let contents = std::fs::read_to_string(&key_file).expect("keys file written");
    assert!(contents.contains("ANTHROPIC_API_KEY=sk-ant-saved-999999"));
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(&key_file)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "keys file must be mode 0600");
    }
    // Transcript never contains the secret.
    assert!(!vt.text(true).contains("sk-ant-saved-999999"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settled_entry_prints_cleanly_while_modal_is_open_and_resize_reanchors() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/harness/terminal.contract failed: {errs:?}"));

    let data = HarnessData::new(Options::offline(None));
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 90, 24)
        .expect("boot harness inline");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Open `/model` dialog.
    host.handle_key(Key::Ctrl('o')).expect("open model dialog");
    vt.render(&mut host);
    assert!(vt.text(false).contains("Choose a model"));

    // While modal is open, a background settled entry arrives and wakes via `bump_seq`.
    data.push_background_notice("background-settled-under-modal");
    assert!(host.calls_mut().poll_changed());
    host.bump_seq().expect("bump seq");
    assert_eq!(
        host.transcript().len(),
        1,
        "transcript should have 1 new settled entry before render (entries={})",
        data.entry_count()
    );
    vt.render(&mut host);
    assert!(
        vt.text(true).contains("background-settled-under-modal"),
        "settled entry printed before resize:\n{}",
        vt.text(true)
    );

    // Resize while modal is open and verify clean re-anchor with unanswered == 0.
    host.resize(76, 20).expect("resize inline");
    vt.render(&mut host);
    assert_eq!(vt.unanswered(), 0);
    assert!(
        vt.text(true).contains("background-settled-under-modal"),
        "settled entry printed cleanly while modal was open:\n{}",
        vt.text(true)
    );
    assert!(
        vt.text(false).contains("Choose a model"),
        "modal remains visible after resize:\n{}",
        vt.text(false)
    );
}

#[test]
fn interactive_backspace_del_and_enter_submit_prompt_in_light_and_dark_themes() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/harness/terminal.contract failed: {errs:?}"));

    let data = HarnessData::new(Options::offline(None));
    let mut host = terminal_links::boot(plan, "/", data, (), Mode::Inline, 90, 20)
        .expect("boot harness inline");
    // Exercise light theme rendering as well.
    host.dark = false;
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Feed raw terminal bytes including 0x7f (DEL / macOS Backspace) and '\r' (Enter).
    let mut decoder = exact_terminal::Decoder::new();
    let events = decoder.feed(b"hellox\x7f\r");
    assert_eq!(
        events,
        vec![
            exact_terminal::TermInput::Key(Key::Char('h')),
            exact_terminal::TermInput::Key(Key::Char('e')),
            exact_terminal::TermInput::Key(Key::Char('l')),
            exact_terminal::TermInput::Key(Key::Char('l')),
            exact_terminal::TermInput::Key(Key::Char('o')),
            exact_terminal::TermInput::Key(Key::Char('x')),
            exact_terminal::TermInput::Key(Key::Named("Backspace")),
            exact_terminal::TermInput::Key(Key::Named("Enter")),
        ]
    );
    for ev in events {
        if let exact_terminal::TermInput::Key(k) = ev {
            host.handle_key(k).expect("handle key");
        }
    }
    vt.render(&mut host);
    let full = vt.text(true);
    assert!(
        full.contains("Answered hello on mock"),
        "Backspace (0x7f) + Enter should submit 'hello':\n{full}"
    );
    // Prompt input should be cleared after submitting.
    let visible = vt.text(false);
    assert!(
        visible.contains("Ask anything, or / for commands"),
        "prompt placeholder restored after Enter submit:\n{visible}"
    );

    // Tab completion: type `/h`, press Tab -> completes `/help` while staying focused on
    // prompt (never locking up), then Enter runs `/help`!
    for ev in decoder.feed(b"/h\t") {
        if let exact_terminal::TermInput::Key(k) = ev {
            host.handle_key(k).expect("handle tab complete");
        }
    }
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("/help"),
        "Tab completed /h to /help:\n{}",
        vt.text(false)
    );
    // Keep typing / pressing Enter works immediately (focus stayed on prompt).
    host.handle_key(Key::Named("Enter"))
        .expect("submit completed /help");
    vt.render(&mut host);
    assert!(
        vt.text(true).contains("show commands"),
        "Enter ran Tab-completed /help:\n{}",
        vt.text(true)
    );

    // Pressing Tab with empty prompt stays responsive and doesn't lock up typing.
    host.handle_key(Key::Named("Tab")).expect("tab on empty");
    for ev in decoder.feed(b"after-tab\r") {
        if let exact_terminal::TermInput::Key(k) = ev {
            host.handle_key(k).expect("type after tab");
        }
    }
    vt.render(&mut host);
    assert!(
        vt.text(true).contains("Answered after-tab on mock"),
        "prompt remains responsive after Tab:\n{}",
        vt.text(true)
    );
}

#[test]
fn harness_border_box_right_edge_and_modal_arrow_navigation() {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/harness/terminal.contract failed: {errs:?}"));
    let mut host = terminal_links::boot(
        plan,
        "/",
        HarnessData::new(Options::offline(None)),
        (),
        Mode::Inline,
        96,
        26,
    )
    .expect("boot inline harness");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    vt.render(&mut host);

    let screen = vt.text(false);
    let lines: Vec<&str> = screen.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.ends_with('┐') && l.chars().count() == 96),
        "banner right border must land cleanly at column 96 (border-box):\n{screen}"
    );
    assert!(
        lines.iter().any(|l| l.contains("Send") && l.ends_with('│')),
        "prompt Send label and right border must remain unclipped:\n{screen}"
    );
    assert!(
        lines.iter().any(|l| l.contains("retired 1")),
        "footer retired count must remain unclipped:\n{screen}"
    );

    let doc_rows_closed = host.document_rows();
    // Open /model with Ctrl-O; dialog children must not inflate `document_rows()`.
    host.handle_key(Key::Ctrl('o')).expect("open /model");
    vt.render(&mut host);
    assert_eq!(
        host.document_rows(),
        doc_rows_closed,
        "open modal dialog children must not inflate inline document_rows"
    );
    assert!(
        vt.text(false).contains("Choose a model"),
        "/model modal visible:\n{}",
        vt.text(false)
    );

    // ArrowDown moves focus from mock -> mock-fast, Enter selects and closes.
    host.handle_key(Key::Named("ArrowDown"))
        .expect("arrow down in /model");
    host.handle_key(Key::Named("Enter"))
        .expect("enter selects mock-fast");
    vt.render(&mut host);
    let after = vt.text(false);
    assert!(
        !after.contains("Choose a model") && after.contains("mock-fast (mock)"),
        "ArrowDown + Enter in /model should switch model to mock-fast:\n{after}"
    );
}
