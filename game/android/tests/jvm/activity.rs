use super::JAVA_ACTIVITY_SOURCE;
use exact_android_shell::boundary::{BOUNDARY_ENTRIES, BOUNDARY_FINGERPRINT};
use exact_android_shell::{Insets, RawViewFacts, ShellCrossing, WaitOutcome, Window};
use exact_game_android::SurfaceStage;
use jni::objects::JValue;
use jni::strings::JNIString;
use jni::sys::{jint, JNI_ERR, JNI_VERSION_1_6};
use jni::{jni_sig, jni_str, InitArgsBuilder, JavaVM, NativeMethod};
use std::env::consts;
use std::ffi::CString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

#[path = "../../../../android/shell/tests/jvm/jdk.rs"]
mod jdk;
use jdk::{jdk_home, jvm_library, Scratch, JNI_PLATFORM};

const SURFACE_ACTIVITY: &str =
    include_str!("../../../../android/shell/java/dev/exact/shell/ExactSurfaceActivity.java");
const NATIVE_BRIDGE: &str = include_str!("native.c");
const WAIT: Duration = Duration::from_secs(2);
const ACTIVITIES: &str = "EXACT_ANDROID_FIXTURE_ACTIVITIES";
const SCHEDULE: &str = "EXACT_ANDROID_FIXTURE_SCHEDULE";
const BAD_CLASS: &str = "EXACT_ANDROID_FIXTURE_BAD_CLASS";

/// Whether the Activity keeps its handle, given whether it is still open.
type Retain = fn(&SurfaceStage<Owner>, bool) -> bool;

fn native_library() -> String {
    format!("{}exact_surface{}", consts::DLL_PREFIX, consts::DLL_SUFFIX)
}

struct Fixture {
    classes: Scratch,
}

impl Fixture {
    fn compile(label: &str, surface_activity: &str) -> Self {
        Self::compile_with_bridge(label, surface_activity, NATIVE_BRIDGE)
    }

