//! The part table (§2.4): lookups and rewrites counted in pages at two sizes a hundredfold
//! apart, refusals of torn and foreign pages, and the root's sums.
use super::super::table::{Pages, Ref, Sums, Table, PAGE};
use super::super::{Part, Seed};
use super::model::{held, key, metas, Random, Row, Run};
use exact_store_api::Refusal;
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

/// Pages kept in memory, appended to one file, with the reads and writes counted.
#[derive(Default)]
pub(super) struct Memory {
    pages: HashMap<u64, Vec<u8>>,
    end: u64,
    pub reads: Vec<u64>,
    pub writes: usize,
}

impl Pages for Memory {
    fn read(&mut self, at: Ref) -> Result<Vec<u8>, Refusal> {
        self.reads.push(at.offset);
        Ok(self.pages.get(&at.offset).cloned().unwrap_or_default())
    }

    fn write(&mut self, page: &[u8]) -> Result<(u32, u64), Refusal> {
        assert_eq!(page.len(), PAGE);
        self.writes += 1;
        self.end += PAGE as u64;
        self.pages.insert(self.end, page.to_vec());
        Ok((7, self.end))
    }
}

fn part(n: u64, file: u32, r: &mut Random) -> Part {
    let deletes = r.below(40);
    let stretch = r.below(deletes + 1).max(u64::from(deletes > 0));
    Part {
        file,
        offset: n << 18,
        length: 54_272 + r.below(200_000) as u32,
        checksum: r.next() as u32,
        first: key(1, n * 10).to_vec(),
        last: key(1, n * 10 + 9).to_vec(),
        rows: 300 + r.below(1000),
        deletes,
        stretch,
        leading_deletes: stretch,
        trailing_deletes: (deletes - stretch).min(stretch),
        values: r.below(1 << 24),
        named: r.next(),
    }
}

fn table(parts: &[Part], seed: Seed) -> (Table<Memory>, Ref) {
    let mut table = Table::new(Memory::default());
    table.seed = seed;
    let root = table.rewrite(None, &[], parts).unwrap().expect("a root");
    (table, root)
}

fn summed(parts: &[Part]) -> Sums {
    let mut sums = Sums::default();
    parts.iter().for_each(|p| sums.add(Sums::of(p)));
    sums
}

pub(super) fn check_stretch(
    table: &mut Table<Memory>,
    root: Ref,
    run: &Run,
    case: &str,
) -> Result<(), String> {
    let (mut flat, mut stretch) = (0, 0);
    for row in run.iter().flat_map(|part| part.rows.iter()) {
        stretch = if row.delete { stretch + 1 } else { 0 };
        flat = flat.max(stretch);
    }
    let stored = table.sums(root).map_err(|e| e.to_string())?;
    let (leading, trailing) = (
        run.iter()
            .flat_map(|h| h.rows.iter())
            .take_while(|r| r.delete)
            .count() as u64,
        run.iter()
            .rev()
            .flat_map(|h| h.rows.iter().rev())
            .take_while(|r| r.delete)
            .count() as u64,
    );
    if stored.stretch != flat {
        return Err(format!(
            "{case}: the part table reports a delete stretch of {} where a flat scan finds {flat}",
            stored.stretch,
        ));
    }
    if (stored.leading_deletes, stored.trailing_deletes) != (leading, trailing) {
        return Err(format!(
            "{case}: the part table has delete stretches of {} and {} at its ends, where a flat scan finds {leading} and {trailing}",
            stored.leading_deletes, stored.trailing_deletes,
        ));
    }
    Ok(())
}

fn delete_part(
    n: usize,
    deletes: impl IntoIterator<Item = bool>,
    file: &mut u32,
) -> super::model::Held {
    let rows = deletes
        .into_iter()
        .enumerate()
        .map(|(i, delete)| Row {
            key: key(0, (n * 16 + i) as u64),
            version: 1,
            delete,
            raw_bytes: 64,
            charge: 64,
        })
        .collect();
    held(rows, file)
}

