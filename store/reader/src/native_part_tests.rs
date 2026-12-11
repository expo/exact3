use super::*;

fn part(first: u8, last: u8, file: u32, offset: u64, length: u32) -> Named {
    Named {
        first: alloc::vec![first],
        last: alloc::vec![last],
        file,
        offset,
        length,
        ..Named::default()
    }
}

/// Two runs in two files, a table page in each; then each damage §2.6 names.
fn cases() -> Vec<(&'static str, Vec<(u32, u64, u64)>, Vec<Vec<Named>>)> {
    let files = alloc::vec![(2, 20_000, 9_000 + 4_096), (3, 12_000, 7_000 + 4_096)];
    let runs = alloc::vec![
        alloc::vec![part(1, 3, 2, 4_096, 4_000), part(5, 9, 2, 8_096, 5_000)],
        alloc::vec![part(0, 9, 3, 4_096, 7_000)],
    ];
    let mut out = alloc::vec![("sound", files.clone(), runs.clone())];
    let mut damaged = |name, change: &dyn Fn(&mut Vec<(u32, u64, u64)>, &mut Vec<Vec<Named>>)| {
        let (mut f, mut r) = (files.clone(), runs.clone());
        change(&mut f, &mut r);
        out.push((name, f, r));
    };
    damaged("a part in a file the slot does not list", &|_, r| {
        r[1][0].file = 4
    });
    damaged("a part past its file's published end", &|f, _| {
        f[1].1 = 11_000
    });
    damaged("two named ranges that overlap", &|f, r| {
        r[0][1].offset = 7_096;
        f[0].1 = 20_000;
    });
    damaged("intervals out of order in a run", &|_, r| {
        r[0][1].first = alloc::vec![2]
    });
    damaged("referenced bytes the parts do not sum to", &|f, _| {
        f[0].2 += 1
    });
    out
}

fn pages() -> Vec<(u32, u64, u64)> {
    alloc::vec![(2, 16_000, 4_096), (3, 0x2c00, 4_096)]
}

fn refused(checks: Checks) -> Vec<&'static str> {
    cases()
        .into_iter()
        .filter(|(_, files, runs)| !checked(files, runs, &pages(), &[], checks))
        .map(|(name, ..)| name)
        .collect()
}

#[test]
fn each_part_check_refuses_its_damage() {
    let names: Vec<_> = cases().iter().map(|c| c.0).collect();
    assert_eq!(refused(Checks::Sound), names[1..]);
}

/// A file of parts and a value file with two pointers into it; then each damage §2.7
/// names.
fn value_cases() -> Vec<(&'static str, Vec<(u32, u64, u64)>, Vec<(u32, u64, u64)>)> {
    let files = alloc::vec![(2, 20_000, 9_000), (5, 12_000 | VALUES, 7_904)];
    let values = alloc::vec![(5, 4_096, 4_000), (5, 8_096, 3_904)];
    let mut out = alloc::vec![("sound", files.clone(), values.clone())];
    let mut damaged =
        |name, change: &dyn Fn(&mut Vec<(u32, u64, u64)>, &mut Vec<(u32, u64, u64)>)| {
            let (mut f, mut v) = (files.clone(), values.clone());
            change(&mut f, &mut v);
            out.push((name, f, v));
        };
    damaged("a pointer into a file of parts", &|_, v| v[0].0 = 2);
    damaged("a pointer into a file the slot does not list", &|_, v| {
        v[0].0 = 7
    });
    damaged("a pointer past its file's published end", &|f, _| {
        f[1].1 = 11_000 | VALUES
    });
    damaged("a pointer into the header unit", &|_, v| v[0].1 = 96);
    damaged("two pointers that overlap", &|_, v| v[1].1 = 7_096);
    damaged("referenced bytes the pointers do not sum to", &|f, _| {
        f[1].2 += 1
    });
    damaged("a pointer past the batch limit", &|f, v| {
        let huge = MAX_BATCH as u64 + 1;
        f[1].1 = (4_096 + huge + 3_904) | VALUES;
        f[1].2 = huge + 3_904;
        v[0].2 = huge;
        v[1].1 = 4_096 + huge;
    });
    out
}

#[test]
fn each_value_check_refuses_its_damage() {
    let cases = value_cases();
    let refused: Vec<_> = (cases.iter())
        .filter(|(_, files, values)| !values_checked(files, values))
        .map(|c| c.0)
        .collect();
    let names: Vec<_> = cases.iter().map(|c| c.0).collect();
    assert_eq!(refused, names[1..]);
}

#[test]
fn seeded_reader_that_does_not_check_overlap_accepts_two_named_ranges_that_overlap() {
    let missed = refused(Checks::OverlapUnchecked);
    assert!(
        !missed.contains(&"two named ranges that overlap"),
        "{missed:?}"
    );
}
