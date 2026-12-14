//! The carrier built from Caltrain's data crate, as a session builds it: cold, then from its
//! cache, and answering `defaultLocation` over the pipe. Hourly: the cold build compiles the
//! runner.
use exact_data_seam::Value;
use exact_engine_api::Reply;
use exact_engine_carrier::{built, Answered, Asked, Carrier, Heard};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn app() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("exact-carrier-built-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/caltrain/data");
    #[cfg(unix)]
    std::os::unix::fs::symlink(data.canonicalize().unwrap(), dir.join("data")).unwrap();
    // Directory junctions work without the Windows symlink privilege.
    #[cfg(windows)]
    assert!(Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "New-Item -ItemType Junction -Path data -Target $env:CALTRAIN_DATA -ErrorAction Stop"
        ])
        .env("CALTRAIN_DATA", data)
        .current_dir(&dir)
        .status()
        .unwrap()
        .success());
    dir
}

#[test]
#[ignore = "hourly: a cold build of the runner"]
fn caltrains_carrier_builds_once_and_answers() {
    let app = app();
    let cold = Instant::now();
    let exe = built(&app).unwrap();
    let cold = cold.elapsed();
    let warm = Instant::now();
    assert_eq!(built(&app).unwrap(), exe);
    let warm = warm.elapsed();
    eprintln!("carrier build: cold {cold:?}, warm {warm:?}");
    let (tell, heard) = std::sync::mpsc::channel();
    let mut carrier = Carrier::start(Command::new(&exe), move |h| drop(tell.send(h))).unwrap();
    let args = Value::list(vec![]).to_bytes();
    let asked = Asked {
        key: 7,
        source: "defaultLocation".into(),
        args,
    };
    carrier.ask(&asked).unwrap();
    let at = Value::record(vec![Value::Number(37.3947), Value::Number(-122.0763)]);
    let answered = Answered {
        key: 7,
        reply: Reply::Called(Ok(at.to_bytes())),
    };
    let heard = heard.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(heard, Heard::Answered(answered));
    drop(carrier);
    let _ = std::fs::remove_dir_all(&app);
}

#[test]
fn an_app_without_a_data_crate_is_refused_with_the_fix() {
    let dir = std::env::temp_dir().join(format!("exact-carrier-none-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let refused = built(&dir).unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        refused.contains(dir.join("data").join("Cargo.toml").to_str().unwrap())
            && refused.contains("impl DataSource for"),
        "{refused}"
    );
}
