//! End-to-end `Vt` verification of `apps/tui-monitor` over deterministic demo data.

use exact_terminal::{After, CallHandler, Key, Mode, Vt};
use std::time::{Duration, Instant};
use tui_monitor::{
    parse_ps_output, terminal_contract_path, terminal_links, MonitorHost, ProcInfo, ProcSource,
    Readout,
};

fn boot_with_host(
    data: MonitorHost,
    cols: usize,
    rows: usize,
) -> terminal_links::TerminalHost<MonitorHost> {
    let plan = contract::compile_path_terminal(&terminal_contract_path()).unwrap_or_else(|errs| {
        panic!("compile apps/tui-monitor/terminal.contract failed: {errs:?}")
    });
    terminal_links::boot(plan, "/", data, (), Mode::Fullscreen, cols, rows)
        .expect("boot apps/tui-monitor on CoreEngine")
}

fn boot_demo(cols: usize, rows: usize) -> terminal_links::TerminalHost<MonitorHost> {
    boot_with_host(MonitorHost::demo(), cols, rows)
}

fn render(host: &mut terminal_links::TerminalHost<MonitorHost>) -> (Vt, String) {
    let mut vt = Vt::new(host);
    vt.render(host);
    let screen = vt.text(false);
    (vt, screen)
}

fn line_idx(screen: &str, needle: &str) -> usize {
    screen
        .lines()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("`{needle}` on screen:\n{screen}"))
}

fn press(host: &mut terminal_links::TerminalHost<MonitorHost>, key: Key) {
    let _ = host.handle_key(key).expect("handle key");
}

#[test]
fn monitor_boots_with_header_table_and_footer() {
    let mut host = boot_demo(100, 30);
    let (_vt, screen) = render(&mut host);
    for want in [
        "demo-host",
        "live",
        "sort:CPU",
        "tick 1",
        "PID",
        "COMMAND",
        "renderd",
        "cacheman",
        "[q]Quit",
        "[?]Help",
        "procs",
    ] {
        assert!(
            screen.contains(want),
            "expected `{want}` on screen:\n{screen}"
        );
    }
    assert!(
        screen.contains('█'),
        "bar gauges use block characters:\n{screen}"
    );
}

#[test]
fn monitor_renders_in_light_and_dark() {
    let mut host = boot_demo(100, 30);
    let (_vt, dark) = render(&mut host);
    assert!(dark.contains("renderd"), "dark scheme shows rows:\n{dark}");
    host.dark = false;
    let mut vt_light = Vt::new(&host);
    vt_light.render(&mut host);
    let light = vt_light.text(false);
    for want in ["demo-host", "renderd", "sort:CPU", "[q]Quit"] {
        assert!(
            light.contains(want),
            "light scheme keeps `{want}`:\n{light}"
        );
    }
}

#[test]
fn monitor_sorts_by_cpu_mem_pid_name_and_reverses() {
    let mut host = boot_demo(100, 30);

    // Default CPU order: renderd (48%) above cacheman (2%).
    let (_vt, screen) = render(&mut host);
    assert!(line_idx(&screen, "renderd") < line_idx(&screen, "cacheman"));

    press(&mut host, Key::Char('m'));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("sort:MEM"), "mem indicator:\n{screen}");
    assert!(line_idx(&screen, "cacheman") < line_idx(&screen, "renderd"));

    press(&mut host, Key::Char('p'));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("sort:PID"), "pid indicator:\n{screen}");
    assert!(line_idx(&screen, "init") < line_idx(&screen, "renderd"));

    press(&mut host, Key::Char('n'));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("sort:NAME"), "name indicator:\n{screen}");
    assert!(line_idx(&screen, "agent") < line_idx(&screen, "browser"));

    // Reverse flips the CPU order end to end.
    press(&mut host, Key::Char('c'));
    press(&mut host, Key::Char('r'));
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("sort:CPU rev"),
        "reverse indicator:\n{screen}"
    );
    assert!(line_idx(&screen, "init") < line_idx(&screen, "renderd"));
}