    fn compile_with_bridge(label: &str, surface_activity: &str, native_bridge: &str) -> Self {
        let jdk = jdk_home();
        let classes = Scratch::new(label);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sources = root.join("tests/jvm");
        let game = classes.0.join("ExactGameActivity.java");
        let surface = classes.0.join("ExactSurfaceActivity.java");
        let native = classes.0.join("native.c");
        fs::write(&game, JAVA_ACTIVITY_SOURCE).unwrap();
        fs::write(&surface, surface_activity).unwrap();
        fs::write(&native, native_bridge).unwrap();
        let aliases: String = BOUNDARY_ENTRIES
            .iter()
            .map(|entry| {
                format!(
                    "#define Java_dev_exact_shell_ExactSurfaceActivity_{0} fixture_{0}\n",
                    entry.name,
                )
            })
            .collect();
        fs::write(classes.0.join("fixture_methods.h"), aliases).unwrap();
        for command in [
            Command::new(jdk.join("bin/javac"))
                .args(["--release", "17", "-sourcepath"])
                .arg(root.join("../../android/shell/tests/jvm"))
                .arg("-d")
                .arg(&classes.0)
                .arg("-h")
                .arg(&classes.0)
                .arg(game)
                .arg(surface)
                .arg(sources.join("GameActivityTest.java")),
            Command::new("cc")
                .args(["-shared", "-fPIC", "-I"])
                .arg(jdk.join("include"))
                .arg("-I")
                .arg(jdk.join("include").join(JNI_PLATFORM))
                .arg("-I")
                .arg(&classes.0)
                .arg(format!(
                    "-DBOUNDARY_FINGERPRINT=0x{BOUNDARY_FINGERPRINT:016x}ULL"
                ))
                .arg(native)
                .arg("-o")
                .arg(classes.0.join(native_library())),
        ] {
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{command:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Self { classes }
    }

    fn launch(&self, case: &str, bad_class: bool) -> Child {
        let (_, module) = module_path!().split_once("::").unwrap();
        Command::new(std::env::current_exe().unwrap())
            .arg(format!("{module}::run_fixture_jvm"))
            .args(["--exact", "--nocapture", "--quiet"])
            .env(ACTIVITIES, &self.classes.0)
            .env(SCHEDULE, case)
            .env(BAD_CLASS, if bad_class { "1" } else { "0" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn run(&self, case: &str, timeout: bool) -> Result<(), &'static str> {
        self.run_retaining(case, timeout, SurfaceStage::retains_handle)
    }

    fn run_retaining(&self, case: &str, timeout: bool, retain: Retain) -> Result<(), &'static str> {
        let mut jvm = self.launch(case, false);
        let mut out = BufReader::new(jvm.stdout.take().unwrap());
        let mut reply = jvm.stdin.take().unwrap();
        let registration = out
            .by_ref()
            .lines()
            .map(Result::unwrap)
            .find_map(|line| line.strip_prefix("registration ")?.parse::<jint>().ok());
        let result = if registration == Some(JNI_VERSION_1_6) {
            handoff(&mut out, &mut reply, case, timeout, retain)
        } else {
            Err("JNI_OnLoad did not register the surface Activity")
        };
        drop(reply);
        let output = jvm.wait_with_output().unwrap();
        if result.is_ok() {
            assert!(
                output.status.success(),
                "JVM holder schedule {case}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        result
    }
}

// Invoked in a separate process because each schedule loads its own Activity.
#[test]
fn run_fixture_jvm() {
    let Some(activities) = std::env::var_os(ACTIVITIES) else {
        return;
    };
    let classes = PathBuf::from(activities);
    let library = CString::new(classes.join(native_library()).as_os_str().as_bytes()).unwrap();
    // Keep the double loaded for the JVM's lifetime. Its JNI_OnLoad is called
    // by the Activity's System.loadLibrary through the usual class loader.
    unsafe {
        let handle = libc::dlopen(library.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
        assert!(!handle.is_null(), "open the fixture's native library");
        let setup = libc::dlsym(handle, c"fixture_set_registration".as_ptr());
        assert!(!setup.is_null());
        let setup: unsafe extern "C" fn(unsafe extern "C" fn(*mut jni::sys::JavaVM) -> jint) =
            std::mem::transmute(setup);
        setup(register_fixture);
    }
    let arguments = InitArgsBuilder::new()
        .option("-XX:+UseSerialGC")
        .option(format!("-Djava.class.path={}", classes.display()))
        .option(format!("-Djava.library.path={}", classes.display()))
        .build()
        .unwrap();
    let vm = JavaVM::with_libjvm(arguments, || Ok(jdk_home().join(jvm_library()))).unwrap();
    vm.attach_current_thread_for_scope(|env| -> jni::errors::Result<()> {
        let schedule = env.new_string(std::env::var(SCHEDULE).unwrap())?;
        let args = env.new_object_array(1, jni_str!("java/lang/String"), &schedule)?;
        let result = env.call_static_method(
            jni_str!("dev/exact/shell/GameActivityTest"),
            jni_str!("main"),
            jni_sig!("([Ljava/lang/String;)V"),
            &[JValue::Object(args.as_ref())],
        );
        if result.is_err() && env.exception_check() {
            env.exception_describe();
        }
        result.map(|_| ())
    })
    .unwrap();
}

unsafe extern "C" fn register_fixture(raw: *mut jni::sys::JavaVM) -> jint {
    let rows: Vec<_> = BOUNDARY_ENTRIES
        .iter()
        .map(|entry| {
            let symbol = CString::new(format!("fixture_{}", entry.name)).unwrap();
            let callback = unsafe { libc::dlsym(libc::RTLD_DEFAULT, symbol.as_ptr()) };
            (
                JNIString::new(entry.name),
                JNIString::new(entry.signature),
                callback,
            )
        })
        .collect();
    if let Some((name, _, _)) = rows.iter().find(|(_, _, callback)| callback.is_null()) {
        eprintln!("Missing native fixture callback {name:?}");
        return JNI_ERR;
    }
    // Each C double has the JNI calling convention and the table row's signature.
    let methods: Vec<_> = rows
        .iter()
        .map(|(name, signature, callback)| unsafe {
            NativeMethod::from_raw_parts(name, signature, *callback)
        })
        .collect();
    let vm = unsafe { JavaVM::from_raw(raw) };
    if std::env::var(BAD_CLASS).as_deref() == Ok("1") {
        unsafe {
            exact_android_shell::register_surface_activity!(
                vm,
                &methods,
                jni_str!("dev/exact/shell/MissingSurfaceActivity")
            )
        }
    } else {
        unsafe { exact_android_shell::register_surface_activity!(vm, &methods) }
    }
}

struct Owner {
    holder: i64,
    surface: i32,
    dropping: mpsc::Sender<(i64, thread::ThreadId)>,
    release: mpsc::Receiver<()>,
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.dropping.send((self.holder, thread::current().id()));
        let _ = self.release.recv_timeout(WAIT);
    }
}

enum FrameRequest {
    Read,
    WaitForEnd,
}

fn handoff(
    out: &mut impl BufRead,
    reply: &mut impl Write,
    case: &str,
    timeout: bool,
    retain: Retain,
) -> Result<(), &'static str> {
    let (main, mut frame) = ShellCrossing::with_bound(Duration::from_millis(250)).split();
    let (request, work) = mpsc::channel();
    let (observed, read) = mpsc::channel();
    let (parked, waiting) = mpsc::channel();
    let (dropping, in_drop) = mpsc::channel();
    let (wake, wait) = mpsc::sync_channel(1);
    let frame = thread::spawn(move || {
        frame.register_wake(Arc::new(move || {
            let _ = wake.try_send(());
        }));
        let mut window: Option<Window<Owner>> = None;
        while let Ok(request) = work.recv() {
            if matches!(request, FrameRequest::WaitForEnd) {
                while wait.try_recv().is_ok() {}
                parked.send(()).unwrap();
                wait.recv_timeout(WAIT).unwrap();
            }
            let batch = frame.drain();
            if window.as_ref().is_some_and(Window::end_requested) {
                drop(window.take());
            }
            if let Some(new) = batch.window {
                assert!(window.replace(new).is_none());
            }
            let facts = batch.facts.map(|(id, facts)| {
                assert_eq!(window.as_ref().unwrap().id(), id);
                facts
            });
            let owner = window.as_ref().map(|window| {
                let owner = window.owner();
                (owner.holder, owner.surface)
            });
            observed.send((owner, facts)).unwrap();
        }
    });
    let frame_thread = frame.thread().id();
    let mut created = Vec::new();
    let mut ended = 0;
    let mut closed = false;
    let mut saw_insets = false;
    let mut saw_replacement_resize = false;
    let result = (|| {
        let mut opening = String::new();
        out.read_line(&mut opening).unwrap();
        if opening.trim() != "open" {
            return Err("the game Activity did not open a native crossing");
        }
        let mut stage = Box::new(
            SurfaceStage::open(
                main,
                || (1, 1),
                Arc::new(|result| panic!("{result:?}")),
                |_| Ok(()),
            )
            .unwrap(),
        );
        let handle = std::ptr::from_ref(stage.as_ref()) as usize as i64;
        writeln!(reply, "{handle}").unwrap();
        let dropping = &dropping;
        let snapshot = || {
            request.send(FrameRequest::Read).unwrap();
            read.recv_timeout(WAIT).unwrap()
        };
        for (index, line) in out.lines().enumerate() {
            let line = line.unwrap();
            let mut args = line.split_whitespace();
            let op = args.next().unwrap();
            if op == "end" {
                break;
            }
            let at = index as u64 + 2;
            if args.next().and_then(|value| value.parse().ok()) != Some(handle) {
                return Err("the callback did not use the handle from nativeOpen");
            }
            let answer = match op {
                "created" => {
                    let holder = args.next().unwrap().parse().unwrap();
                    assert!(holder > 0 && !created.iter().any(|(token, _)| *token == holder));
                    let surface = args.next().unwrap().parse().unwrap();
                    let (release, held) = mpsc::channel();
                    created.push((holder, release));
                    stage.created(
                        holder,
                        Some(Owner {
                            holder,
                            surface,
                            dropping: dropping.clone(),
                            release: held,
                        }),
                        (at, at),
                    );
                    0
                }
                "size" => {
                    let holder = args.next().unwrap().parse().unwrap();
                    let width = args.next().unwrap().parse().unwrap();
                    let height = args.next().unwrap().parse().unwrap();
                    let density = args.next().unwrap().parse().unwrap();
                    assert_eq!(density, 2.5);
                    assert_eq!(holder, created.last().unwrap().0);
                    stage.changed(holder, width, height, density, at).unwrap();
                    if !saw_insets {
                        assert_eq!(snapshot(), (None, None));
                    }
                    if case == "overlap" && ended == 1 && (width, height) == (800, 1600) {
                        check_facts(snapshot(), (holder, 2), 800, 1600)?;
                        saw_replacement_resize = true;
                    }
                    0
                }
                "insets" => {
                    let density = args.next().unwrap().parse().unwrap();
                    let rectangles = std::array::from_fn(|_| {
                        std::array::from_fn(|_| args.next().unwrap().parse().unwrap())
                    });
                    stage.insets(rectangles, density, at).unwrap();
                    check_facts(snapshot(), (created[0].0, 1), 1080, 2400)?;
                    saw_insets = true;
                    0
                }
                "destroyed" => {
                    let holder = args.next().unwrap().parse().unwrap();
                    let (expected, release) = &created[ended];
                    if case != "unsized" && !saw_insets {
                        return Err("the Activity did not forward window insets");
                    }
                    if holder != *expected {
                        return Err("the Activity sent the replacement token for the old holder");
                    }
                    if case == "overlap" && ended == 1 && !saw_replacement_resize {
                        return Err("the replacement frame did not receive its 800 by 1600 resize");
                    }
                    request.send(FrameRequest::WaitForEnd).unwrap();
                    waiting.recv_timeout(WAIT).unwrap();
                    thread::scope(|scope| {
                        let (returned, result) = mpsc::channel();
                        let stage = &mut stage;
                        let callback = scope
                            .spawn(move || returned.send(stage.destroyed(holder, at)).unwrap());
                        assert_eq!(in_drop.recv_timeout(WAIT).unwrap(), (holder, frame_thread));
                        if timeout {
                            assert_eq!(
                                result.recv_timeout(WAIT).unwrap(),
                                Some(WaitOutcome::TimedOut)
                            );
                        } else {
                            assert!(
                                result.try_recv().is_err(),
                                "holder returned before owner release"
                            );
                        }
                        release.send(()).unwrap();
                        if !timeout {
                            assert_eq!(
                                result.recv_timeout(WAIT).unwrap(),
                                Some(WaitOutcome::Completed)
                            );
                        }
                        callback.join().unwrap();
                    });
                    let observed = read.recv_timeout(WAIT).unwrap();
                    ended += 1;
                    if let Some((latest, _)) = created.get(ended) {
                        check_facts(observed, (*latest, 2), 720, 1600)?;
                    } else {
                        assert_eq!(observed, (None, None));
                    }
                    // The Activity is open until its close callback.
                    let kept = retain(&stage, !closed);
                    if closed && ended == created.len() && kept {
                        return Err("the Activity kept its native handle after its last holder");
                    }
                    if kept {
                        handle
                    } else {
                        0
                    }
                }
                "close" => {
                    assert_eq!(
                        (ended, created.len()),
                        match case {
                            "overlap" => (2, 2),
                            "close-first" => (0, 1),
                            _ => (1, 1),
                        }
                    );
                    assert!(stage
                        .main
                        .lifecycle(exact_android_shell::Lifecycle::Destroy, at, at));
                    closed = true;
                    if retain(&stage, false) {
                        handle
                    } else {
                        0
                    }
                }
                _ => panic!("unexpected JNI callback {op}"),
            };
            assert!(args.next().is_none(), "{line}");
            writeln!(reply, "{answer}").unwrap();
        }
        if ended < created.len() {
            Err("the Activity lost its native handle while a holder was live")
        } else if !closed {
            Err("the Activity did not close the crossing")
        } else {
            Ok(())
        }
    })();
    drop(created);
    drop(request);
    frame.join().unwrap();
    result
}

fn check_facts(
    observed: (Option<(i64, i32)>, Option<RawViewFacts>),
    expected_owner: (i64, i32),
    width: u32,
    height: u32,
) -> Result<(), &'static str> {
    if observed.0 != Some(expected_owner) {
        return Err("the frame owner did not receive its holder's Surface");
    }
    let facts = observed.1.unwrap();
    assert_eq!(
        (facts.width_px, facts.height_px, facts.density),
        (width, height, 2.5)
    );
    let rectangles = [facts.status, facts.navigation, facts.caption, facts.cutout];
    if rectangles
        != [
            Insets([47, 13, 14, 15]),
            Insets([21, 22, 23, 24]),
            Insets([31, 32, 33, 34]),
            Insets([41, 42, 43, 44]),
        ]
    {
        return Err(
            "the frame did not receive the Java inset sides in left, top, right, bottom order",
        );
    }
    Ok(())
}

#[test]
fn holder_destruction_waits_for_frame_thread_release_with_or_without_size() {
    let activity = Fixture::compile("game-activity", SURFACE_ACTIVITY);
    for case in ["unsized", "sized", "overlap", "close-first"] {
        for timeout in [false, true] {
            activity.run(case, timeout).unwrap();
        }
    }
}

#[test]
fn seeded_retaining_the_handle_only_while_open_loses_it_before_the_last_holder() {
    let activity = Fixture::compile("game-activity-open-only", SURFACE_ACTIVITY);
    assert_eq!(
        activity.run_retaining("close-first", false, |_, open| open),
        Err("the Activity lost its native handle while a holder was live")
    );
    assert_eq!(
        activity.run_retaining("close-first", false, |_, _| true),
        Err("the Activity kept its native handle after its last holder")
    );
}

#[test]
fn seeded_bad_class_name_is_refused_by_jni_on_load() {
    let activity = Fixture::compile("game-activity-bad-class", SURFACE_ACTIVITY);
    let output = activity.launch("unsized", true).wait_with_output().unwrap();
    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stdout
            .lines()
            .any(|line| line == format!("registration {JNI_ERR}")),
        "{stdout}"
    );
    assert!(!stdout.lines().any(|line| line == "open"), "{stdout}");
    assert!(stderr.contains("UnsatisfiedLinkError"), "{stderr}");
}

#[test]
fn seeded_reusing_the_first_surface_for_the_second_holder_is_refused() {
    let anchor = "nativeSurfaceCreated(handle, token, holder.getSurface());";
    assert_eq!(SURFACE_ACTIVITY.matches(anchor).count(), 1);
    let activity = Fixture::compile(
        "game-activity-wrong-surface",
        &SURFACE_ACTIVITY.replacen(
            anchor,
            "nativeSurfaceCreated(handle, token, view.getHolder().getSurface());",
            1,
        ),
    );
    assert_eq!(
        activity.run("overlap", false),
        Err("the frame owner did not receive its holder's Surface")
    );
}

#[test]
fn seeded_rotating_inset_sides_is_refused() {
    let anchor = r#"{"left", "top", "right", "bottom"}"#;
    assert_eq!(NATIVE_BRIDGE.matches(anchor).count(), 1);
    let activity = Fixture::compile_with_bridge(
        "game-activity-rotated-insets",
        SURFACE_ACTIVITY,
        &NATIVE_BRIDGE.replacen(anchor, r#"{"top", "right", "bottom", "left"}"#, 1),
    );
    assert_eq!(
        activity.run("sized", false),
        Err("the frame did not receive the Java inset sides in left, top, right, bottom order")
    );
}

#[test]
fn seeded_activity_ending_the_latest_holder_is_refused_when_the_old_one_is_destroyed() {
    let anchor = "handle = nativeSurfaceDestroyed(handle, token);";
    assert_eq!(SURFACE_ACTIVITY.matches(anchor).count(), 1);
    let activity = Fixture::compile(
        "game-activity-wrong-holder",
        &SURFACE_ACTIVITY.replacen(
            anchor,
            "handle = nativeSurfaceDestroyed(handle, nextHolder);",
            1,
        ),
    );
    assert_eq!(
        activity.run("overlap", false),
        Err("the Activity sent the replacement token for the old holder")
    );
}

#[test]
fn seeded_activity_omitting_insets_cannot_publish_the_sized_window() {
    let anchor = "view.setOnApplyWindowInsetsListener((surface, insets) -> {";
    assert_eq!(SURFACE_ACTIVITY.matches(anchor).count(), 1);
    let activity = Fixture::compile(
        "game-activity-missing-insets",
        &SURFACE_ACTIVITY.replacen(
            anchor,
            "if (false) view.setOnApplyWindowInsetsListener((surface, insets) -> {",
            1,
        ),
    );
    assert_eq!(
        activity.run("sized", false),
        Err("the Activity did not forward window insets")
    );
}

#[test]
fn seeded_clearing_the_handle_after_the_first_destruction_is_refused() {
    let activity = Fixture::compile("game-activity-cleared-handle", SURFACE_ACTIVITY);
    assert_eq!(
        activity.run_retaining("overlap", false, |_, _| false),
        Err("the Activity lost its native handle while a holder was live")
    );
}

#[test]
fn seeded_omitting_the_replacement_resize_refuses_the_handoff() {
    let anchor = "if (handle != 0 && token != null) nativeSurfaceChanged(";
    assert_eq!(SURFACE_ACTIVITY.matches(anchor).count(), 1);
    let activity = Fixture::compile(
        "game-activity-missing-replacement-resize",
        &SURFACE_ACTIVITY.replacen(
            anchor,
            "if (handle != 0 && token != null && width != 800) nativeSurfaceChanged(",
            1,
        ),
    );
    assert_eq!(
        activity.run("overlap", false),
        Err("the replacement frame did not receive its 800 by 1600 resize")
    );
}
