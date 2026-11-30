#![forbid(unsafe_code)]
use std::{
    env, fs,
    path::Path,
    process::{Command, Output},
};

const CRATES: [&str; 8] = [
    "exact_layout_unit",
    "exact_layout",
    "exact_layout_block",
    "exact_text",
    "exact_text_tables",
    "exact_layout_flex",
    "exact_layout_grid",
    "exact_layout_columns",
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
fn sections(path: &Path) -> ([usize; 2], [[usize; 2]; 8]) {
    let map = fs::read_to_string(path).unwrap();
    let mut total = [0; 2];
    let mut crates = [[0; 2]; 8];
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
    assert!(crates[2][0] > 0);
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
    for (index, name) in [
        "block_only",
        "block_and_flex",
        "full_layout",
        "with_columns",
        "block_without_inline",
        "text_only",
    ]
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
        let counts = [2, 5, 6, 7].map(|i| {
            symbols
                .lines()
                .filter(|l| l.contains(&format!("{}::", CRATES[i])))
                .count()
        });
        assert_eq!(
            counts.map(|n| n > 0),
            [true, matches!(index, 1 | 2), index == 2, index == 3],
            "{name} {counts:?}"
        );
        // Only a registration with the look-ahead that places a positioned
        // box beside inline content links it: a product with text and no
        // positioned box links none, and one without text links none.
        let lookahead = symbols
            .lines()
            .filter(|l| l.contains("exact_layout_block::lookahead::") || l.contains("LookAhead"))
            .count();
        assert_eq!(lookahead > 0, index < 4, "{name} {lookahead}");
        let (total, parts) = sections(&map);
        // Every example with inline formatting links the text crates; the
        // one registered without it links none of them.
        let text = index != 4;
        assert_eq!(parts[3] != [0; 2], text, "{name} {:?}", parts[3]);
        assert_eq!(parts[4] != [0; 2], text, "{name} {:?}", parts[4]);
        fs::rename(map, examples.join(format!("{name}.map"))).unwrap();
        assert_eq!(parts[5] != [0; 2], matches!(index, 1 | 2));
        assert_eq!(parts[6] != [0; 2], index == 2);
        assert_eq!(parts[7] != [0; 2], index == 3);
        println!(
            "{name} symbols {counts:?}, {lookahead} of the look-ahead; section bytes .text .rodata"
        );
        println!("  executable {} {}", total[0], total[1]);
        for (k, [code, data]) in CRATES.iter().zip(parts) {
            println!("  {k} {code} {data}");
        }
    }
}

fn lay_out(
    factory: exact_layout::SolverFactory,
    text: bool,
) -> Result<exact_layout::CanonicalTree, exact_layout::LayoutRefusal> {
    lay_out_with(factory, text, false)
}

/// Two blocks, then a positioned box if asked, then a paragraph if asked.
fn lay_out_with(
    factory: exact_layout::SolverFactory,
    text: bool,
    positioned: bool,
) -> Result<exact_layout::CanonicalTree, exact_layout::LayoutRefusal> {
    use exact_layout::*;
    let mut tree = SimpleTree::default();
    let block = |height: f32| BoxStyle {
        display: Display::Block,
        size: [LengthValue::Auto, LengthValue::Px(height)],
        ..Default::default()
    };
    let root = tree.insert(None, block(0.));
    tree.set_style(
        root,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    for height in [12., 30.] {
        tree.insert(Some(root), block(height));
    }
    if positioned {
        tree.insert(
            Some(root),
            BoxStyle {
                position: Position::Absolute,
                ..block(4.)
            },
        );
    }
    if text {
        let leaf = tree.insert(
            Some(root),
            BoxStyle {
                display: if positioned {
                    Display::Inline
                } else {
                    Display::Block
                },
                ..Default::default()
            },
        );
        tree.set_text(leaf, "text".into());
    }
    let mut job = LayoutJob::new(1, 1, tree, SolverRegistry::new(factory));
    let space = ConstraintSpace::root(
        [
            Available::Definite(LayoutUnit::from_raw(160 * 64)),
            Available::MaxContent,
        ],
        EnvRevision(0),
    );
    job.start(root, space, Solver::Block).unwrap();
    loop {
        match job.step(&mut Budget::new(64)) {
            Poll::Done(a) => return Ok(canonicalize_fragment_tree(job.arena(), a.root)),
            Poll::Refused(reason) => return Err(reason),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
        }
    }
}

/// Block flow without inline formatting lays out a text-free tree as block
/// flow with it does, and refuses a paragraph by name. Seed: the same
/// paragraph through `block_factory` is laid out, so the refusal is the
/// registration's.
#[test]
fn block_flow_without_inline_refuses_a_paragraph_by_name() {
    use exact_layout_block::{block_factory, block_factory_without_inline};
    assert_eq!(
        lay_out(block_factory_without_inline, false),
        lay_out(block_factory, false)
    );
    assert_eq!(
        lay_out(block_factory_without_inline, true),
        Err(exact_layout::LayoutRefusal::UnlinkedSolver("inline"))
    );
    assert!(lay_out(block_factory, true).is_ok());
}

/// Block flow with inline formatting and without the look-ahead lays out
/// text as block flow with it does, and refuses by name a positioned box
/// outside an inline run, whose place the look-ahead decides. Seed: the
/// same boxes through `block_factory` are laid out, so the refusal is the
/// registration's.
#[test]
fn block_flow_without_places_refuses_a_positioned_box_before_text_by_name() {
    use exact_layout_block::{block_factory, block_factory_without_places};
    assert!(lay_out(block_factory, true).is_ok());
    assert_eq!(
        lay_out(block_factory_without_places, true),
        lay_out(block_factory, true)
    );
    assert_eq!(
        lay_out_with(block_factory_without_places, true, true),
        Err(exact_layout::LayoutRefusal::UnlinkedSolver("place"))
    );
    assert!(lay_out_with(block_factory, true, true).is_ok());
}