#[test]
fn monitor_moves_selection_with_keyboard() {
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);

    // j steps from renderd to builder; Enter inspects the selected row.
    press(&mut host, Key::Char('j'));
    press(&mut host, Key::Named("Enter"));
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("Process Inspector"),
        "detail opens:\n{screen}"
    );
    assert!(
        screen.contains("builder"),
        "selection moved to builder:\n{screen}"
    );
    press(&mut host, Key::Named("Escape"));

    // Arrow keys move the same way.
    press(&mut host, Key::Named("ArrowDown"));
    press(&mut host, Key::Named("Enter"));
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("syncd"),
        "ArrowDown moves selection:\n{screen}"
    );
    press(&mut host, Key::Named("Escape"));
    press(&mut host, Key::Named("ArrowUp"));
    press(&mut host, Key::Named("Enter"));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("builder"), "ArrowUp moves back:\n{screen}");
    press(&mut host, Key::Named("Escape"));

    // G jumps to the last row, g back to the first.
    press(&mut host, Key::Char('G'));
    press(&mut host, Key::Named("Enter"));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("cron"), "G selects last row:\n{screen}");
    press(&mut host, Key::Named("Escape"));
    press(&mut host, Key::Char('g'));
    press(&mut host, Key::Named("Enter"));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("renderd"), "g selects first row:\n{screen}");
    press(&mut host, Key::Named("Escape"));

    // PageDown moves ten rows, PageUp returns.
    press(&mut host, Key::Named("PageDown"));
    press(&mut host, Key::Named("Enter"));
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("agent"),
        "PageDown jumps ten rows:\n{screen}"
    );
    press(&mut host, Key::Named("Escape"));
    press(&mut host, Key::Named("PageUp"));
    press(&mut host, Key::Named("Enter"));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("renderd"), "PageUp returns:\n{screen}");
    press(&mut host, Key::Named("Escape"));
}

#[test]
fn monitor_filters_backspaces_and_escapes() {
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);

    press(&mut host, Key::Char('/'));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("Filter:"), "filter bar opens:\n{screen}");
    let input = host
        .find_by_test_id("filter-input")
        .expect("filter input mounted");

    host.set_field_text(input, "rend".into())
        .expect("type filter");
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("renderd"), "match stays:\n{screen}");
    assert!(!screen.contains("cacheman"), "non-match hidden:\n{screen}");

    // Backspace edits the query in place.
    press(&mut host, Key::Named("Backspace"));
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("renderd"),
        "prefix still matches:\n{screen}"
    );

    // Escape clears and closes the filter bar.
    press(&mut host, Key::Named("Escape"));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("cacheman"), "full list restored:\n{screen}");
    assert!(
        host.find_by_test_id("filter-input").is_none(),
        "filter bar closed"
    );
}

#[test]
fn monitor_inspector_pins_and_closes() {
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);

    press(&mut host, Key::Char('i'));
    let (_vt, screen) = render(&mut host);
    for want in [
        "Process Inspector",
        "PID 412",
        "/sbin/renderd --gpu",
        "threads",
        "CPU history",
    ] {
        assert!(
            screen.contains(want),
            "expected `{want}` in inspector:\n{screen}"
        );
    }

    let pin = host
        .find_by_test_id("detail-pin")
        .expect("pin button mounted");
    host.press_node(pin).expect("toggle pin");
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("pinned"), "pin marker shows:\n{screen}");

    press(&mut host, Key::Named("Escape"));
    let (_vt, screen) = render(&mut host);
    assert!(
        !screen.contains("Process Inspector"),
        "inspector closed:\n{screen}"
    );
    assert!(
        screen.contains('●'),
        "pinned row keeps its marker:\n{screen}"
    );
}

#[test]
fn monitor_help_opens_and_closes() {
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);

    press(&mut host, Key::Char('?'));
    let (_vt, screen) = render(&mut host);
    for want in ["Monitor Keys", "Sort:", "pause", "quit"] {
        assert!(
            screen.contains(want),
            "expected `{want}` in help:\n{screen}"
        );
    }

    press(&mut host, Key::Named("Escape"));
    let (_vt, screen) = render(&mut host);
    assert!(!screen.contains("Monitor Keys"), "help closed:\n{screen}");
}

#[test]
fn monitor_narrow_resize_keeps_quit_armed() {
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);

    host.resize(72, 18).expect("resize narrow");
    let mut vt_narrow = Vt::new(&host);
    vt_narrow.render(&mut host);
    let narrow = vt_narrow.text(false);
    assert!(
        narrow.contains("[q]Quit"),
        "shortcut bar wraps cleanly:\n{narrow}"
    );
    assert!(
        narrow.contains("renderd"),
        "table survives 72 cols:\n{narrow}"
    );

    let after = host.handle_key(Key::Char('q')).expect("quit on narrow");
    assert_eq!(after, After::Quit, "q stays armed at 72 cols");
}

