//! An app with no origin collection starts no partition writer. The portable instrument is
//! the data directory, which a writer cannot start without creating: started with one, or
//! with none and so the app's own `.exact/data`, a plain app never creates it, from start to
//! close (sampled while it runs and after it closes). On Linux the threads named `exact.partition` are counted as well, while it
//! runs. The same instruments run on the origin app see its writer, so they refuse a
//! writer started for every app. One test, so no other test's writer runs in this process
//! meanwhile.
mod support;

use exact_session::api::{Answer, Op};
use exact_session::client::Client;
use exact_session::Started;
use std::path::Path;
use std::sync::Arc;
use support::Scratch;

/// The threads of this process named `exact.partition`.
#[cfg(target_os = "linux")]
fn writers() -> usize {
    let tasks = std::fs::read_dir("/proc/self/task").expect("this process's threads");
    (tasks.filter_map(Result::ok))
        .filter_map(|task| std::fs::read_to_string(task.path().join("comm")).ok())
        .filter(|name| name.trim_end() == "exact.partition")
        .count()
}

/// What the instruments saw of one run: whether the data directory existed while the app
/// ran and after it closed, and on Linux the writer threads while it ran.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    running: bool,
    closed: bool,
    #[cfg(target_os = "linux")]
    writers: usize,
}

/// Start `app` in `<scratch>/<name>` with `data`, open it, sample the instruments, close it
/// and sample the directory again: `data`, or with none `<app>/.exact/data`.
fn seen(scratch: &Scratch, name: &str, app: &Path, data: Option<&Path>) -> Seen {
    let dir = scratch.0.join(name);
    let hosts = exact_session::Hosts::default();
    let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
    let given = data.map(Path::to_path_buf);
    let data = &given.clone().unwrap_or_else(|| app.join(".exact/data"));
    let started = exact_session::start_app_with_data(&dir, app, hosts, unused, given).unwrap();
    assert!(matches!(started, Started::New(_)));
    let client = Client::connect(&dir).unwrap();
    assert!(matches!(
        client.call(Op::Open("/".into())),
        Ok(Answer::Opened(_))
    ));
    let running = data.exists();
    #[cfg(target_os = "linux")]
    let writers = writers();
    client.call(Op::Close).unwrap();
    Seen {
        running,
        closed: data.exists(),
        #[cfg(target_os = "linux")]
        writers,
    }
}

#[test]
fn an_app_with_no_origin_collection_starts_no_writer() {
    let scratch = Scratch::new("origin-plain");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/origin-notes");
    let origin = scratch.0.join("origin");
    exact_session::copy_app(&fixture, &origin).unwrap();
    let source = std::fs::read_to_string(origin.join("app.contract")).unwrap();
    let plain = source
        .replace("collection notes: Note key id origin:\n  order (id)\n", "")
        .replace(
            "    write notes.add(Note(title=draft))\n",
            "    draft = \"\"\n",
        )
        .replace(
            "    write notes.put(Note(id=n.id, title=draft))\n",
            "    draft = n.id\n",
        )
        .replace("    write notes.remove(k)\n", "    draft = k\n")
        .replace(
            " testId=\"notes\":\n        for n in notes:\n",
            " testId=\"notes\":\n        for n in [Note(id=\"a\", title=\"a\")] key=n.id:\n",
        )
        .replace(
            "      if failed(notes):\n        text \"Notes are unavailable.\" role=\"status\"\n",
            "",
        )
        .replace(
            "      if current(notes):\n        text \"Ready\" testId=\"ready\"\n",
            "",
        );
    assert!(
        !plain.contains("collection") && !plain.contains("write "),
        "{plain}"
    );
    let app = scratch.0.join("plain");
    exact_session::copy_app(&origin, &app).unwrap();
    std::fs::write(app.join("app.contract"), plain).unwrap();
    let data = scratch.0.join("data");
    let none = Seen {
        running: false,
        closed: false,
        #[cfg(target_os = "linux")]
        writers: 0,
    };
    let plain = seen(&scratch, "a", &app, Some(&data));
    assert_eq!(plain, none, "no directory is opened and no writer runs");
    let plain = seen(&scratch, "c", &app, None);
    assert_eq!(plain, none, "nothing is made in the app's own .exact");
    // The instruments see a writer where one runs, in each place.
    let running = Seen {
        running: true,
        closed: true,
        #[cfg(target_os = "linux")]
        writers: 1,
    };
    assert_eq!(seen(&scratch, "b", &origin, Some(&data)), running);
    assert_eq!(seen(&scratch, "d", &origin, None), running);
}
