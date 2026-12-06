//! End-to-end `Vt` regression suite for `apps/tui-log` inline scrollback
//! retirement, slash-command completion, level filtering, the inspector modal,
//! fullscreen boot, file ingestion, and clean exit.

use exact_terminal::{CallHandler, Decoder, Key, Mode, TermInput, Vt};
use tui_log::{terminal_contract_path, terminal_links, LogData, Options, INLINE_LOG};

fn boot_inline(
    data: &LogData,
    cols: usize,
    rows: usize,
) -> terminal_links::TerminalHost<LogData, ()> {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/tui-log/terminal.contract failed: {errs:?}"));
    terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, cols, rows)
        .expect("boot inline tui-log")
}

fn boot_fullscreen(
    data: &LogData,
    cols: usize,
    rows: usize,
) -> terminal_links::TerminalHost<LogData, ()> {
    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .unwrap_or_else(|errs| panic!("compile apps/tui-log/terminal.contract failed: {errs:?}"));
    terminal_links::boot(plan, "/", data.clone(), (), Mode::Fullscreen, cols, rows)
        .expect("boot fullscreen tui-log")
}

fn submit_prompt(host: &mut terminal_links::TerminalHost<LogData, ()>, text: &str) {
    let prompt = host
        .find_by_test_id("prompt")
        .expect("prompt input mounted");
    host.set_field_text(prompt, text.to_string())
        .expect("type prompt");
    let send = host.find_by_test_id("btn-send").expect("btn-send mounted");
    host.press_node(send).expect("press send");
}

fn drain(host: &mut terminal_links::TerminalHost<LogData, ()>, vt: &mut Vt, data: &LogData) {
    for _ in 0..8 {
        assert!(
            host.transcript().len() <= INLINE_LOG,
            "mounted inline transcript exceeded INLINE_LOG ({})",
            host.transcript().len()
        );
        vt.render(host);
        if data.entry_count() == 0 {
            break;
        }
    }
}

fn type_bytes(host: &mut terminal_links::TerminalHost<LogData, ()>, bytes: &[u8]) {
    let mut decoder = Decoder::new();
    for ev in decoder.feed(bytes) {
        if let TermInput::Key(k) = ev {
            host.handle_key(k).expect("handle typed key");
        }
    }
}

#[test]
fn inline_burst_retires_cleanly_without_duplicating_lines() {
    let data = LogData::new(Options::default());
    let mut host = boot_inline(&data, 90, 20);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "/burst 25");
    drain(&mut host, &mut vt, &data);

    let full = vt.text(true);
    assert!(full.contains("#0001"), "first burst line printed:\n{full}");
    assert!(full.contains("#0025"), "last burst line printed:\n{full}");
    assert!(full.contains("req-0025"), "payload detail printed:\n{full}");
    assert_eq!(
        full.matches("#0013").count(),
        1,
        "each settled line prints exactly once:\n{full}"
    );
    assert_eq!(data.retired_count(), 25);
    assert_eq!(data.entry_count(), 0);
    assert_eq!(data.counts().iter().sum::<u64>(), 25);
    assert_eq!(vt.unanswered(), 0);
}

#[test]
fn clear_preserves_prior_shell_scrollback() {
    let data = LogData::new(Options::default());
    let mut host = boot_inline(&data, 80, 16);
    let mut vt = Vt::new(&host);

    // Simulate pre-existing shell output already scrolled into scrollback.
    for i in 1..=20 {
        vt.feed(&format!("prior-shell-history-{i:02}\r\n"));
    }
    vt.render(&mut host);

    submit_prompt(&mut host, "/burst 3");
    vt.render(&mut host);
    assert!(vt.text(true).contains("#0003"));

    // `/clear` mounts a fresh `role="log"` epoch and clears only the visible screen.
    submit_prompt(&mut host, "/clear");
    vt.render(&mut host);
    assert_eq!(data.epoch(), 2);

    let all = vt.text(true);
    assert!(
        all.contains("prior-shell-history-01"),
        "prior shell scrollback must survive /clear:\n{all}"
    );
    let visible = vt.text(false);
    assert!(
        !visible.contains("#0003"),
        "visible screen cleared on /clear:\n{visible}"
    );
}