#[test]
fn monitor_live_tick_refreshes_via_bump_seq() {
    let mut host = boot_demo(100, 30);
    let (_vt, screen) = render(&mut host);
    let before = host.calls_mut().ticks();
    assert!(
        screen.contains(&format!("tick {before}")),
        "tick shown:\n{screen}"
    );

    host.bump_seq().expect("tick");
    let (_vt, screen) = render(&mut host);
    assert_eq!(host.calls_mut().ticks(), before + 1, "tick counted once");
    assert!(
        screen.contains(&format!("tick {}", before + 1)),
        "tick advanced on screen:\n{screen}"
    );
}

#[test]
fn monitor_pause_freezes_ticks_and_resumes() {
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);
    host.calls_mut().set_tick_interval(Duration::from_millis(0));
    assert!(host.calls_mut().poll_changed(), "live ticks when unpaused");

    press(&mut host, Key::Char(' '));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("paused"), "paused indicator:\n{screen}");
    assert!(host.calls_mut().is_paused());
    assert!(!host.calls_mut().poll_changed(), "no ticks while paused");

    press(&mut host, Key::Char('z'));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("live"), "live indicator returns:\n{screen}");
    assert!(host.calls_mut().poll_changed(), "ticks resume");
}

#[test]
fn monitor_manual_refresh_and_quit() {
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);
    let before = host.calls_mut().ticks();

    press(&mut host, Key::Char('t'));
    let (_vt, screen) = render(&mut host);
    assert_eq!(host.calls_mut().ticks(), before + 1, "t forces a read");
    assert!(screen.contains(&format!("tick {}", before + 1)));

    let after = host.handle_key(Key::Char('q')).expect("quit with q");
    assert_eq!(after, After::Quit, "q invokes close() -> After::Quit");
}

struct SequenceSource {
    reads: Vec<Readout>,
    idx: usize,
    threads: Option<u32>,
}

impl SequenceSource {
    fn new(reads: Vec<Readout>) -> Self {
        Self {
            reads,
            idx: 0,
            threads: None,
        }
    }

    fn with_threads(mut self, threads: Option<u32>) -> Self {
        self.threads = threads;
        self
    }
}

impl ProcSource for SequenceSource {
    fn read(&mut self) -> Readout {
        let i = self.idx.min(self.reads.len() - 1);
        self.idx += 1;
        self.reads[i].clone()
    }

    fn threads_for(&mut self, _pid: u32) -> Option<u32> {
        self.threads
    }
}

fn proc_row(pid: u32, cpu: f32, mem: f32, command: &str, full: &str) -> ProcInfo {
    ProcInfo {
        pid,
        user: "ops".into(),
        cpu,
        mem,
        state: "R".into(),
        command: command.into(),
        full: full.into(),
        threads: Some(2),
        rss_kb: 4096,
    }
}

#[test]
fn monitor_handles_4000_processes_fast_and_windowed() {
    let procs: Vec<ProcInfo> = (1..=4000u32)
        .map(|i| ProcInfo {
            pid: i,
            user: "ops".into(),
            cpu: (4001 - i) as f32 * 0.01,
            mem: 0.01,
            state: "S".into(),
            command: format!("worker-{i}"),
            full: format!("/usr/bin/worker-{i} --shard {i}"),
            threads: None,
            rss_kb: 2048,
        })
        .collect();
    let src = SequenceSource::new(vec![Readout {
        procs,
        host: "prod-box".into(),
        uptime: "up 12d 1h".into(),
        error: None,
    }]);
    let started = Instant::now();
    let mut host = boot_with_host(MonitorHost::with_source(Box::new(src)), 100, 30);
    let (_vt, screen) = render(&mut host);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "4,000 processes must render promptly, took {elapsed:?}"
    );
    assert!(
        screen.contains("showing 100/4000"),
        "window indicator shows accurate total:\n{screen}"
    );
    assert!(
        screen.contains("worker-1"),
        "top row visible in initial window:\n{screen}"
    );

    // G slides the window to the tail of all 4,000 processes.
    press(&mut host, Key::Char('G'));
    let (_vt, screen) = render(&mut host);
    assert_eq!(host.calls_mut().selected_pid(), Some(4000));
    assert!(
        screen.contains("worker-4000"),
        "bottom row visible after G:\n{screen}"
    );

    // Filtering searches all 4,000 processes, not only the current 100-row window.
    press(&mut host, Key::Char('/'));
    let input = host
        .find_by_test_id("filter-input")
        .expect("filter input mounted");
    host.set_field_text(input, "worker-2500".into())
        .expect("filter");
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("worker-2500"),
        "filter finds row outside initial window:\n{screen}"
    );
    assert!(
        screen.contains("1/4000 procs"),
        "counts show 1/4000 procs:\n{screen}"
    );
}

