//! Small generated flex lines in both directions, run through both engines: frames
//! must be equal exactly.
use super::generated::{outcome, Tally};

/// One item, as source lines below its parent at `indent` spaces.
fn item(kind: u32, row: bool, indent: usize) -> String {
    let main = if row { "width" } else { "height" };
    let pad = " ".repeat(indent);
    let inner = " ".repeat(indent + 2);
    let line = if row { "row" } else { "column" };
    match kind {
        0 => format!("{pad}view {main}=60\n"),
        1 => format!("{pad}view {main}=60 padding=6\n"),
        2 => format!("{pad}view {main}=60 padding=5 box-sizing=\"content-box\"\n"),
        3 => format!("{pad}view {main}=50 border-width=3\n"),
        4 => format!("{pad}view {main}=\"30%\"\n"),
        5 => format!("{pad}view padding=8\n"),
        6 => format!("{pad}text \"hello wide world\"\n"),
        7 => format!("{pad}view padding=4\n{inner}text \"inner words\"\n"),
        8 => format!("{pad}view {main}=60 flex-shrink=0\n"),
        9 => format!("{pad}view {main}=60 flex-shrink=2 padding=3\n"),
        10 => format!(
            "{pad}scroll\n{inner}text \"one\"\n{inner}text \"two\"\n{inner}text \"three\"\n"
        ),
        11 => format!(
            "{pad}{line} padding=2\n{inner}view {main}=40\n{inner}view {main}=30 padding=4\n"
        ),
        12 => format!("{pad}view {main}=60 min-{main}=50\n"),
        13 => format!("{pad}button \"Go\"\n"),
        14 => format!("{pad}view {main}=60 padding=4 border-width=2 box-sizing=\"content-box\"\n"),
        _ => format!("{pad}view {main}=70 padding=10\n{inner}text \"padded\"\n"),
    }
}

const KINDS: u32 = 16;

/// A deterministic generator: one program per seed.
fn line(seed: u64) -> String {
    let mut state = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let mut next = |n: u32| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((state >> 33) % u64::from(n)) as u32
    };
    let row = next(2) == 0;
    let count = 1 + next(6) as usize;
    // An automatic main size is written as no size at all.
    let main = match (seed >= 200, row) {
        (false, _) => [0, 0, 0, 400, 200, 40][next(6) as usize],
        (true, true) => 400,
        (true, false) => 0,
    };
    let (direction, axis, cross) = if row {
        ("row", "width", "height=100")
    } else {
        ("column", "height", "width=100")
    };
    let axis = if main == 0 {
        String::new()
    } else {
        format!(" {axis}={main}")
    };
    let padding = ["", " padding=5", " padding=3 border-width=2"]
        [next(if seed >= 200 { 2 } else { 3 }) as usize];
    let mut source = format!("component App\n  view\n    {direction}{axis} {cross}{padding}\n");
    // From seed 200 on, rows hold only boxes of known size and columns no border or
    // percentage, so that most lines are admitted.
    const FIXED: [u32; 3] = [0, 8, 13];
    const PLAIN: [u32; 13] = [0, 1, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15];
    for _ in 0..count {
        let kind = match (seed >= 200, row) {
            (false, _) => next(KINDS),
            (true, true) => FIXED[next(3) as usize],
            (true, false) => PLAIN[next(13) as usize],
        };
        source += &item(kind, row, 6);
    }
    source
}

#[test]
fn generated_flex_lines_lay_out_the_same_frames_in_both_engines() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            let mut tally = Tally::default();
            for seed in 0..600 {
                let source = line(seed);
                let name = format!("{seed}\t{}", source.replace('\n', "|"));
                tally.note(&name, outcome(&source, 0));
            }
            let failures = tally.check("lines", 200);
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        })
        .unwrap()
        .join()
        .unwrap();
}
