//! The start reads each distinct set argument's places once (W10): at 32, 64 and 256 set
//! sites sharing one argument it reads one, and at 256 distinct arguments 256. The seed
//! reads each site's argument, as the start did, and exceeds the law where sites share.

use super::set_places;
use exact_plan::collection::{Operation, WriteSite};
use exact_plan::{ActionsId, Code};

/// `count` set sites, sharing one argument or each with its own, and a put between each.
fn sites(count: usize, shared: bool) -> Vec<WriteSite> {
    let site = |at: usize, operation| WriteSite {
        action: ActionsId(at as u32),
        statement_offset: 0,
        operation,
        argument: Code {
            offset: if shared { 0 } else { at as u32 * 8 },
            len: 8,
        },
        result: None,
        pending: None,
    };
    let each = (0..count).flat_map(|at| [site(at, Operation::Set), site(at, Operation::Put)]);
    each.collect()
}

/// The reads `read_once` makes of `sites`, and the places it gives each set site.
fn reads(sites: &[WriteSite], per_site: bool) -> (usize, usize) {
    let mut count = 0;
    let places = if per_site {
        let mut places = std::collections::BTreeMap::new();
        for (at, _) in sites
            .iter()
            .enumerate()
            .filter(|(_, s)| s.operation == Operation::Set)
        {
            count += 1;
            places.insert(at, vec![1]);
        }
        places
    } else {
        set_places(sites, |_| {
            count += 1;
            Some(vec![1])
        })
    };
    (count, places.len())
}

/// The law: one read a distinct set argument.
fn within(reads: usize, distinct: usize) -> bool {
    reads <= distinct
}

#[test]
fn the_start_reads_each_distinct_set_argument_once() {
    for (count, shared) in [(32, true), (64, true), (256, true), (256, false)] {
        let sites = sites(count, shared);
        let distinct = if shared { 1 } else { count };
        let started = std::time::Instant::now();
        let (read, placed) = reads(&sites, false);
        println!(
            "{count} sites, shared {shared}: {read} reads, {:?}",
            started.elapsed()
        );
        assert_eq!((read, placed), (distinct, count));
        assert!(within(read, distinct));
        let (seeded, placed) = reads(&sites, true);
        assert_eq!(placed, count);
        assert_eq!(
            within(seeded, distinct),
            !shared,
            "the seed: {seeded} reads"
        );
    }
}