#[test]
fn monitor_tracks_selection_and_inspector_by_pid_across_resorts_and_exit() {
    let tick1 = Readout {
        procs: vec![
            proc_row(100, 50.0, 10.0, "alpha", "/bin/alpha"),
            proc_row(200, 30.0, 20.0, "beta", "/bin/beta --serve"),
            proc_row(300, 10.0, 5.0, "gamma", "/bin/gamma"),
        ],
        host: "box".into(),
        uptime: "up 1h".into(),
        error: None,
    };
    let tick2 = Readout {
        procs: vec![
            proc_row(200, 80.0, 20.0, "beta", "/bin/beta --serve"),
            proc_row(100, 20.0, 10.0, "alpha", "/bin/alpha"),
            proc_row(300, 10.0, 5.0, "gamma", "/bin/gamma"),
        ],
        host: "box".into(),
        uptime: "up 1h".into(),
        error: None,
    };
    let tick3 = Readout {
        procs: vec![
            proc_row(300, 95.0, 5.0, "gamma", "/bin/gamma"),
            proc_row(100, 40.0, 10.0, "alpha", "/bin/alpha"),
            proc_row(200, 5.0, 20.0, "beta", "/bin/beta --serve"),
        ],
        host: "box".into(),
        uptime: "up 1h".into(),
        error: None,
    };
    let tick4 = Readout {
        procs: vec![
            proc_row(300, 95.0, 5.0, "gamma", "/bin/gamma"),
            proc_row(100, 40.0, 10.0, "alpha", "/bin/alpha"),
        ],
        host: "box".into(),
        uptime: "up 1h".into(),
        error: None,
    };
    let src = SequenceSource::new(vec![tick1, tick2, tick3, tick4]);
    let mut host = boot_with_host(MonitorHost::with_source(Box::new(src)), 100, 30);
    let (_vt, _) = render(&mut host);

    // Move selection to PID 200 (beta).
    press(&mut host, Key::Char('j'));
    assert_eq!(host.calls_mut().selected_pid(), Some(200));

    // Tick 2 reorders CPU so PID 200 jumps to row 0: selection stays on PID 200.
    host.bump_seq().expect("tick 2");
    let (_vt, _) = render(&mut host);
    assert_eq!(host.calls_mut().selected_pid(), Some(200));

    // Re-sorting by PID moves PID 200 to row 1: selection still stays on PID 200.
    press(&mut host, Key::Char('p'));
    let (_vt, _) = render(&mut host);
    assert_eq!(host.calls_mut().selected_pid(), Some(200));

    // Open Inspector on PID 200.
    press(&mut host, Key::Char('i'));
    let (_vt, screen) = render(&mut host);
    assert!(screen.contains("PID 200"), "inspecting PID 200:\n{screen}");
    assert!(screen.contains("beta"), "inspecting beta:\n{screen}");

    // Tick 3 reorders processes again: Inspector stays pinned to PID 200.
    host.bump_seq().expect("tick 3");
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("PID 200") && screen.contains("beta"),
        "inspector stays on PID 200 across refresh:\n{screen}"
    );

    // Pin inside Inspector pins PID 200 (not PID 300).
    press(&mut host, Key::Char('p'));
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("pinned") && screen.contains("[p] Unpin"),
        "p pins inspected PID 200:\n{screen}"
    );

    // Tick 4: PID 200 exits while Inspector is open.
    host.bump_seq().expect("tick 4");
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("Process exited (PID 200)"),
        "exited inspected PID reports exit explicitly:\n{screen}"
    );
    assert!(
        !screen.contains("PID 300\n"),
        "inspector does not silently switch to another PID:\n{screen}"
    );

    press(&mut host, Key::Named("Escape"));
    let (_vt, screen) = render(&mut host);
    assert!(
        !screen.contains("Process Inspector"),
        "inspector closes cleanly:\n{screen}"
    );
}