fn stretches(seed: Seed) -> Result<(), String> {
    let mut r = Random(17);
    for (count, level) in [(2, 0), (3, 0), (96, 1), (5_000, 2)] {
        let mut file = 0;
        let mut run: Run = (0..count)
            .map(|n| {
                let rows = if n == 0 || n + 1 == count || count == 2 {
                    1
                } else {
                    1 + r.below(7) as usize
                };
                delete_part(n, (0..rows).map(|_| true), &mut file)
            })
            .collect();
        let (mut table, root) = table(&metas(&run), seed);
        assert_eq!(table.pages.pages[&root.offset][0], level);
        check_stretch(
            &mut table,
            root,
            &run,
            &format!("{count} parts at level {level}"),
        )?;

        // Replace a middle part with a put between two delete stretches, then remove
        // the put and insert more deletes at the same key.
        let middle = count / 2;
        let before = table.sums(root).unwrap();
        let with_put = delete_part(middle, [true, false, true], &mut file);
        let remove = [run[middle].part.first.clone()];
        run[middle] = with_put;
        let changed = table
            .rewrite(Some(root), &remove, &[run[middle].part.clone()])
            .unwrap()
            .unwrap();
        check_stretch(&mut table, changed, &run, "after inserting a put")?;
        assert_eq!(
            table.sums(root).unwrap(),
            before,
            "the caller can keep the old root"
        );
        let removed = table.rewrite(Some(changed), &remove, &[]).unwrap().unwrap();
        run.remove(middle);
        check_stretch(
            &mut table,
            removed,
            &run,
            "after removing the part with a put",
        )?;
        run.insert(middle, delete_part(middle, [true; 5], &mut file));
        let inserted = table
            .rewrite(Some(removed), &[], &[run[middle].part.clone()])
            .unwrap()
            .unwrap();
        check_stretch(
            &mut table,
            inserted,
            &run,
            "after inserting a part of deletes",
        )?;
    }
    Ok(())
}

#[test]
fn the_root_matches_a_flat_delete_scan_across_parts_and_rewrites() {
    stretches(Seed::None).unwrap();
}

#[test]
fn seeded_counting_stretches_only_within_entries_is_refused() {
    let refusal = stretches(Seed::PartStretchOnly).unwrap_err();
    assert!(
        refusal.contains("a delete stretch of 1 where a flat scan finds 2"),
        "{refusal}",
    );
    println!("{refusal}");
}

#[test]
fn a_leaf_holds_41_parts_with_nine_byte_keys() {
    for (count, level) in [(41, 0), (42, 1)] {
        let (table, root) = table(&parts(count), Seed::None);
        assert_eq!(table.pages.pages[&root.offset][0], level, "{count} parts");
    }
}

/// Pages a lookup reads, and of them leaves, for keys spread over the table.
fn lookups(parts: &[Part], seed: Seed) -> Result<(usize, usize), String> {
    let (mut table, root) = table(parts, seed);
    let mut r = Random(parts.len() as u64);
    let (mut most, mut leaves) = (0, 0);
    for _ in 0..200 {
        let p = &parts[r.below(parts.len() as u64) as usize];
        let key = if r.below(2) == 0 { &p.first } else { &p.last };
        table.pages.reads.clear();
        let found = table.lookup(root, key).map_err(|e| e.to_string())?;
        if found.as_ref() != Some(p) {
            return Err(format!("a lookup of {key:?} finds {found:?}"));
        }
        let reads = std::mem::take(&mut table.pages.reads);
        let leaf = reads
            .iter()
            .filter(|at| table.pages.pages[*at][0] == 0)
            .count();
        (most, leaves) = (most.max(reads.len()), leaves.max(leaf));
    }
    let height = usize::from(table.pages.pages[&root.offset][0]) + 1;
    if most != height || leaves != 1 {
        return Err(format!("{} parts: a lookup reads {most} pages, {leaves} of them leaves, in a table {height} pages high", parts.len()));
    }
    Ok((most, height))
}