#[test]
fn slash_tab_completion_backspace_and_level_filter() {
    let data = LogData::new(Options::default());
    let mut host = boot_inline(&data, 90, 20);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Backspace edits the draft cleanly: "hello" minus two is "hel",
    // submitted as a plain-text filter on Enter.
    type_bytes(&mut host, b"hello\x7f\x7f\r");
    vt.render(&mut host);
    assert_eq!(data.filter(), "hel");
    assert!(vt.text(false).contains("hel"));
    submit_prompt(&mut host, "/filter");
    vt.render(&mut host);
    assert_eq!(data.filter(), "");

    // Tab completes "/l" to "/level " (trailing space: it takes an argument).
    let prompt = host.find_by_test_id("prompt").expect("prompt mounted");
    host.set_field_text(prompt, "/l".to_string())
        .expect("type /l");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("set minimum level"),
        "completion menu offers /level:\n{}",
        vt.text(false)
    );
    host.handle_key(Key::Named("Tab")).expect("tab complete");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("/level "),
        "Tab completed /l to /level with arg space:\n{}",
        vt.text(false)
    );

    // Typing the argument and pressing Enter sets the minimum level.
    type_bytes(&mut host, b"warn\r");
    vt.render(&mut host);
    assert_eq!(data.min_level(), "warn");
    let visible = vt.text(false);
    assert!(
        visible.contains("inline · warn"),
        "status shows lowercase warn:\n{visible}"
    );
    assert!(
        visible.contains("● WARN"),
        "warn radio indicator filled:\n{visible}"
    );

    // With the filter active only WARN+ entries buffer and reach scrollback.
    submit_prompt(&mut host, "/burst 20");
    drain(&mut host, &mut vt, &data);
    assert_eq!(data.counts(), [4, 10, 4, 2]);
    assert_eq!(data.retired_count(), 6);
    assert_eq!(data.entry_count(), 0);
    let full = vt.text(true);
    assert!(full.contains("WARN"), "warn lines printed:\n{full}");
    assert!(full.contains("ERROR"), "error lines printed:\n{full}");
    assert!(full.contains("#0007"), "warn marker printed:\n{full}");
    assert!(full.contains("#0009"), "error marker printed:\n{full}");
    assert!(
        !full.contains("#0003"),
        "info marker #0003 must stay filtered out:\n{full}"
    );
}

#[test]
fn inspect_modal_anchors_downward_and_pins_detail() {
    let data = LogData::new(Options::default());
    let mut host = boot_inline(&data, 90, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "/burst 10");
    drain(&mut host, &mut vt, &data);
    assert_eq!(data.retired_count(), 10);

    // Inspector lists retired history, so it stays populated after draining.
    submit_prompt(&mut host, "/inspect");
    vt.render(&mut host);
    assert_eq!(
        vt.unanswered(),
        0,
        "inline ESC[6n cursor query must be answered with modal open"
    );
    let visible = vt.text(false);
    assert!(visible.contains("Inspector"), "dialog visible:\n{visible}");
    assert!(
        visible.contains("latency_ms"),
        "payload details listed:\n{visible}"
    );

    // ArrowDown steps focus, Enter pins the focused entry's full detail.
    host.handle_key(Key::Named("ArrowDown"))
        .expect("arrow down in inspector");
    vt.render(&mut host);
    host.handle_key(Key::Named("Enter"))
        .expect("enter pins entry");
    vt.render(&mut host);
    let pinned = vt.text(false);
    assert!(
        pinned.contains("Pinned entry"),
        "Enter pins full detail:\n{pinned}"
    );
    assert!(pinned.contains("req-"), "pinned payload shown:\n{pinned}");

    // Esc dismisses the dialog cleanly.
    host.handle_key(Key::Named("Escape"))
        .expect("esc closes inspector");
    vt.render(&mut host);
    assert!(
        !vt.text(false).contains("Inspector"),
        "dialog dismissed:\n{}",
        vt.text(false)
    );
}

