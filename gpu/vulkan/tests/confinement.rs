//! LLP 1187 D7. Count the executor, its build and all its test sources.
use std::{fs, path::Path};

const BASE_BLOCKS: usize = 59;
const SURFACE_BLOCKS: usize = 20;
/// The native sequence that faults inside the validation layer with no executor code.
const LAYER_BLOCKS: usize = 1;
/// Android NDK looper/choreographer/window clock bindings, display timing, and pre-rotation draw.
const ANDROID_BLOCKS: usize = 35;
const CEILING: usize = BASE_BLOCKS + SURFACE_BLOCKS + LAYER_BLOCKS + ANDROID_BLOCKS;

fn blocks(path: &Path, source: &str) -> Result<usize, String> {
    let ffi = path == Path::new("src/ffi.rs") || path.starts_with("src/ffi");
    let mut count = 0;
    let mut documented = false;
    for (line_number, line) in source.lines().enumerate() {
        if line.trim_start().starts_with("// SAFETY: ") {
            documented = true;
            continue;
        }
        let code = line.split("//").next().unwrap();
        let block = code.contains(concat!("unsafe", " {"));
        let declaration = [" fn", " impl", " extern"]
            .iter()
            .any(|suffix| code.contains(&format!("unsafe{suffix}")));
        if !ffi && (block || declaration || code.contains(concat!("allow(", "unsafe_code"))) {
            return Err(format!(
                "{}:{}: outside FFI",
                path.display(),
                line_number + 1
            ));
        }
        if block {
            if !documented {
                return Err(format!(
                    "{}:{}: missing safety invariant",
                    path.display(),
                    line_number + 1
                ));
            }
            count += 1;
            documented = false;
        } else if code.trim_end().ends_with('}') || code.trim().is_empty() && line.trim().is_empty()
        {
            documented = false;
        }
    }
    Ok(count)
}

fn source_tree(root: &Path, path: &Path) -> usize {
    if path.is_dir() {
        return fs::read_dir(path)
            .unwrap()
            .map(|e| source_tree(root, &e.unwrap().path()))
            .sum();
    }
    if path.extension().is_none_or(|x| x != "rs") {
        return 0;
    }
    blocks(
        path.strip_prefix(root).unwrap(),
        &fs::read_to_string(path).unwrap(),
    )
    .unwrap()
}

fn within_ceiling(blocks: usize) -> bool {
    blocks <= CEILING
}

#[test]
fn unsafe_code_stays_in_the_ffi_module() {
    #[cfg(target_os = "android")]
    let root = Path::new(".");
    #[cfg(not(target_os = "android"))]
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let total = ["src", "tests", "build.rs"]
        .iter()
        .map(|p| source_tree(root, &root.join(p)))
        .sum();
    assert!(
        within_ceiling(total),
        "{total} unsafe blocks exceed the recorded ceiling"
    );
    let fragment = ["unsafe", "{ run() }"].join(" ");
    let documented = format!("// SAFETY: The owner is live.\n{fragment}");
    assert!(
        blocks(Path::new("src/render.rs"), &documented)
            .unwrap_err()
            .contains("outside FFI")
    );
    assert!(
        blocks(Path::new("src/ffi.rs"), &fragment)
            .unwrap_err()
            .contains("missing safety invariant")
    );
    assert!(!within_ceiling(CEILING + 1));
    eprintln!("{total} unsafe blocks");
}