fn parts(count: u64) -> Vec<Part> {
    let mut r = Random(count);
    (0..count).map(|n| part(n, 1, &mut r)).collect()
}

#[test]
fn a_lookup_reads_one_page_a_level_and_one_leaf() {
    for count in [1_000, 100_000] {
        let (pages, height) = lookups(&parts(count), Seed::None).unwrap();
        println!(
            "{count} parts: a lookup reads {pages} pages, one of them a leaf; height {height}"
        );
    }
}

#[test]
fn seeded_lookup_that_scans_leaves_is_refused() {
    println!(
        "ScanLeaves: {}",
        lookups(&parts(100_000), Seed::ScanLeaves).unwrap_err()
    );
}

/// Replaces `k` adjacent parts and counts the pages written against the pages on the
/// lookup paths of their keys; then checks the table against the list it should hold.
fn rewrite(count: u64, k: usize, seed: Seed) -> Result<(usize, u128), String> {
    let mut list = parts(count);
    let (mut table, root) = table(&list, seed);
    let mut r = Random(count + 1);
    let at = r.below(count - k as u64) as usize;
    let mut paths = BTreeSet::new();
    for p in &list[at..at + k] {
        table.pages.reads.clear();
        table.lookup(root, &p.first).unwrap();
        paths.extend(table.pages.reads.drain(..));
    }
    let remove: Vec<Vec<u8>> = list[at..at + k].iter().map(|p| p.first.clone()).collect();
    let insert: Vec<Part> = (at..at + k).map(|n| part(n as u64, 2, &mut r)).collect();
    list.splice(at..at + k, insert.iter().cloned());
    table.pages.writes = 0;
    let started = Instant::now();
    let root = table
        .rewrite(Some(root), &remove, &insert)
        .unwrap()
        .expect("a root");
    let micros = started.elapsed().as_micros();
    let written = table.pages.writes;
    if written > paths.len() {
        return Err(format!("{count} parts: changing {k} adjacent parts writes {written} pages where their leaves and ancestors are {}", paths.len()));
    }
    if table.parts(root).unwrap() != list || table.sums(root).unwrap() != summed(&list) {
        return Err(format!(
            "{count} parts: the rewritten table does not list the parts it should"
        ));
    }
    Ok((written, micros))
}

#[test]
fn a_rewrite_writes_the_changed_leaves_and_their_ancestors() {
    for count in [1_000, 100_000] {
        for k in [1, 4, 40] {
            let (written, micros) = rewrite(count, k, Seed::None).unwrap();
            println!("{count} parts: {k} adjacent replaced, {written} pages written, {micros} µs");
        }
    }
}

#[test]
fn seeded_rewrite_of_the_whole_table_is_refused() {
    println!(
        "WholeTable: {}",
        rewrite(1_000, 4, Seed::WholeTable).unwrap_err()
    );
}

#[test]
fn edits_keep_the_list_and_the_roots_sums() {
    let mut r = Random(3);
    let mut list = parts(2_000);
    let (mut table, mut root) = table(&list, Seed::None);
    assert_eq!(table.sums(root).unwrap(), summed(&list));
    for round in 0..200 {
        let at = r.below(list.len() as u64) as usize;
        let k = (r.below(30) as usize).min(list.len() - at);
        let remove: Vec<Vec<u8>> = list[at..at + k].iter().map(|p| p.first.clone()).collect();
        let fresh = r.below(40) as usize;
        let base = 10_000 + round * 100;
        let insert: Vec<Part> = (0..fresh)
            .map(|n| part(base + n as u64, 3, &mut r))
            .collect();
        list.drain(at..at + k);
        list.extend(insert.iter().cloned());
        list.sort_by(|a, b| a.first.cmp(&b.first));
        root = match table.rewrite(Some(root), &remove, &insert).unwrap() {
            Some(root) => root,
            None => break,
        };
        assert_eq!(table.parts(root).unwrap(), list, "round {round}");
        assert_eq!(table.sums(root).unwrap(), summed(&list), "round {round}");
    }
    let missing = [key(9, 9).to_vec()];
    assert!(
        table.rewrite(Some(root), &missing, &[]).is_err(),
        "a removal naming no part is refused"
    );
    assert_eq!(table.parts(root).unwrap(), list);
    assert_eq!(table.sums(root).unwrap(), summed(&list));
}

