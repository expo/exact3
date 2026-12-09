#[path = "../../../tools/browser/cargo.rs"]
mod tools;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const PROGRAM: &str = include_str!("product/program.rs");
const ORDINARY: &str = include_str!("product/ordinary.rs");
const SELECTED: &str = include_str!("product/selected.rs");
const BUTTON: &str = "component App\n  view\n    button \"Press\" testId=\"button\"\n";
const FORM: &str = concat!(
    "component App\n  view\n    column\n",
    "      button \"Before\"\n      button \"Ranked\" testId=\"button\" tabindex=2\n",
);

struct Scratch {
    project: PathBuf,
    build: PathBuf,
    root: PathBuf,
}

struct Product {
    binary: Vec<u8>,
    sections: BTreeMap<String, (usize, std::ops::Range<usize>)>,
    publication: Vec<u8>,
}

#[derive(Clone, Copy)]
enum Focus {
    Absent,
    Available,
    Selected,
}

impl Scratch {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        // The hourly tier refuses a nested build whose output directory is outside the row's own.
        let build = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET")
            .map_or_else(|| root.join("target"), PathBuf::from)
            .join(format!("focus-products-{}-{stamp}", std::process::id()));
        let project = build.join("source");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("main.rs"), PROGRAM).unwrap();
        Self { project, build, root }
    }

    fn manifest(&self, focus: Focus) -> String {
        let mut manifest = String::from(concat!(
            "[workspace]\n[package]\nname = \"measured-focus-product\"\n",
            "version = \"0.1.0\"\nedition = \"2021\"\n",
            "[[bin]]\nname = \"measured-focus-product\"\npath = \"main.rs\"\n",
            "[profile.release]\nlto = \"thin\"\ncodegen-units = 1\nstrip = true\npanic = \"abort\"\n",
            "[profile.release.build-override]\nstrip = false\n",
            "[dependencies]\nserde_json = \"1\"\n",
        ));
        let mut deps = vec![
            ("exact-engine-api", "engine/api"),
            ("exact-engine-host", "engine/host"),
            ("exact-kernel", "kernel"),
            ("exact-plan", "plan"),
            ("exact-scene", "scene"),
        ];
        if !matches!(focus, Focus::Absent) {
            deps.push(("exact-scene-focus", "scene/focus"));
        }
        for (name, path) in deps {
            manifest += &format!("{name} = {{ path = {:?} }}\n", self.root.join(path));
        }
        manifest += &format!(
            "exact-core-engine = {{ path = {:?}, features = [\"development\"] }}\n",
            self.root.join("engine/core-engine")
        );
        manifest += &format!(
            "[patch.crates-io]\ntaffy = {{ path = {:?} }}\n",
            self.root.join("vendor/taffy")
        );
        manifest
    }

    fn make(&self, subject: &str, plan: &[u8], focus: Focus) -> Product {
        fs::write(self.project.join("Cargo.toml"), self.manifest(focus)).unwrap();
        fs::write(self.project.join("fixture.plan"), plan).unwrap();
        let publisher = match focus {
            Focus::Absent => ORDINARY.to_owned(),
            Focus::Available => format!("{ORDINARY}\nuse exact_scene_focus as _;\n"),
            Focus::Selected => SELECTED.to_owned(),
        };
        fs::write(self.project.join("publisher.rs"), publisher).unwrap();
        let mut command = Command::new("cargo");
        command
            .current_dir(&self.project)
            .env("CARGO_TARGET_DIR", self.build.join("artifacts"))
            .env("CARGO_INCREMENTAL", "0")
            .env("CARGO_BUILD_JOBS", "4")
            .args(["build", "--offline", "--release"]);
        let artifacts = tools::artifacts(&mut command);
        let binary = &artifacts["measured-focus-product"];
        let output = Command::new(binary).arg(subject).output().unwrap();
        assert!(output.status.success(), "{subject}: {}", String::from_utf8_lossy(&output.stderr));
        let sections = sections(binary);
        let binary = fs::read(binary).unwrap();
        Product { binary, sections, publication: output.stdout }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.build).unwrap();
    }
}

