use std::os::unix::fs::PermissionsExt;

/// A stand-in for `xcrun` on no phone: it answers as the console did, and records what it
/// was asked.
struct Console(PathBuf);

impl Console {
    fn new(name: &str, body: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("exact-launch-{name}-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("console.txt"), CONSOLE).unwrap();
        let script = directory.join("xcrun");
        let text = format!(
            "#!/bin/sh\ncd '{}'\necho \"$@\" >> asked\n{body}\n",
            directory.display()
        );
        fs::write(&script, text).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        Self(directory)
    }
    fn phone(&self) -> Phone {
        Phone {
            xcrun: self.0.join("xcrun"),
            device: DEVICE.into(),
            wait: Duration::from_secs(20),
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_launch_asks_the_documented_command_and_ends_as_the_app_does() {
    // The app's last act is the command's: nothing here ended it.
    let console = Console::new(
        "good",
        "trap 'echo signalled >> asked; exit 0' TERM INT HUP\ncat console.txt\nsleep 0.5\necho ended >> asked",
    );
    let read = console
        .phone()
        .launch("org.example.core", "core-cold-3")
        .unwrap();
    assert_eq!((&*read.product, &*read.launch), ("core", "core-cold-3"));
    let asked = fs::read_to_string(console.0.join("asked")).unwrap();
    assert_eq!(
        asked,
        format!("devicectl device process launch --device {DEVICE} --terminate-existing --console org.example.core -- --launch-mark core-cold-3\nended\n")
    );
}

/// Whatever refuses a launch before its mark, the refusal is one, and it repeats nothing the
/// phone said. A mark whose launch did not end well is no sample.
#[test]
fn any_refused_launch_is_one_refusal_with_its_fix() {
    let mark = |line: &str| format!("grep exact-launch-mark console.txt | {line}");
    for (name, body, says) in [
        (
            "locked",
            "echo \"ERROR: device 0000FFFF-000000000000FFFF is locked\" >&2; exit 1".to_owned(),
            REFUSED,
        ),
        ("silent", "exit 0".into(), REFUSED),
        (
            "uninstalled",
            "echo unknown application; exit 4".into(),
            REFUSED,
        ),
        ("hung", "exec sleep 30".into(), REFUSED),
        ("failed", mark("cat; exit 3"), FAILED),
        ("killed", mark("cat; kill -9 $$"), FAILED),
        ("running", mark("cat; exec sleep 30"), UNENDED),
        (
            "cut",
            mark("cut -c1-60"),
            "the console cut a launch mark; run the reading again",
        ),
        (
            "replayed",
            mark("sed s/core-cold-3/core-cold-2/"),
            "the console carried the mark of another launch; run the reading again",
        ),
        (
            "unterminated",
            mark("tr -d '\\n'"),
            "the console cut a launch mark; run the reading again",
        ),
        (
            "followed",
            mark("sed p | sed 2s/core-cold-3/core-cold-2/"),
            "the console carried the mark of another launch; run the reading again",
        ),
        (
            "repeated",
            mark("sed p"),
            "the console carried more than one launch mark; run the reading again",
        ),
        (
            "both-streams",
            mark("tee /dev/stderr"),
            "the console carried more than one launch mark; run the reading again",
        ),
        (
            "late",
            mark("cat; sleep 1; grep exact-launch-mark console.txt | cut -c1-60 >&2"),
            "the console cut a launch mark; run the reading again",
        ),
        ("held", mark("cat; sleep 6 &"), UNENDED),
    ] {
        let console = Console::new(name, &body);
        let mut phone = console.phone();
        if ["hung", "running", "held"].contains(&name) {
            phone.wait = Duration::from_secs(2);
        }
        let failure = phone.launch("org.example.core", "core-cold-3").unwrap_err();
        assert_eq!(String::from(failure), says, "{name}");
    }
    for fix in [
        "unlock the phone",
        "check the cable",
        "both products are installed",
    ] {
        assert!(REFUSED.contains(fix));
    }
}

/// A pair as the build leaves it, in `place`: an executable and an asset in each bundle.
fn built(place: &Path) -> [build::Product; 2] {
    [Arm::Core, Arm::Current].map(|arm| {
        let bundle = place.join(arm.name()).join("Hello.app");
        fs::create_dir_all(bundle.join("assets")).unwrap();
        fs::write(bundle.join("Hello"), arm.product()).unwrap();
        fs::set_permissions(bundle.join("Hello"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(bundle.join("assets/one"), "asset").unwrap();
        build::Product {
            executable: bundle.join("Hello"),
            bundle,
            identifier: format!("org.example.{}", arm.product()),
            executable_bytes: 1,
            bundle_bytes: 1,
            ledger: Default::default(),
        }
    })
}

/// A place of one test's, whose own name is the phone's: what is printed must not hold it.
fn place(name: &str) -> PathBuf {
    let of = std::env::temp_dir().join(format!("exact-{name}-{DEVICE}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&of);
    fs::create_dir_all(&of).unwrap();
    of.canonicalize().unwrap()
}

#[test]
fn a_staged_pair_is_whole_and_says_no_directory() {
    let place = place("stage");
    let pair = built(&place);
    let to = place.join("staged/here");
    let outcome = put(&to, &pair).unwrap();
    for (arm, product) in [Arm::Core, Arm::Current].iter().zip(&pair) {
        let bundle = to.join(format!("{}.app", arm.product()));
        assert_eq!(
            fs::read_to_string(bundle.join("assets/one")).unwrap(),
            "asset"
        );
        let executable = bundle.join("Hello");
        assert_eq!(fs::read_to_string(&executable).unwrap(), arm.product());
        let mode = fs::metadata(executable).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111);
        assert!(product.bundle.exists());
    }
    assert_eq!(
        outcome.result,
        json!({
            "core": {"bundle": "core.app", "identifier": "org.example.core"},
            "current": {"bundle": "core-seed.app", "identifier": "org.example.core-seed"},
            "lines": [
                "staged core.app as org.example.core",
                "staged core-seed.app as org.example.core-seed",
            ],
        })
    );
    assert_eq!(outcome.text, "The observed pair is staged, unsigned.");
    assert!(outcome.findings.is_empty() && outcome.artifacts.is_empty());
    let said = refusal(destination(&to));
    assert!(
        said.contains("holds something") && !said.contains(DEVICE),
        "{said}"
    );
    fs::remove_dir_all(place).unwrap();
}

/// A seed: after the directory was admitted, either bundle's name appears in it as a link to
/// a shipping bundle, a link to nothing, a directory or a file. It is refused by that name,
/// the entry is as it was, and nothing is staged beside it.
#[test]
fn a_bundle_is_created_and_never_over_an_entry() {
    let place = place("exclusive");
    let pair = built(&place);
    let shipping = place.join("Shipping.app");
    fs::create_dir_all(&shipping).unwrap();
    fs::write(shipping.join("Hello"), "shipping").unwrap();
    for name in ["core.app", "core-seed.app"] {
        for kind in ["link", "dangling", "directory", "file"] {
            let to = destination(&place.join(format!("{name}-{kind}"))).unwrap();
            fs::create_dir_all(&to).unwrap();
            let entry = to.join(name);
            match kind {
                "link" => std::os::unix::fs::symlink(&shipping, &entry).unwrap(),
                "dangling" => std::os::unix::fs::symlink(place.join("none"), &entry).unwrap(),
                "directory" => fs::create_dir(&entry).unwrap(),
                _ => fs::write(&entry, "held").unwrap(),
            }
            let said = refusal(put(&to, &pair).map(|_| ()));
            assert_eq!(
                said,
                format!("the staging directory holds {name}; name an empty or new directory outside every application bundle"),
                "{kind}"
            );
            assert_eq!(fs::read_dir(&to).unwrap().count(), 1, "{name} {kind}");
            assert!(!place.join("none").exists());
            match kind {
                "directory" => assert_eq!(fs::read_dir(&entry).unwrap().count(), 0),
                "file" => assert_eq!(fs::read_to_string(&entry).unwrap(), "held"),
                _ => assert!(entry.is_symlink()),
            }
            assert_eq!(fs::read_dir(&shipping).unwrap().count(), 1);
            let held = fs::read_to_string(shipping.join("Hello")).unwrap();
            assert_eq!(held, "shipping");
        }
    }
    fs::remove_dir_all(place).unwrap();
}

/// A seed: a directory in a bundle, by its path, through a link to the bundle or to one of
/// its own directories, below directories not made yet, or by `..`; and a bundle by another
/// name. Each is refused before anything is built or copied.
#[test]
fn nothing_is_staged_inside_an_application_bundle() {
    let directory = std::env::temp_dir().join(format!("exact-inside-{}", std::process::id()));
    let bundle = directory.join("Hello.app");
    fs::create_dir_all(bundle.join("assets")).unwrap();
    fs::create_dir_all(directory.join("renamed")).unwrap();
    fs::write(directory.join("renamed/Info.plist"), "").unwrap();
    let link = |to: &str, at: &str| {
        std::os::unix::fs::symlink(directory.join(to), directory.join(at)).unwrap();
    };
    link("Hello.app", "bundle");
    link("Hello.app/assets", "assets");
    link("Hello.app/new", "dangling");
    for inside in [
        "Hello.app",
        "Hello.app/new",
        "Hello.app/new/deeper",
        "Other.APP/new",
        "bundle/new",
        "assets",
        "assets/new/deeper",
        "renamed/new",
        "renamed/../Hello.app/new",
        "dangling",
        "dangling/new",
        "new/../Hello.app/new",
    ] {
        let said = refusal(destination(&directory.join(inside)));
        assert!(
            said.contains("inside an application bundle") || said.contains("does not resolve"),
            "{inside}: {said}"
        );
        assert!(!said.contains(inside), "{said}");
    }
    assert_eq!(fs::read_dir(&bundle).unwrap().count(), 1);
    assert_eq!(fs::read_dir(bundle.join("assets")).unwrap().count(), 0);
    let resolved = directory.canonicalize().unwrap();
    link("renamed/..", "outside");
    assert_eq!(
        destination(&directory.join("outside/new/one")).unwrap(),
        resolved.join("new/one")
    );
    fs::remove_dir_all(directory).unwrap();
}