#[test]
fn torn_and_foreign_pages_are_refused() {
    let list = parts(1_000);
    let (mut table, root) = table(&list, Seed::None);
    let key = &list[500].first;
    table.pages.reads.clear();
    table.lookup(root, key).unwrap();
    let leaf = *table.pages.reads.last().unwrap();
    let other = *table
        .pages
        .pages
        .keys()
        .find(|&&at| at != leaf && table.pages.pages[&at][0] == 0)
        .unwrap();
    let kept = table.pages.pages[&leaf].clone();
    table.pages.pages.get_mut(&leaf).unwrap()[PAGE / 2] ^= 1;
    let torn = table.lookup(root, key).unwrap_err();
    let foreign = table.pages.pages[&other].clone();
    table.pages.pages.insert(leaf, foreign);
    let foreign = table.lookup(root, key).unwrap_err();
    table.pages.pages.insert(leaf, kept);
    assert_eq!(table.lookup(root, key).unwrap().as_ref(), Some(&list[500]));
    println!("torn: {torn}; foreign: {foreign}");
}

/// Pages appended to a file of the platform's file system and read back by offset.
struct Disk(std::fs::File, u64);

impl Pages for Disk {
    fn read(&mut self, at: Ref) -> Result<Vec<u8>, Refusal> {
        use std::os::unix::fs::FileExt;
        let mut page = vec![0; PAGE];
        let read = self.0.read_exact_at(&mut page, at.offset);
        read.map_err(|_| crate::format::damage("a page could not be read"))?;
        Ok(page)
    }

    fn write(&mut self, page: &[u8]) -> Result<(u32, u64), Refusal> {
        use std::os::unix::fs::FileExt;
        let wrote = self.0.write_all_at(page, self.1);
        wrote.map_err(|_| crate::format::damage("a page could not be written"))?;
        self.1 += PAGE as u64;
        Ok((1, self.1 - PAGE as u64))
    }
}

#[test]
fn a_table_in_a_real_file_lists_and_finds_its_parts() {
    let path = std::env::temp_dir().join(format!("exact-store-parts-{}", std::process::id()));
    let file = std::fs::File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut table = Table::new(Disk(file, 0));
    let mut list = parts(5_000);
    let root = table.rewrite(None, &[], &list).unwrap().unwrap();
    let remove: Vec<Vec<u8>> = list[100..110].iter().map(|p| p.first.clone()).collect();
    let insert: Vec<Part> = (100..110).map(|n| part(n, 2, &mut Random(n))).collect();
    list.splice(100..110, insert.iter().cloned());
    let root = table
        .rewrite(Some(root), &remove, &insert)
        .unwrap()
        .unwrap();
    assert_eq!(table.parts(root).unwrap(), list);
    assert_eq!(table.sums(root).unwrap(), summed(&list));
    for p in list.iter().step_by(97) {
        assert_eq!(table.lookup(root, &p.last).unwrap().as_ref(), Some(p));
    }
    let length = std::fs::metadata(&path).unwrap().len();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(length, table.pages.1, "every page written is appended once");
}

