//! The System Monitor on the panel, against a machine written down in `tests/machine`.
use exact_linux::{After, Direction, Host, Key, Keys};
use panel_monitor::flipper::{KEYS, PANEL};
use panel_monitor::{History, Machine, PLAN};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

fn machine() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/machine")
}

fn boot(root: PathBuf) -> Host<Machine> {
    let plan = exact_plan::Plan::decode(PLAN).unwrap();
    let history = Rc::new(RefCell::new(History::default()));
    let machine = Machine {
        root,
        history: history.clone(),
    };
    let mut host = Host::boot(plan, "/", machine, (), PANEL).unwrap();
    host.pictures_with(Box::new(move |source| history.borrow_mut().picture(source)));
    host.keys_are(Keys::Keypad(KEYS));
    host.frame().unwrap();
    host
}

fn key(host: &mut Host<Machine>, key: Key) -> After {
    let after = host.key(key).unwrap();
    host.frame().unwrap();
    after
}

#[test]
fn the_menu_shows_the_machines_readings() {
    let host = boot(machine());
    assert_eq!(host.text("title").as_deref(), Some("System Monitor"));
    assert_eq!(host.text("menu-load").as_deref(), Some("0.42"));
    assert_eq!(host.text("menu-memory").as_deref(), Some("1932 MB"));
    assert_eq!(host.text("menu-host").as_deref(), Some("flipper"));
}

#[test]
fn the_dpad_opens_a_page_and_back_returns() {
    let mut host = boot(machine());
    key(&mut host, Key::Arrow(Direction::Down));
    assert_eq!(host.focus(), host.find("row-load"));
    key(&mut host, Key::Arrow(Direction::Down));
    key(&mut host, Key::Arrow(Direction::Down));
    assert_eq!(host.focus(), host.find("row-system"));
    assert_eq!(key(&mut host, Key::Ok), After::Stay);
    assert_eq!(host.url(), "/system");
    assert_eq!(host.text("uptime").as_deref(), Some("1 d 2:03"));
    assert_eq!(host.text("heat").as_deref(), Some("47 C"));
    assert_eq!(key(&mut host, Key::Back), After::Stay);
    assert_eq!(host.url(), "/");
    assert_eq!(
        key(&mut host, Key::Back),
        After::Leave,
        "the menu is the first step"
    );
}

/// Down held past the last row stays on it: the soft keys' labels below are no stops,
/// and Ok there opens the row's page.
#[test]
fn a_held_down_stops_at_the_last_row() {
    let mut host = boot(machine());
    key(&mut host, Key::Arrow(Direction::Down));
    for _ in 0..12 {
        host.repeat(Key::Arrow(Direction::Down)).unwrap();
        host.frame().unwrap();
    }
    assert_eq!(host.focus(), host.find("row-history"));
    assert_eq!(key(&mut host, Key::Ok), After::Stay);
    assert_eq!(host.url(), "/history");
}

/// The first soft key, which the interface sends as Z, goes back and then closes.
#[test]
fn the_first_soft_key_goes_back_and_then_closes() {
    const Z: u32 = 44;
    let mut host = boot(machine());
    key(&mut host, Key::Arrow(Direction::Down));
    key(&mut host, Key::Ok);
    assert_eq!(host.url(), "/load");
    assert_eq!(host.text("cores").as_deref(), Some("4"));
    assert_eq!(host.key_down(Z, false), Ok(After::Stay));
    host.frame().unwrap();
    assert_eq!(host.url(), "/");
    assert_eq!(host.key_down(Z, false), Ok(After::Close));
}

#[test]
fn each_second_reads_the_machine_again() {
    let copy = std::env::temp_dir().join(format!("panel-monitor-{}", std::process::id()));
    std::fs::create_dir_all(copy.join("proc")).unwrap();
    std::fs::write(copy.join("proc/loadavg"), "0.42 0.30 0.25 1/123 4567\n").unwrap();
    let mut host = boot(copy.clone());
    let clock = Rc::new(Cell::new(0.0));
    let read = clock.clone();
    host.lend_clock(Box::new(move || read.get())).unwrap();
    assert_eq!(host.text("menu-load").as_deref(), Some("0.42"));
    std::fs::write(copy.join("proc/loadavg"), "1.75 0.90 0.40 2/124 4570\n").unwrap();
    assert_eq!(host.deadline(), Some(1000.0));
    clock.set(1000.0);
    host.wake(1000.0).unwrap();
    assert_eq!(host.text("menu-load").as_deref(), Some("1.75"));
    std::fs::remove_dir_all(copy).unwrap();
}

/// The History page's graphs are pictures the app draws: a bar for each reading, the
/// newest at the right, as tall as the reading is of the graph.
#[test]
fn the_history_page_draws_each_reading_as_a_bar() {
    let mut host = boot(machine());
    for _ in 0..4 {
        key(&mut host, Key::Arrow(Direction::Down));
    }
    assert_eq!(host.focus(), host.find("row-history"));
    key(&mut host, Key::Ok);
    assert_eq!(host.url(), "/history");
    let ink = |host: &mut Host<Machine>, graph: &str| {
        let node = host.find(graph).unwrap();
        let (x, y, w, h) = host.snapshot().window_frame(node).unwrap();
        let (left, top, right, bottom) = (x as i32, y as i32, (x + w) as i32, (y + h) as i32);
        let frame = host.frame().unwrap();
        let black = |x: i32, y: i32| frame.pixel(x, y).unwrap() & 0x00ff_ffff == 0;
        // The newest bar's height, and whether anything is drawn left of the readings.
        let bar = (top..bottom).filter(|&y| black(right - 1, y)).count();
        (bar, black(left, bottom - 2))
    };
    // The machine written down is a tenth busy (0.42 of four cores) and a quarter full.
    assert_eq!(ink(&mut host, "load-history"), (4, false));
    assert_eq!(ink(&mut host, "memory-history"), (7, false));
}