fn sections(path: &Path) -> BTreeMap<String, (usize, std::ops::Range<usize>)> {
    if std::env::consts::OS != "macos" {
        return BTreeMap::new();
    }
    let output = Command::new("otool").arg("-l").arg(path).output().unwrap();
    assert!(output.status.success(), "read the release product's section table");
    let output = String::from_utf8(output.stdout).unwrap();
    output
        .split("\nSection\n")
        .skip(1)
        .map(|section| {
            let fields: BTreeMap<_, _> = section
                .lines()
                .take(5)
                .map(|line| line.trim().split_once(char::is_whitespace).unwrap())
                .map(|(field, value)| (field, value.trim()))
                .collect();
            let section = format!("{},{}", fields["segname"], fields["sectname"]);
            let size = usize::from_str_radix(fields["size"].trim_start_matches("0x"), 16).unwrap();
            let offset = fields["offset"].parse::<usize>().unwrap();
            (section, (size, offset..if offset == 0 { 0 } else { offset + size }))
        })
        .collect()
}

fn lengths(product: &Product) -> Vec<(u64, usize)> {
    let text = std::str::from_utf8(&product.publication).unwrap();
    text.lines()
        .map(|line| {
            let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
            (parsed[0].as_u64().unwrap(), parsed[2].as_array().unwrap().len())
        })
        .collect()
}

fn deltas(subject: &str, left: &Product, right: &Product) -> Vec<String> {
    let mut names: Vec<_> = left.sections.keys().chain(right.sections.keys()).collect();
    names.sort_unstable();
    names.dedup();
    let mut changed = vec![];
    println!(
        "{subject} file bytes {} -> {}, publication {:?} -> {:?}",
        left.binary.len(),
        right.binary.len(),
        lengths(left),
        lengths(right)
    );
    for name in names {
        let a = left.sections.get(name);
        let b = right.sections.get(name);
        let bytes_equal =
            a.map(|row| &left.binary[row.1.clone()]) == b.map(|row| &right.binary[row.1.clone()]);
        let sizes = (a.map_or(0, |row| row.0), b.map_or(0, |row| row.0));
        println!("{subject} {name}: {} -> {}, same bytes {bytes_equal}", sizes.0, sizes.1);
        // On Mach-O an unused crate leaves every section its size while the bytes of the code,
        // constant and unwind sections differ, so the size is what an unused crate must keep.
        if sizes.0 != sizes.1 {
            changed.push(name.clone());
        }
    }
    changed
}

fn equal_unused(subject: &str, absent: &Product, available: &Product) -> Result<(), String> {
    let changed = deltas(subject, absent, available);
    if absent.publication != available.publication
        || !changed.is_empty()
        || (absent.sections.is_empty() && absent.binary != available.binary)
    {
        return Err(format!("{subject} changed sections or publication bytes: {changed:?}"));
    }
    Ok(())
}

#[test]
#[ignore = "builds stripped hostless products from compiled plans"]
fn compiled_products_link_the_focus_publisher_only_when_selected() {
    let scratch = Scratch::new();
    let hello =
        contract::compile_path(&scratch.root.join("apps/hello/app.contract")).unwrap().encode();
    let button = contract::compile(BUTTON).unwrap().encode();
    for (subject, plan) in [("hello", &hello), ("button", &button)] {
        let absent = scratch.make(subject, plan, Focus::Absent);
        let available = scratch.make(subject, plan, Focus::Available);
        assert_eq!(lengths(&absent).len(), 2);
        assert!(lengths(&absent).iter().all(|&(_, bytes)| bytes == 0));
        equal_unused(subject, &absent, &available).unwrap();
        if subject == "button" {
            let leaked = scratch.make(subject, plan, Focus::Selected);
            let error = equal_unused("seeded button registration", &absent, &leaked).unwrap_err();
            assert!(error.contains("changed sections"));
            assert_eq!(absent.publication, leaked.publication);
        }
    }
    let form = contract::compile(FORM).unwrap().encode();
    let control = scratch.make("form", &form, Focus::Available);
    let installed = scratch.make("form", &form, Focus::Selected);
    deltas("ranked form", &control, &installed);
    assert_eq!(lengths(&control).iter().map(|&(_, focus)| focus).collect::<Vec<_>>(), [0, 0]);
    assert_eq!(lengths(&installed).iter().map(|&(_, focus)| focus).collect::<Vec<_>>(), [32, 32]);
}