#[test]
fn checksum_instructions_and_tables_match_through_4200_bytes() {
    use crate::format::{checksum_by, Checksum, Wide};

    let mut random = Random(0x5eed_4200);
    let mut bytes = [0; 4208];
    bytes.fill_with(|| random.next() as u8);
    let table = Wide::new();
    let selected = Wide::for_reads();
    for offset in 0..8 {
        for length in 0..=4200 {
            let data = &bytes[offset..offset + length];
            let mut scalar = Checksum::default();
            scalar.update(data);
            let expected = scalar.finish();
            assert_eq!(
                checksum_by(Some(&table), data),
                expected,
                "tables: {offset}/{length}"
            );
            assert_eq!(
                checksum_by(Some(&selected), data),
                expected,
                "selected: {offset}/{length}"
            );
        }
    }
    assert_eq!(checksum_by(Some(&selected), b"123456789"), 0xe306_9283);
}

fn encode_inner_page(level: u8, child_key: &[u8], child: Ref) -> (Vec<u8>, u32) {
    let mut page = vec![0u8; PAGE];
    page[0] = level;
    page[2..4].copy_from_slice(&1u16.to_le_bytes());
    let mut at = 60usize;
    page[at..at + 2].copy_from_slice(&(child_key.len() as u16).to_le_bytes());
    at += 2;
    page[at..at + child_key.len()].copy_from_slice(child_key);
    at += child_key.len();
    page[at..at + 4].copy_from_slice(&child.file.to_le_bytes());
    at += 4;
    page[at..at + 8].copy_from_slice(&child.offset.to_le_bytes());
    at += 8;
    page[at..at + 4].copy_from_slice(&child.checksum.to_le_bytes());
    let sum = crate::format::checksum(&[&page[..PAGE - 4]]);
    page[PAGE - 4..].copy_from_slice(&sum.to_le_bytes());
    (page, sum)
}

#[test]
fn cyclic_and_overdeep_part_tables_return_cannot_recover() {
    use super::super::table::Decoded;

    // 1. Over-deep page (level > 32) is refused at decode time.
    let dummy = Ref {
        file: 7,
        offset: 4096,
        checksum: 0,
    };
    let (deep_page, deep_sum) = encode_inner_page(33, b"a", dummy);
    let deep_ref = Ref {
        checksum: deep_sum,
        ..dummy
    };
    assert!(matches!(
        Decoded::read(deep_ref, &deep_page, |b| crate::format::checksum(&[b])),
        Err(Refusal::CannotRecover { .. })
    ));

    // 2. Self-referential / equal-level inner page (level 1 -> level 1) is refused across all
    //    traversals instead of looping, overflowing the stack, or exhausting memory.
    let target_offset = 4096u64;
    let mut mem = Memory::default();
    let (p2_bytes, p2_sum) = encode_inner_page(
        1,
        b"a",
        Ref {
            file: 7,
            offset: target_offset,
            checksum: 0,
        },
    );
    let p2_ref = Ref {
        file: 7,
        offset: target_offset * 2,
        checksum: p2_sum,
    };
    let (p1_bytes, p1_sum) = encode_inner_page(1, b"a", p2_ref);
    let p1_ref = Ref {
        file: 7,
        offset: target_offset,
        checksum: p1_sum,
    };
    mem.pages.insert(p1_ref.offset, p1_bytes);
    mem.pages.insert(p2_ref.offset, p2_bytes);

    let mut tbl = Table::new(mem);
    assert!(matches!(
        tbl.lookup(p1_ref, b"a"),
        Err(Refusal::CannotRecover { .. })
    ));
    let mut keys = [(b"a".as_slice(), 0usize)];
    assert!(matches!(
        tbl.groups(p1_ref, &mut keys, &mut |_, _, _| Ok(())),
        Err(Refusal::CannotRecover { .. })
    ));
    assert!(matches!(
        tbl.parts(p1_ref),
        Err(Refusal::CannotRecover { .. })
    ));
    assert!(matches!(
        tbl.pages(p1_ref),
        Err(Refusal::CannotRecover { .. })
    ));
    tbl.moving = Some(99);
    assert!(matches!(
        tbl.rewrite(Some(p1_ref), &[], &[]),
        Err(Refusal::CannotRecover { .. })
    ));
}
