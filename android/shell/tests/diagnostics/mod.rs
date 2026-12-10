use super::{held_window, WaitOutcome, BOUND};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const SEED: &str = "EXACT_ANDROID_SHELL_INLINE_TIMEOUT_LOG";
const HOLDER: &str = "diagnostics::holder_with_piped_stderr";

fn saturated_pipe() -> (io::PipeReader, io::PipeWriter) {
    let (reader, mut writer) = io::pipe().unwrap();
    let fd = writer.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    assert!(flags >= 0);
    assert_eq!(
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) },
        0
    );
    for bytes in [&[0; 4096][..], &[0][..]] {
        while let Ok(written) = writer.write(bytes) {
            assert_ne!(written, 0);
        }
    }
    assert_eq!(
        writer.write(&[0]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFL, flags) }, 0);
    (reader, writer)
}

fn run_with_full_stderr(inline: bool) -> (bool, String) {
    let (_reader, writer) = saturated_pipe();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", HOLDER, "--nocapture"])
        .env(SEED, if inline { "yes" } else { "no" })
        .stdout(Stdio::piped())
        .stderr(writer)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

#[test]
fn holder_with_piped_stderr() {
    let Some(seed) = std::env::var_os(SEED) else {
        return;
    };
    let (main, _frame, window, released) = held_window();
    let started = Instant::now();
    let outcome = main.surface_destroyed(&window.id(), 200);
    let elapsed = started.elapsed();
    println!("holder returned {outcome:?} in {elapsed:?}");
    if seed == "yes" {
        println!("writing the diagnostic inline");
        io::stderr()
            .write_all(b"Android surfaceDestroyed timed out\n")
            .unwrap();
    }
    assert!((BOUND..BOUND + Duration::from_millis(250)).contains(&elapsed));
    assert_eq!(outcome, WaitOutcome::TimedOut);
    assert_eq!(main.window_timeouts(), 1);
    assert_eq!(window.end_requested_at_ns(), Some(200));
    assert!(released.try_recv().is_err());
    drop(window);
    assert_eq!(released.try_recv(), Ok(1));
}

#[test]
fn a_saturated_stderr_pipe_does_not_extend_the_holder_wait() {
    let (completed, output) = run_with_full_stderr(false);
    assert!(
        completed,
        "holder did not finish with a saturated stderr pipe\n{output}"
    );
    assert!(output.contains("holder returned TimedOut"), "{output}");
    print!("{output}");
}

#[test]
fn seeded_inline_diagnostic_blocks_on_a_saturated_stderr_pipe() {
    let (completed, output) = run_with_full_stderr(true);
    assert!(!completed, "inline write unexpectedly returned\n{output}");
    assert!(output.contains("writing the diagnostic inline"), "{output}");
}