#[test]
fn monitor_bad_ps_lines_skipped_and_errors_never_fall_back_to_demo() {
    let raw_ps = "\
  PID %CPU %MEM   RSS STAT USER COMMAND
  oops 1.0 1.0 100 S root /bin/bad
  777 12,3 4,5 8192 R ops /Applications/QA Sample.app/Contents/MacOS/QA Sample --run
  888 0.2 0.1 0 S root [kworker/0:0]
";
    let parsed = parse_ps_output(raw_ps);
    assert_eq!(parsed.len(), 2);
    let src = SequenceSource::new(vec![Readout {
        procs: parsed,
        host: "real-host".into(),
        uptime: "up 2h".into(),
        error: None,
    }])
    .with_threads(None);
    let mut host = boot_with_host(MonitorHost::with_source(Box::new(src)), 100, 30);
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("QA Sample"),
        "spaced executable name parsed:\n{screen}"
    );
    assert!(
        screen.contains("[kworker/0:0]"),
        "bracketed kernel thread preserved:\n{screen}"
    );
    assert!(
        !screen.contains("renderd"),
        "never falls back to demo rows:\n{screen}"
    );

    // Unknown thread count renders as `threads n/a`, not a fake `threads 1`.
    press(&mut host, Key::Char('i'));
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("threads n/a"),
        "unknown threads display as n/a:\n{screen}"
    );
    press(&mut host, Key::Named("Escape"));

    // Explicit ps failure surfaces an error banner and zero demo processes.
    let err_src = SequenceSource::new(vec![Readout {
        procs: Vec::new(),
        host: "real-host".into(),
        uptime: "up 2h".into(),
        error: Some("`ps` exited with status 1".into()),
    }]);
    let mut err_host = boot_with_host(MonitorHost::with_source(Box::new(err_src)), 100, 30);
    let (_vt, screen) = render(&mut err_host);
    assert!(
        screen.contains("Error reading processes"),
        "error banner shown on ps failure:\n{screen}"
    );
    assert!(
        !screen.contains("renderd") && !screen.contains("cacheman"),
        "ps failure must not show fake demo rows:\n{screen}"
    );
}

#[test]
fn monitor_retained_filter_visible_after_enter_and_cleared_by_escape() {
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);

    press(&mut host, Key::Char('/'));
    let input = host
        .find_by_test_id("filter-input")
        .expect("filter input mounted");
    host.set_field_text(input, "rend".into())
        .expect("type filter");

    // Enter finishes editing while retaining the filter and showing an indicator.
    press(&mut host, Key::Named("Enter"));
    let (_vt, screen) = render(&mut host);
    assert!(
        host.find_by_test_id("filter-input").is_none(),
        "filter input closed after Enter"
    );
    assert!(
        host.find_by_test_id("active-filter").is_some(),
        "active filter pill mounted after Enter"
    );
    assert!(
        screen.contains("Filter: rend"),
        "retained filter shown visibly:\n{screen}"
    );
    assert!(
        screen.contains("renderd") && !screen.contains("cacheman"),
        "retained filter still filters rows:\n{screen}"
    );

    // Header CPU/MEM totals still reflect all processes, not only the 1 filtered row.
    assert!(
        screen.contains("83.7%"),
        "MEM total stays full host sum across filter:\n{screen}"
    );

    // Escape on main screen clears the retained filter and restores all rows.
    press(&mut host, Key::Named("Escape"));
    let (_vt, screen) = render(&mut host);
    assert!(
        host.find_by_test_id("active-filter").is_none(),
        "active filter indicator gone after Escape"
    );
    assert!(
        screen.contains("cacheman") && screen.contains("renderd"),
        "full list restored after Escape:\n{screen}"
    );
}

