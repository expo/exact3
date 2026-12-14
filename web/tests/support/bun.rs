use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

/// Published scripts can exceed the Windows command line limit.
pub(crate) fn run(script: &str) -> Output {
    let mut child = Command::new("bun")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the published script with bun");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}
