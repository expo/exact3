#![forbid(unsafe_code)]
use std::{
    env, fs,
    path::Path,
    process::{Command, Output},
};

const CRATES: [&str; 7] = [
    "exact_layout_unit",
    "exact_layout",
    "exact_layout_block",
    "exact_text",
    "exact_text_tables",
    "exact_layout_flex",
    "exact_layout_grid",
];
fn checked(cmd: &mut Command) -> Output {
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{cmd:?}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}
/// Attribute selected input sections to their object of origin after link-time optimization.
fn sections(path: &Path) -> ([usize; 2], [[usize; 2]; 7]) {
    let map = fs::read_to_string(path).unwrap();
    let mut total = [0; 2];
    let mut crates = [[0; 2]; 7];
    let mut section = None;
    let mut rows = map.lines();
    let output_column = rows
        .next()
        .unwrap()
        .find("Out")
        .expect("link map lacks output-section headings; use GNU-flavor LLD");
    for line in rows {
        let mut fields = line.split_ascii_whitespace();
        let Some(size) = fields
            .nth(2)
            .and_then(|s| usize::from_str_radix(s, 16).ok())
        else {
            continue;
        };
        let Some(name) = fields.nth(1) else { continue };
        if line.as_bytes().get(output_column) == Some(&b'.') {
            section = match name {
                ".text" => Some(0),
                ".rodata" => Some(1),
                _ => None,
            };
            if let Some(a) = section {
                total[a] += size
            }
        } else if let (Some(a), Some((object, _))) = (section, name.split_once(":(")) {
            let object = object.rsplit('/').next().unwrap();
            for (i, k) in CRATES.iter().enumerate() {
                if object.contains(&format!(".{k}-")) || object.starts_with(&format!("lib{k}-")) {
                    crates[i][a] += size;
                }
            }
        }
    }
    assert!(total.into_iter().all(|n| n > 0));
    assert!(crates[2][0] > 0 && crates[4][1] > 0);
    (total, crates)
}
#[test]
#[ignore = "hourly: builds release examples and reads a GNU-flavor LLD link map"]
fn release_link_map_proves_paid_by_use() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest.parent().unwrap().parent().unwrap();
    let target = workspace.join(
        env::var_os("CARGO_TARGET_DIR")
            .as_deref()
            .unwrap_or("target".as_ref()),
    );
    let target = fs::canonicalize(target).unwrap();
    let examples = target.join("release/examples");
    fs::create_dir_all(&examples).unwrap();
    for (index, name) in ["block_only", "block_and_flex", "full_layout"]
        .into_iter()
        .enumerate()
    {
        let map = examples.join(format!("{name}.{}.map", std::process::id()));
        checked(
            Command::new(env!("CARGO"))
                .current_dir(workspace)
                .args([
                    "rustc",
                    "--release",
                    "-p",
                    "exact-layout-block",
                    "--example",
                    name,
                    "--",
                    "-C",
                    "strip=none",
                    "-C",
                ])
                .arg(format!("link-arg=-Wl,-Map={}", map.display())),
        );
        let binary = examples.join(name);
        checked(&mut Command::new(&binary));
        let nm = checked(
            Command::new("nm")
                .args(["--defined-only", "--demangle"])
                .arg(&binary),
        );
        let symbols = String::from_utf8(nm.stdout).unwrap();
        let counts = [2, 5, 6].map(|i| {
            symbols
                .lines()
                .filter(|l| l.contains(&format!("{}::", CRATES[i])))
                .count()
        });
        assert_eq!(
            counts.map(|n| n > 0),
            [true, index >= 1, index == 2],
            "{name} {counts:?}"
        );
        let (total, parts) = sections(&map);
        fs::rename(map, examples.join(format!("{name}.map"))).unwrap();
        assert_eq!(parts[5] != [0; 2], index >= 1);
        assert_eq!(parts[6] != [0; 2], index == 2);
        println!("{name} symbols {counts:?}; section bytes .text .rodata");
        println!("  executable {} {}", total[0], total[1]);
        for (k, [code, data]) in CRATES.iter().zip(parts) {
            println!("  {k} {code} {data}");
        }
    }
}