#[test]
fn monitor_inspector_visible_keyboard_reachable_and_modal_scoped_at_60x14() {
    let long_cmd = format!(
        "/Applications/QA Sample.app/Contents/MacOS/QA Sample {}",
        "--verbose-flag=enabled ".repeat(8)
    );
    let src = SequenceSource::new(vec![Readout {
        procs: vec![
            proc_row(412, 48.0, 3.1, "QA Sample", &long_cmd),
            proc_row(7, 2.0, 31.4, "cacheman", "/usr/sbin/cacheman"),
        ],
        host: "tiny-host".into(),
        uptime: "up 4d 2h".into(),
        error: None,
    }]);
    let mut host = boot_with_host(MonitorHost::with_source(Box::new(src)), 60, 14);
    let (_vt, main_screen) = render(&mut host);

    // At 60x14 (480px < 560px), tiny mode keeps counts unclipped and hides uptime/tick.
    assert!(
        main_screen.contains("2/2 procs"),
        "counts do not clip at 60x14:\n{main_screen}"
    );
    assert!(
        !main_screen.contains("up 4d 2h") && !main_screen.contains("tick 1"),
        "narrow header hides uptime and tick at 60x14:\n{main_screen}"
    );

    // Open Inspector at 60x14: footer buttons must remain visible above the fold.
    press(&mut host, Key::Char('i'));
    let (_vt, screen) = render(&mut host);
    for want in ["Process Inspector", "PID 412", "[p] Pin", "[Esc] Close"] {
        assert!(
            screen.contains(want),
            "expected `{want}` visible in 60x14 inspector:\n{screen}"
        );
    }

    // Keyboard `p` pins/unpins inside the modal.
    press(&mut host, Key::Char('p'));
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("[p] Unpin") && screen.contains("pinned"),
        "keyboard p pins inside 60x14 inspector:\n{screen}"
    );

    // Modal stays scoped: main-screen keys (`q`, `m`, `/`) do not quit or mutate list underneath.
    for key in [Key::Char('q'), Key::Char('m'), Key::Char('/')] {
        let after = host.handle_key(key.clone()).expect("modal key");
        assert_eq!(after, After::Continue, "modal blocks main-screen `{key:?}`");
    }
    let (_vt, still_open) = render(&mut host);
    assert!(
        still_open.contains("Process Inspector"),
        "inspector stays open after background keys:\n{still_open}"
    );
    assert!(
        host.find_by_test_id("filter-input").is_none(),
        "filter did not open underneath modal"
    );

    // Escape closes Inspector and underlying sort stayed CPU (not mutated by `m`).
    press(&mut host, Key::Named("Escape"));
    let (_vt, after_close) = render(&mut host);
    assert!(
        !after_close.contains("Process Inspector"),
        "inspector closed:\n{after_close}"
    );
    assert!(
        after_close.contains("sort:CPU"),
        "underlying sort was not mutated while modal was open:\n{after_close}"
    );

    // Same inspector check at 96x26: body and footer actions remain fully reachable.
    host.resize(96, 26).expect("resize 96x26");
    press(&mut host, Key::Char('i'));
    let (_vt, screen_96) = render(&mut host);
    for want in ["Process Inspector", "PID 412", "[p] Unpin", "[Esc] Close"] {
        assert!(
            screen_96.contains(want),
            "expected `{want}` visible in 96x26 inspector:\n{screen_96}"
        );
    }
    press(&mut host, Key::Named("Escape"));
}

#[test]
fn monitor_60x14_demo_counts_do_not_clip() {
    let mut host = boot_demo(60, 14);
    let (_vt, screen) = render(&mut host);
    assert!(
        screen.contains("12/12 procs"),
        "12/12 procs must not clip at 60x14:\n{screen}"
    );
    assert!(
        screen.contains("[q]Quit"),
        "quit shortcut visible at 60x14:\n{screen}"
    );
}

#[test]
fn monitor_ctrl_c_quits_cleanly() {
    // Main screen.
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);
    let after = host.handle_key(Key::Ctrl('c')).expect("Ctrl-C on main");
    assert_eq!(after, After::Quit, "Ctrl-C quits from main screen");

    // Inside filter input.
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);
    press(&mut host, Key::Char('/'));
    let after = host.handle_key(Key::Ctrl('c')).expect("Ctrl-C in filter");
    assert_eq!(after, After::Quit, "Ctrl-C quits from filter input");

    // Inside open Inspector modal.
    let mut host = boot_demo(100, 30);
    let (_vt, _) = render(&mut host);
    press(&mut host, Key::Char('i'));
    let after = host.handle_key(Key::Ctrl('c')).expect("Ctrl-C in modal");
    assert_eq!(after, After::Quit, "Ctrl-C quits from open inspector modal");
}
