use super::*;
use crate::counted::{Counted, Counts};
use std::time::Instant;

fn edit_work(store: &Counted<impl Store>, points: usize, keys: usize) -> Result<Counts, String> {
    let counts = store.take();
    if counts.seeks != 1 + 2 * keys
        || counts.gathers != 1
        || counts.returned > 1 + 2 * keys
        || counts.primary_seeks != keys
        || counts.submitted == 0
        || counts.submitted > 1 + 3 * points
        || counts.submitted > 1 + 2 * keys
        || counts.order_submitted > keys
        || counts.commits != 1
        || counts.barriers != 0
        || counts.cut_reads != 0
        || counts.order_reads > keys
        || counts.job_reads != 0
        || counts.maintenance != 0
    {
        return Err(format!("edit work exceeded its bound: {counts:?}"));
    }
    Ok(counts)
}

#[test]
fn origin_work_is_independent_of_retained_rows() {
    for size in [1_000, 8_000] {
        let dirs = Directories::default();
        let mut real = Engine::new_origin(&SCHEMA, Counted::new(store(&dirs)), APP, NAME).unwrap();
        let start = Instant::now();
        let mut head = OriginPort::open(&mut real, APP, NAME).unwrap();
        let created_in = start.elapsed();
        let creation = real.store().take();
        assert_eq!(
            (
                creation.gathers,
                creation.seeks,
                creation.commits,
                creation.returned,
                creation.submitted
            ),
            (1, 4, 1, 0, 2)
        );
        for from in (0..size).step_by(8) {
            let writes = (from..from + 8)
                .map(|i| Write::Add(row(&format!("{i:05}"), "draft")))
                .collect();
            let EditDelivery::Answer(EditReply::Committed { head: next, .. }) =
                real.edit(input(head.seq + 1, head, writes))
            else {
                panic!("a new key must be accepted");
            };
            head = next;
            edit_work(real.store(), 8, 8).unwrap();
        }
        let setup = start.elapsed();
        let started = Instant::now();
        assert_eq!(OriginPort::open(&mut real, APP, NAME), Ok(head));
        let opened_in = started.elapsed();
        let open = real.store().take();
        assert_eq!(
            (open.gathers, open.seeks, open.commits, open.returned),
            (1, 3, 0, 2)
        );
        let writes = vec![
            Write::Put(row("00001", "revised")),
            Write::Remove(key("absent")),
            Write::Remove(key("00002")),
            Write::Add(row("00002", "re-added")),
        ];
        let started = Instant::now();
        assert!(matches!(
            real.edit(input(head.seq + 1, head, writes)),
            EditDelivery::Answer(EditReply::Committed { .. })
        ));
        let edited_in = started.elapsed();
        let edit = edit_work(real.store(), 4, 3).unwrap();
        assert_eq!((edit.returned, edit.order_reads, edit.submitted), (5, 2, 5));
        println!(
            "{size} retained rows, setup {setup:?}, creation in {created_in:?}: {creation:?}, open in {opened_in:?}: {open:?}, edit in {edited_in:?}: {edit:?}",
        );
        for (cut, reverse) in [(Cut::Low, false), (Cut::High, true)] {
            let started = Instant::now();
            assert_eq!(real.read(&cut, reverse, 13).unwrap().rows.len(), 13);
            let read_in = started.elapsed();
            let read = real.store().take();
            assert_eq!((read.seeks, read.gathers, read.primary_seeks), (3, 0, 1));
            assert_eq!(
                (
                    read.order_reads,
                    read.returned,
                    read.cut_reads,
                    read.job_reads
                ),
                (13, 27, 0, 0)
            );
            assert_eq!(read.commits, 0);
            println!(
                "{size} retained rows, 13-row read reverse={reverse} in {read_in:?}: {read:?}"
            );
        }
    }
}

#[test]
fn origin_work_refuses_the_retained_primary_scan_seed() {
    use crate::durable::{Fault, FaultStore};
    for size in [1_000, 8_000] {
        let dirs = Directories::default();
        let wrapped = FaultStore::new(Counted::new(store(&dirs)));
        let mut real = Engine::new_origin(&SCHEMA, wrapped, APP, NAME).unwrap();
        let mut head = OriginPort::open(&mut real, APP, NAME).unwrap();
        for from in (0..size).step_by(8) {
            let writes = (from..from + 8)
                .map(|i| Write::Add(row(&format!("{i:05}"), "draft")))
                .collect();
            let EditDelivery::Answer(EditReply::Committed { head: next, .. }) =
                real.edit(input(head.seq + 1, head, writes))
            else {
                panic!("a new key must be accepted");
            };
            head = next;
        }
        real.store().inner().take();
        let writes = vec![Write::Put(row("00001", "changes"))];
        real.store().fault.set(Fault::ScanPrimary);
        assert!(matches!(
            real.edit(input(head.seq + 1, head, writes)),
            EditDelivery::Answer(EditReply::Committed { .. })
        ));
        let error = edit_work(real.store().inner(), 1, 1).unwrap_err();
        assert!(error.starts_with("edit work exceeded its bound"));
        assert!(error.contains(&format!("returned: {}", size + 2)));
        println!("{size} retained rows, prefix scan refused: {error}");
    }
}
