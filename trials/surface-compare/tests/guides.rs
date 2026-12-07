//! The two starter guides teach the same semantics at the same length:
//! their words and their estimated tokens are within 5 % of each other,
//! their prose is the same outside code, and neither they nor any task
//! names another framework or a person.

use std::path::Path;

fn guide(surface: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("guides").join(format!("{surface}.md"));
    std::fs::read_to_string(path).unwrap()
}

/// Whitespace-separated words that hold a letter or a digit.
fn words(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

fn within(a: usize, b: usize, percent: usize) -> bool {
    a.abs_diff(b) * 100 <= a.min(b) * percent
}

/// The prose outside code blocks, with the surface's name removed.
fn prose(text: &str) -> String {
    let mut out = String::new();
    for (i, part) in text.split("```").enumerate() {
        if i % 2 == 0 {
            out.push_str(
                &part.replace("the Contract spelling", "").replace("the TSX-like spelling", ""),
            );
        }
    }
    out
}

/// FNV-1a over a lowercased word, so that the list below names nothing.
fn hash(word: &str) -> u64 {
    word.to_lowercase()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Other frameworks' names, hashed.
const DENIED: &[u64] = &[
    0x891dadf305deccbc,
    0xcf04d8de19fce023,
    0x69481b194f0b2f23,
    0x0578e93af24b06e8,
    0x82f2379605277a69,
    0x57e77ae7c889bd1e,
    0x9c1524f87b47e482,
    0x6a5a62bedf345b16,
    0x2b7c45a4759314eb,
    0xf7e93ab5954d7d52,
    0x069c433e8cd3e939,
    0xa139ab620f30dd7a,
    0x2273e3ed435b50d5,
    0x5049a1312aa2506f,
    0x5bdfdcba52bafe78,
    0x2ceaa607ba426679,
    0xa2e332f31467a849,
    0x0d5304a2c4303437,
    0x7cbd0628589ad468,
    0x2699cc5181d855a4,
    0xa5c7e15fcd21665a,
    0x7b1ab4a8f232f79d,
    0x1389d84a5cd0ce9b,
    0xb77cfdada8376b84,
    0x0b0e3ab4160db2a4,
];

/// Personal first names, hashed: a fixture's people are neutral labels
/// ("Sample User", "Member Two").
const PEOPLE: &[u64] = &[
    0xe6f79c19051ffb05,
    0x08a63907b54dda3e,
    0x86c58d605734c2bd,
    0xa738c5ce86e93331,
    0x508b2abb65a03907,
    0x004d4419134a0a54,
    0xafbc913b09910c72,
    0x85544d67309d1dbf,
    0xc30af418f069fe45,
    0xcf9ba346994a2806,
    0x3a6011c5a15375e1,
    0xeb2e69ddf8456d97,
    0xf747aed881264a29,
    0xea1e3c79a2bb50ef,
    0xbb810084b0434837,
    0xffde1da6d73a1720,
    0x2b3baab47172d58e,
    0xee3a14c7c22c7c0e,
    0x41db10de29615b5c,
    0x987395de5a6c6651,
    0x1f3b51a2ce7ee956,
    0x6e85b1d39fe9482b,
    0x79c5db82dae8e205,
    0x665cf190bf59a282,
    0xefab401dc3acc14e,
    0x2b6b41579b05c21d,
    0x913cac111985f0ac,
    0x34ed5338463ec1b6,
    0x868489a8cb835c9d,
    0xa35a13781141a233,
    0x5ce007a9f1d12f0f,
    0x2c56166efeb5557e,
    0xcfc9137b2912f5d0,
    0xa98e0eb4f3efe4fb,
    0x8f80069807bd578e,
    0xdb4717b414fefae5,
    0xcd07a5ea5c423991,
    0x6454a00d5daef5a8,
    0xfb0a1ecefe84cace,
    0xb79453fff6a291a6,
    0xbf778dad69746b2a,
    0x907ecea4e17882a5,
    0xeb2478ddf83d328f,
    0x41861bde29192e0e,
    0x242baf513b2cec41,
    0xb1b60fadf294722e,
    0x5ea0d61948720c40,
    0xf393c2492a44cb33,
    0x66e9c544ac47a685,
    0x11f6c7eab5c8813b,
    0xbf487dad694cdf38,
    0x3c24ecbad17d9e4b,
    0x61fbb44c20666ae1,
    0xe748ac1905646d5d,
    0x07f4381917562dc6,
    0x6089c4ef8d6e380b,
    0xc316f79351a44527,
    0xc3abc6a4fe3b39a5,
    0xbc71fbb648841084,
    0xa3683978114e2021,
    0x849a6d83aada5c25,
    0x002b1819132cd92a,
    0x56f9b1194465958b,
    0x96bcca83b55aa4bb,
    0x57539eb440c664e1,
    0x174292768b5d74bc,
    0x3da056193638203c,
    0x2f3a7f248ca899b8,
    0x89f6cc1960ff6442,
    0x8c719a83af100434,
    0xc7216a28f72da7ed,
    0x238a56b47baca3be,
    0xa86b70e5c56ce09f,
    0xf29597910b4f082d,
    0x95ec8229ff3c6fe1,
    0xe6f098190519d58b,
    0xe7d35960e1adc18d,
    0x249575ada1ed5d77,
    0x2e2cabcc740c1af5,
    0x90f3644cf54b5fb0,
    0x907ecaa4e1787bd9,
];

/// The words of `text` whose hash is in `denied`, and any `@` mention (an
/// `@` before a name, not one inside an address or alone).
fn named(text: &str, denied: &[u64]) -> Vec<String> {
    let found = text
        .split(|c: char| !c.is_alphanumeric() && c != '@')
        .filter(|w| denied.contains(&hash(w)) || (w.starts_with('@') && w.len() > 1));
    found.map(String::from).collect()
}

/// Every file of every task, with its path below `tasks/`.
fn task_files() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tasks");
    let mut out = Vec::new();
    for task in std::fs::read_dir(&root).unwrap() {
        for f in std::fs::read_dir(task.unwrap().path()).unwrap() {
            let path = f.unwrap().path();
            let name = path.strip_prefix(&root).unwrap().display().to_string();
            out.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
    out.sort();
    out
}

/// No task names a person or another framework: its scripts, answers,
/// effects, references, seeds and specs use neutral labels.
#[test]
fn the_tasks_name_no_one() {
    let files = task_files();
    assert!(files.len() >= 6 * 9, "{} task files", files.len());
    let denied: Vec<u64> = DENIED.iter().chain(PEOPLE).copied().collect();
    for (name, text) in &files {
        assert_eq!(named(text, &denied), Vec::<String>::new(), "tasks/{name}");
    }
    // The seed: a fixture holding a denied word is found. The word is a
    // neutral sentinel, denied by this test alone, so no name is written.
    const SENTINEL: &str = "Forbiddensentinel";
    let with_sentinel: Vec<u64> = denied.iter().copied().chain([hash(SENTINEL)]).collect();
    let seeded = files[0].1.replacen("\n", &format!("\n  type \"name\" \"{SENTINEL}\"\n"), 1);
    assert_eq!(named(&seeded, &with_sentinel), [SENTINEL]);
    assert_eq!(named(&seeded, &denied), Vec::<String>::new());
}

#[test]
fn the_guides_are_balanced_and_name_no_one() {
    let (c, t) = (guide("contract"), guide("tsx"));
    let (wc, wt) = (words(&c), words(&t));
    assert!(within(wc, wt, 5), "words: {wc} against {wt}");
    assert!(
        within(c.len() / 4, t.len() / 4, 5),
        "estimated tokens: {} against {}",
        c.len() / 4,
        t.len() / 4
    );
    assert_eq!(prose(&c), prose(&t), "the guides' prose differs");
    assert_eq!(c.matches("```").count(), t.matches("```").count());
    let denied: Vec<u64> = DENIED.iter().chain(PEOPLE).copied().collect();
    for (name, text) in [("contract", &c), ("tsx", &t)] {
        assert_eq!(named(text, &denied), Vec::<String>::new(), "{name}.md");
    }
}

/// The seeds: a guide with an extra section is out of balance, and a
/// denied word is found, so each check above can fail.
#[test]
fn the_guide_checks_refuse_their_seeds() {
    let (c, t) = (guide("contract"), guide("tsx"));
    let longer = format!("{t}\n{}", &t[..t.len() / 10]);
    assert!(!within(words(&c), words(&longer), 5));
    assert_ne!(prose(&c), prose(&t.replacen("Each screen", "Every screen", 1)));
    assert_eq!(named("a spelling of it", &[hash("spelling")]), ["spelling"]);
    assert_eq!(named("ask @someone", &[]), ["@someone"]);
}