#[test]
fn fullscreen_mode_boots_and_renders() {
    let data = LogData::new(Options::default());
    let mut host = boot_fullscreen(&data, 90, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    let visible = vt.text(false);
    assert!(visible.contains("fullscreen"), "mode shown:\n{visible}");
    assert!(visible.contains("ALL"), "level bar shown:\n{visible}");
    assert!(visible.contains("LIVE"), "live indicator shown:\n{visible}");

    submit_prompt(&mut host, "/burst 5");
    vt.render(&mut host);
    // Scroll the viewport down to the live tail.
    host.scroll_primary(1e12);
    vt.render(&mut host);
    assert_eq!(data.entry_count(), 5);
    assert_eq!(data.retired_count(), 0);
    assert!(vt.text(false).contains("#0005"));
}

#[test]
fn reads_jsonl_file_with_structured_fields() {
    let dir = std::env::temp_dir().join(format!("tui-log-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("sample.jsonl");
    std::fs::write(
        &path,
        "{\"timestamp\":\"2024-01-01T00:00:01Z\",\"level\":\"info\",\"service\":\"api\",\"message\":\"server started\",\"port\":8080}\n\
         {\"level\":\"error\",\"service\":\"db\",\"msg\":\"connection refused\",\"code\":\"ECONNREFUSED\"}\n\
         {\"message\":\"plain minimal\"}\n",
    )
    .expect("write jsonl");

    let data = LogData::new(Options::file(path.clone()));
    assert!(data.source().contains("sample.jsonl"));
    let mut host = boot_inline(&data, 90, 20);
    let mut vt = Vt::new(&host);
    drain(&mut host, &mut vt, &data);

    let full = vt.text(true);
    assert!(full.contains("server started"), "json message:\n{full}");
    assert!(full.contains("connection refused"), "msg alias:\n{full}");
    assert!(full.contains("plain minimal"), "minimal line:\n{full}");
    assert!(full.contains("8080"), "payload field detail:\n{full}");
    assert!(full.contains("ECONNREFUSED"), "rest-object detail:\n{full}");
    assert!(full.contains("ERROR"), "error badge:\n{full}");
    assert_eq!(data.retired_count(), 3);
    assert_eq!(data.entry_count(), 0);
    assert_eq!(data.counts(), [0, 2, 0, 1]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reads_plain_log_file() {
    let dir = std::env::temp_dir().join(format!("tui-log-plain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("sample.log");
    std::fs::write(&path, "boot complete\nlistening on :8080\n").expect("write log");

    let data = LogData::new(Options::file(path));
    let mut host = boot_inline(&data, 90, 20);
    let mut vt = Vt::new(&host);
    drain(&mut host, &mut vt, &data);

    let full = vt.text(true);
    assert!(full.contains("boot complete"), "plain line:\n{full}");
    assert!(full.contains("listening on :8080"), "plain line:\n{full}");
    assert_eq!(data.retired_count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quit_and_ctrl_c_exit_cleanly() {
    let data = LogData::new(Options::default());
    let mut host = boot_inline(&data, 90, 20);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "/quit");
    assert!(host.closed, "/quit exits via close()");

    // Ctrl-C clears a non-empty draft, then exits when the draft is empty.
    let data = LogData::new(Options::default());
    let mut host = boot_inline(&data, 90, 20);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    host.handle_key(Key::Char('a')).expect("type a");
    host.handle_key(Key::Char('b')).expect("type b");
    host.handle_key(Key::Ctrl('c'))
        .expect("ctrl-c clears draft");
    assert!(!host.closed, "ctrl-c with draft clears instead of exiting");
    host.handle_key(Key::Ctrl('c')).expect("ctrl-c exits");
    assert!(host.closed, "ctrl-c on empty draft exits");
    vt.render(&mut host);
    let _ = host.calls_mut().poll_changed();
}

#[test]
fn non_destructive_filtering_restores_all_entries_on_relax() {
    let dir = std::env::temp_dir().join(format!("tui-log-filter-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("ninety.jsonl");
    let mut content = String::new();
    for i in 1..=90 {
        let lvl = if i % 2 == 0 { "error" } else { "info" };
        content.push_str(&format!(
            "{{\"level\":\"{lvl}\",\"service\":\"svc\",\"message\":\"record-{i:03}\"}}\n"
        ));
    }
    std::fs::write(&path, content).expect("write 90 jsonl lines");

    let data = LogData::new(Options::file(path));
    let mut host = boot_fullscreen(&data, 90, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    assert_eq!(data.matched_count(), 90);
    assert_eq!(data.entry_count(), 90);

    // Narrow to error: 45 of 90 match.
    submit_prompt(&mut host, "/level error");
    vt.render(&mut host);
    assert_eq!(data.matched_count(), 45);
    assert_eq!(data.entry_count(), 45);
    assert!(vt.text(false).contains("match 45"));

    // Relax back to all: all 90 records are restored non-destructively.
    submit_prompt(&mut host, "/level all");
    vt.render(&mut host);
    assert_eq!(data.matched_count(), 90);
    assert_eq!(data.entry_count(), 90);
    assert!(vt.text(false).contains("match 90"));

    // Filter to zero matches, then clear filter to restore all 90.
    submit_prompt(&mut host, "/filter NOMATCH");
    vt.render(&mut host);
    assert_eq!(data.matched_count(), 0);
    assert!(vt.text(false).contains("match 0"));

    submit_prompt(&mut host, "/filter");
    vt.render(&mut host);
    assert_eq!(data.matched_count(), 90);
    assert!(vt.text(false).contains("match 90"));
    assert!(vt.text(false).contains("record-090"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn level_warn_fills_indicator_and_click_keeps_prompt_focus() {
    let data = LogData::new(Options::default());
    let mut host = boot_fullscreen(&data, 90, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "/level warn");
    vt.render(&mut host);
    let visible = vt.text(false);
    assert!(
        visible.contains("● WARN"),
        "active warn radio indicator filled:\n{visible}"
    );
    assert!(
        visible.contains("○ ALL"),
        "inactive all radio indicator unfilled:\n{visible}"
    );

    // Clicking a level button in fullscreen mode returns focus to the prompt.
    let err_btn = host
        .find_by_test_id("level-error")
        .expect("level-error mounted");
    host.press_node(err_btn).expect("press level-error");
    vt.render(&mut host);
    let after_click = vt.text(false);
    assert!(
        after_click.contains("● ERROR"),
        "clicking level-error fills ● ERROR:\n{after_click}"
    );
    let prompt = host.find_by_test_id("prompt").expect("prompt mounted");
    assert_eq!(
        host.focused(),
        Some(prompt),
        "focus returns to prompt after level click"
    );

    // Typing and Ctrl-C continue working immediately on the prompt.
    host.handle_key(Key::Char('x')).expect("type x");
    host.handle_key(Key::Ctrl('c'))
        .expect("ctrl-c clears draft");
    assert!(!host.closed, "first ctrl-c clears draft");
    host.handle_key(Key::Ctrl('c'))
        .expect("second ctrl-c exits");
    assert!(host.closed, "second ctrl-c exits cleanly");
}

#[test]
fn fullscreen_shows_tail_on_boot_after_burst_and_scrolls_with_keys() {
    let dir = std::env::temp_dir().join(format!("tui-log-scroll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("tail.jsonl");
    let mut content = String::new();
    for i in 1..=90 {
        content.push_str(&format!(
            "{{\"level\":\"info\",\"service\":\"api\",\"message\":\"line-{i:04}\"}}\n"
        ));
    }
    std::fs::write(&path, content).expect("write tail.jsonl");

    let data = LogData::new(Options::file(path));
    let mut host = boot_fullscreen(&data, 90, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Tail is immediately visible on boot without any manual scroll call.
    let boot_view = vt.text(false);
    assert!(
        boot_view.contains("line-0090"),
        "newest entry visible right after fullscreen boot:\n{boot_view}"
    );

    // `/burst 40` immediately shows the newest burst entry at the tail.
    submit_prompt(&mut host, "/burst 40");
    vt.render(&mut host);
    let burst_view = vt.text(false);
    assert!(
        burst_view.contains("#0040"),
        "newest burst entry visible without scroll_primary:\n{burst_view}"
    );

    // PageUp scrolls back into older entries; PageDown returns to the tail.
    host.handle_key(Key::Named("PageUp"))
        .expect("page up in fullscreen");
    vt.render(&mut host);
    let scrolled_up = vt.text(false);
    assert!(
        !scrolled_up.contains("#0040"),
        "PageUp scrolled away from #0040:\n{scrolled_up}"
    );

    host.handle_key(Key::Named("PageDown"))
        .expect("page down in fullscreen");
    vt.render(&mut host);
    let scrolled_down = vt.text(false);
    assert!(
        scrolled_down.contains("#0040"),
        "PageDown returned to #0040:\n{scrolled_down}"
    );

    // ArrowUp / ArrowDown scroll when completions menu is not open.
    host.handle_key(Key::Named("ArrowUp"))
        .expect("arrow up scrolls one entry");
    vt.render(&mut host);
    let arrow_up = vt.text(false);
    assert!(
        !arrow_up.contains("#0040"),
        "ArrowUp scrolled up from tail:\n{arrow_up}"
    );
    host.handle_key(Key::Named("ArrowDown"))
        .expect("arrow down returns to tail");
    vt.render(&mut host);
    assert!(vt.text(false).contains("#0040"));

    // Control+u / Control+g scroll up and jump straight back to tail.
    host.handle_key(Key::Ctrl('u')).expect("ctrl-u scroll up");
    vt.render(&mut host);
    assert!(!vt.text(false).contains("#0040"));
    host.handle_key(Key::Ctrl('g'))
        .expect("ctrl-g jump to tail");
    vt.render(&mut host);
    assert!(vt.text(false).contains("#0040"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_backed_session_tails_appended_jsonl_lines_incrementally() {
    use std::io::Write;

    let dir = std::env::temp_dir().join(format!("tui-log-append-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("live.jsonl");
    std::fs::write(
        &path,
        "{\"level\":\"info\",\"service\":\"api\",\"message\":\"initial-one\"}\n",
    )
    .expect("write initial");

    let data = LogData::new(Options::file(path.clone()));
    data.set_auto_tick(false);
    let mut host = boot_fullscreen(&data, 90, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    assert!(vt.text(false).contains("initial-one"));
    assert!(
        !host.calls_mut().poll_changed(),
        "no change before file grows"
    );

    // Partial trailing line without newline must not be ingested prematurely.
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open append");
        f.write_all(b"{\"level\":\"error\",\"service\":\"db\",\"message\":\"tail-")
            .expect("write partial");
        f.flush().expect("flush partial");
    }
    assert!(
        !host.calls_mut().poll_changed(),
        "partial trailing line waits for newline"
    );

    // Completing the line triggers poll_changed() and shows the new entry live.
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open append");
        f.write_all(b"appended\"}\n").expect("finish line");
        f.flush().expect("flush complete");
    }
    assert!(
        host.calls_mut().poll_changed(),
        "completed appended line detected"
    );
    host.bump_seq().expect("bump seq after file append");
    vt.render(&mut host);
    let after = vt.text(false);
    assert!(
        after.contains("tail-appended"),
        "appended JSONL entry visible automatically:\n{after}"
    );
    assert_eq!(data.matched_count(), 2);

    // Paused session ignores appends until resumed.
    submit_prompt(&mut host, "/pause");
    vt.render(&mut host);
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open append");
        f.write_all(b"{\"level\":\"warn\",\"service\":\"cache\",\"message\":\"while-paused\"}\n")
            .expect("write while paused");
        f.flush().expect("flush while paused");
    }
    assert!(!host.calls_mut().poll_changed(), "paused holds tailing");
    submit_prompt(&mut host, "/pause");
    vt.render(&mut host);
    assert!(
        host.calls_mut().poll_changed(),
        "resume picks up appended line"
    );
    host.bump_seq().expect("bump seq after resume");
    vt.render(&mut host);
    assert!(vt.text(false).contains("while-paused"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inline_match_count_agrees_with_inspector_after_retirement() {
    let data = LogData::new(Options::default());
    let mut host = boot_inline(&data, 90, 24);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "/burst 15");
    drain(&mut host, &mut vt, &data);
    vt.render(&mut host);
    assert_eq!(data.retired_count(), 15);
    assert_eq!(data.entry_count(), 0);
    assert_eq!(data.matched_count(), 15);
    let visible = vt.text(false);
    assert!(
        visible.contains("match 15 · retired 15"),
        "inline matchCount reflects retained history after retirement:\n{visible}"
    );

    // Narrow to error: matchCount drops to 1 and agrees with /inspect.
    submit_prompt(&mut host, "/level error");
    vt.render(&mut host);
    assert_eq!(data.matched_count(), 1);
    assert!(vt.text(false).contains("match 1 · retired 15"));
    submit_prompt(&mut host, "/inspect");
    vt.render(&mut host);
    let insp = vt.text(false);
    assert!(insp.contains("#0009"), "error entry in inspector:\n{insp}");
    assert!(
        !insp.contains("#0015"),
        "info entry excluded from inspector:\n{insp}"
    );
    host.handle_key(Key::Named("Escape"))
        .expect("close inspector");
    vt.render(&mut host);

    // Relax back to all: match 15 restored!
    submit_prompt(&mut host, "/level all");
    vt.render(&mut host);
    assert_eq!(data.matched_count(), 15);
    assert!(vt.text(false).contains("match 15 · retired 15"));
}

#[test]
fn inspector_newest_first_empty_state_and_pins_entry_without_extra_fields() {
    let dir = std::env::temp_dir().join(format!("tui-log-inspect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("minimal.jsonl");
    std::fs::write(
        &path,
        "{\"level\":\"info\",\"service\":\"api\",\"message\":\"oldest-minimal\"}\n\
         {\"level\":\"warn\",\"service\":\"api\",\"message\":\"middle-minimal\"}\n\
         {\"level\":\"error\",\"service\":\"db\",\"message\":\"newest-minimal\"}\n",
    )
    .expect("write minimal.jsonl");

    let data = LogData::new(Options::file(path));
    let mut host = boot_fullscreen(&data, 60, 14);
    data.set_viewport(60, 14);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Open inspector: newest entry must appear before oldest entry.
    submit_prompt(&mut host, "/inspect");
    vt.render(&mut host);
    let insp = vt.text(false);
    let pos_newest = insp
        .find("newest-minimal")
        .expect("newest entry visible in inspector");
    let pos_oldest = insp
        .find("oldest-minimal")
        .expect("oldest entry visible in inspector");
    assert!(
        pos_newest < pos_oldest,
        "inspector lists newest first:\n{insp}"
    );
    assert!(
        insp.contains("Esc close"),
        "close hint readable at 60x14:\n{insp}"
    );

    // Pressing Enter on an entry with NO extra JSON fields still shows Pinned entry panel!
    host.handle_key(Key::Named("Enter"))
        .expect("enter pins minimal entry");
    vt.render(&mut host);
    let pinned = vt.text(false);
    assert!(
        pinned.contains("Pinned entry"),
        "Pinned entry panel shown even without extra JSON fields:\n{pinned}"
    );
    assert!(
        pinned.contains("[--] ERROR db — newest-minimal"),
        "Pinned entry displays formatted header:\n{pinned}"
    );

    host.handle_key(Key::Named("Escape"))
        .expect("close inspector");
    vt.render(&mut host);

    // Empty state when 0 entries match.
    submit_prompt(&mut host, "/filter NOMATCH");
    vt.render(&mut host);
    submit_prompt(&mut host, "/inspect");
    vt.render(&mut host);
    let empty_insp = vt.text(false);
    assert!(
        empty_insp.contains("(no matching entries)"),
        "inspector shows clean empty state:\n{empty_insp}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_ux_burst_validation_escape_ansi_non_string_timestamps_and_narrow_status() {
    let dir = std::env::temp_dir().join(format!("tui-log-ux-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("very-long-application-service-log-file-name.jsonl");
    std::fs::write(
        &path,
        "{\"level\":\"info\",\"service\":\"api\",\"message\":42}\n\
         {\"level\":\"warn\",\"service\":\"auth\",\"message\":true}\n\
         {\"level\":\"error\",\"service\":\"web\",\"message\":\"\\u001b[31mred alert\\u001b[0m\"}\n",
    )
    .expect("write ux.jsonl");

    let data = LogData::new(Options::file(path));
    data.set_viewport(60, 14);
    let mut host = boot_fullscreen(&data, 60, 14);
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    let view = vt.text(false);
    // Non-string JSON messages stringify cleanly; ANSI CSI sequences are fully stripped.
    assert!(view.contains("42"), "numeric message stringified:\n{view}");
    assert!(view.contains("true"), "bool message stringified:\n{view}");
    assert!(
        view.contains("red alert"),
        "ANSI message text kept:\n{view}"
    );
    assert!(
        !view.contains("[31m") && !view.contains("[0m"),
        "ANSI CSI codes stripped completely:\n{view}"
    );
    // Missing timestamps stay blank instead of inventing fake 00:00:01.137 clock values.
    assert!(
        !view.contains("00:00:0"),
        "missing timestamps are not replaced with fake clock values:\n{view}"
    );
    // Status row at 60x14 keeps LIVE intact on a single line.
    assert!(
        view.lines()
            .any(|l| l.contains("LIVE") && l.contains("fullscreen")),
        "LIVE and mode stay together on a single status line at 60x14:\n{view}"
    );

    // Invalid `/burst` arguments show error toast and generate 0 entries.
    for bad in ["/burst abc", "/burst -5", "/burst 0", "/burst 501"] {
        submit_prompt(&mut host, bad);
        vt.render(&mut host);
        assert_eq!(data.matched_count(), 3, "{bad} must not generate entries");
        assert_eq!(data.toast(), "Usage: /burst <1..500>");
    }

    // Escape clears draft and completions; submitting whitespace-only clears draft.
    let prompt = host.find_by_test_id("prompt").expect("prompt mounted");
    host.set_field_text(prompt, "/l".to_string())
        .expect("type /l");
    vt.render(&mut host);
    assert!(vt.text(false).contains("set minimum level"));
    host.handle_key(Key::Named("Escape"))
        .expect("escape clears draft and completions");
    vt.render(&mut host);
    assert!(
        !vt.text(false).contains("set minimum level"),
        "Escape dismissed completions menu:\n{}",
        vt.text(false)
    );

    host.set_field_text(prompt, "   ".to_string())
        .expect("type spaces");
    host.handle_key(Key::Named("Enter"))
        .expect("submit whitespace-only draft");
    vt.render(&mut host);
    assert_eq!(data.filter(), "", "whitespace-only submit sets no filter");
    let after_ws = vt.text(false);
    assert!(
        after_ws.contains("Filter text, or / for commands"),
        "whitespace-only draft cleared back to placeholder:\n{after_ws}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
