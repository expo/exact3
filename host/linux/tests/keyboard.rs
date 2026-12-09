//! Text entry through the system's keyboard, and the requests an app makes of the system
//! interface (LLP 1231 D8).
use exact_linux::{Direction, Host, Key, Typed, PANEL};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::rc::Rc;

const PAGE: &str = r#"component App
  state address = ""
  action edit(v: string)
    address = v
  view
    column gap=4 padding=8
      input value=address input=edit aria-label="Address" placeholder="Host" testId="field"
      text address testId="shown"
"#;

/// A keyboard that records what it was asked and keeps the text to give.
#[derive(Default)]
struct Asked {
    titles: Vec<(String, String)>,
    typed: Option<Typed>,
}

fn boot() -> (Host, Rc<RefCell<Asked>>) {
    let plan = contract::compile(PAGE).unwrap_or_else(|e| panic!("{e:?}"));
    let mut host: Host = Host::boot(plan, "/", (), (), PANEL).unwrap();
    let asked = Rc::new(RefCell::new(Asked::default()));
    let record = asked.clone();
    host.keyboard_with(Box::new(move |title, text, typed| {
        let mut asked = record.borrow_mut();
        asked.titles.push((title.to_string(), text.to_string()));
        asked.typed = Some(typed);
    }));
    host.frame().unwrap();
    host.key(Key::Arrow(Direction::Down)).unwrap();
    host.frame().unwrap();
    assert_eq!(host.focus(), host.find("field"));
    (host, asked)
}

/// Put the keyboard away with `text`, from another thread, and show what follows.
fn put_away(host: &mut Host, asked: &Rc<RefCell<Asked>>, text: Option<&'static str>) {
    let typed = asked.borrow_mut().typed.take().unwrap();
    let worker = move || typed.give(text.map(str::to_string));
    std::thread::spawn(worker).join().unwrap();
    host.settle().unwrap();
    host.frame().unwrap();
}

#[test]
fn ok_on_a_field_asks_the_keyboard_and_types_what_it_gives() {
    let (mut host, asked) = boot();
    host.key(Key::Ok).unwrap();
    assert_eq!(
        asked.borrow().titles,
        [("Address".to_string(), String::new())]
    );
    host.key(Key::Ok).unwrap();
    assert_eq!(
        asked.borrow().titles.len(),
        1,
        "the keyboard is up: it is not asked again"
    );
    put_away(&mut host, &asked, Some("192.0.2.1"));
    assert_eq!(
        host.text("shown").as_deref(),
        Some("192.0.2.1"),
        "the page's handler ran"
    );
    host.key(Key::Ok).unwrap();
    let again = asked.borrow().titles[1].clone();
    assert_eq!(
        again,
        ("Address".to_string(), "192.0.2.1".to_string()),
        "it opens on the field's text"
    );
}

#[test]
fn a_keyboard_put_away_with_nothing_types_nothing() {
    let (mut host, asked) = boot();
    host.key(Key::Ok).unwrap();
    put_away(&mut host, &asked, None);
    assert_eq!(host.text("shown").unwrap_or_default(), "");
    host.key(Key::Ok).unwrap();
    drop(asked.borrow_mut().typed.take());
    host.settle().unwrap();
    host.key(Key::Ok).unwrap();
    assert_eq!(
        asked.borrow().titles.len(),
        3,
        "a keyboard that was dropped is put away too"
    );
}

#[test]
fn with_no_keyboard_ok_on_a_field_does_nothing() {
    let plan = contract::compile(PAGE).unwrap();
    let mut host: Host = Host::boot(plan, "/", (), (), PANEL).unwrap();
    host.frame().unwrap();
    host.key(Key::Arrow(Direction::Down)).unwrap();
    host.key(Key::Ok).unwrap();
    assert_eq!(host.text("shown").unwrap_or_default(), "");
}

/// The requests go to the interface's socket in HTTP's form, and the keyboard's answer is
/// one JSON object, as the interface's guide to writing an app gives them.
#[test]
fn the_requests_are_the_system_interfaces_own() {
    let socket = std::env::temp_dir().join(format!("exact-panel-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let interface = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for answer in ["{\"text\":\"a\\\"b\\\\c\"}", "{\"text\":null}", "{}"] {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut line, mut request) = (String::new(), String::new());
            reader.read_line(&mut request).unwrap();
            while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                line.clear();
            }
            let reply =
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{answer}\n");
            (&stream).write_all(reply.as_bytes()).unwrap();
            requests.push(request.trim_end().to_string());
        }
        requests
    });
    use exact_linux::panel::{leave, type_text};
    assert_eq!(
        type_text(&socket, "Add IP address", "192.0.2.1"),
        Ok(Some("a\"b\\c".to_string()))
    );
    assert_eq!(type_text(&socket, "Name", ""), Ok(None), "cancelled");
    assert_eq!(leave(&socket), Ok(()));
    let requests = interface.join().unwrap();
    std::fs::remove_file(&socket).unwrap();
    assert_eq!(
        requests,
        [
            "POST /keyboard?title=Add%20IP%20address&text=192.0.2.1 HTTP/1.1",
            "POST /keyboard?title=Name&text= HTTP/1.1",
            "POST /leave HTTP/1.1",
        ]
    );
}
