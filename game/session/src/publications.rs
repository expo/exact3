use crate::{Refusal, Session};
use exact_game_core::publish::{Names, PublicationChange};
use exact_game_core::{Lifetime, Publish, Sim};

mod work;

/// A host cursor: withdrawals discard cached bytes; reset reconciles every name.
#[derive(Default)]
pub struct PublicationReader {
    history: Option<Lifetime>,
    serial: u64,
    reset: u64,
    epoch: u64,
    snapshot: bool,
    values: Vec<Publish>,
    names: Names,
    work: work::Work,
}
impl PublicationReader {
    fn accept(
        &mut self,
        change: &PublicationChange,
        reset: bool,
        each: &mut dyn FnMut(&PublicationChange),
    ) {
        self.work.accept();
        if let Some(value) = change.value() {
            if let Some(at) = self.names.get(value.name()) {
                let held = &mut self.values[at];
                if !reset && held.born() == value.born() && held.bytes() == value.bytes() {
                    return;
                }
                *held = value.clone();
            } else {
                self.names.insert(value.name(), self.values.len());
                self.values.push(value.clone());
            }
        } else if let Some(at) = self.names.remove(change.name()) {
            self.values.swap_remove(at);
            if let Some(moved) = self.values.get(at) {
                self.names.insert(moved.name(), at);
            }
        } else {
            return;
        }
        self.work.callback();
        each(change);
    }
    fn history(&mut self, sim: &Sim) -> u64 {
        let lifetime_changed = self.history.as_ref() != Some(sim.lifetime());
        if lifetime_changed || self.reset != sim.looks().reset_serial() {
            if lifetime_changed {
                self.work.new_lifetime();
            }
            self.history = Some(sim.lifetime().clone());
            self.reset = sim.looks().reset_serial();
            self.epoch = self.epoch.wrapping_add(1);
            self.snapshot = true;
        }
        self.epoch
    }
    fn take(&mut self, sim: &Sim, each: &mut dyn FnMut(&PublicationChange)) {
        let looks = sim.looks();
        self.history(sim);
        let reset = self.snapshot;
        if reset || looks.starts_over(self.serial) {
            let mut at = 0;
            while at < self.values.len() {
                let name = self.values[at].name();
                self.work.accept();
                if looks.has_publication(name) {
                    at += 1;
                } else {
                    self.accept(&PublicationChange::withdrawn(name), false, each);
                }
            }
            for value in looks.publications() {
                self.accept(&PublicationChange::stated(value.clone()), reset, each);
            }
        } else {
            for changed in looks.publication_changes(self.serial) {
                self.work.lookup();
                if let Some(value) = looks.publication(changed.name()) {
                    self.accept(&PublicationChange::stated(value.clone()), false, each);
                } else {
                    self.accept(&PublicationChange::withdrawn(changed.name()), false, each);
                }
            }
        }
        self.snapshot = false;
        self.serial = looks.serial();
        self.work.observe(looks);
    }
    /// Retained record and payload counts for the development cost check.
    #[cfg(debug_assertions)]
    pub fn retained(&self) -> (usize, usize) {
        (
            self.values.len(),
            self.values.iter().map(|p| p.bytes().len()).sum(),
        )
    }
}
impl<V: crate::ViewStorage> Session<V> {
    /// Attaches an independent reader whose first take includes every current value.
    pub fn publications(&self) -> PublicationReader {
        PublicationReader::default()
    }

    /// Identifies a snapshot independently of publication credit, including an empty history.
    pub fn publication_history(&mut self, reader: &mut PublicationReader) -> Result<u64, Refusal> {
        self.read(|sim| reader.history(sim))
    }

    /// Takes changes or a reset's whole record; refuses unmade or poisoned sessions.
    pub fn take_publications(
        &mut self,
        reader: &mut PublicationReader,
        each: &mut dyn FnMut(&PublicationChange),
    ) -> Result<(), Refusal> {
        self.read(|sim| reader.take(sim, each))
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    use exact_game_core::*;
    #[derive(Clone, Copy, Data)]
    struct Value(u32);
    #[derive(Clone, Copy, PartialEq)]
    struct Visual(u32);
    #[derive(Clone, Copy, Data)]
    struct Names(u32);
    components! { saved: [Value], looks: [Visual], resources: [Names] }
    struct Field;
    impl Game for Field {
        type Args = [u32; 2];
        fn registration() -> Registration {
            Registration::new().list(list()).list(publish::list())
        }
        fn setup(w: &mut World, &[visuals, names]: &Self::Args) {
            w.insert_resource(Names(names));
            for _ in 0..visuals {
                w.spawn(Value(0));
            }
        }
        fn tick(w: &mut World, _: &Input, _: &Self::Args) {
            w.query::<&mut Value>().for_each(|mut v| v.0 += 1);
        }
        fn present(w: &Read, p: &mut Present, _: &Settings) {
            p.each::<Value>(w, |_, v, out| {
                out.look(Visual(v.0));
            });
            p.global(|out| {
                let tick = w.tick().0 as u32;
                let names = out.resource::<Names>(w).0;
                for name in &NAMES[NAMES.len() - names as usize..] {
                    out.look(Publish::new(Publication::<u32>::named(name), &(tick / 2)));
                }
            });
        }
    }
    const NAMES: [&str; 64] = [
        "00", "01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12", "13", "14",
        "15", "16", "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29",
        "30", "31", "32", "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44",
        "45", "46", "47", "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59",
        "60", "61", "62", "63",
    ];
    fn retention(seed: bool) {
        let mut sim = Sim::new::<Field>([0, 64], 1, Identity::default()).unwrap();
        let mut reader = PublicationReader::default();
        for _ in 0..1_000 {
            sim.step(1);
            sim.present(&Settings::default());
            reader.take(&sim, &mut |_| {});
            if seed {
                reader.values.push(reader.values[0].clone());
            }
            assert_eq!(
                reader.retained(),
                (64, 256),
                "reader retains one value a name"
            );
        }
    }
    #[test]
    fn reader_retention_and_its_seed() {
        retention(false);
        assert!(std::panic::catch_unwind(|| retention(true)).is_err());
    }
    #[derive(Clone, Copy, Debug)]
    enum Operation {
        Update,
        Insert,
        Withdraw,
    }
    #[derive(Clone, Copy)]
    enum Seed {
        None,
        LinearSearch,
        WithdrawalRebuild,
    }
    fn depth(names: u32) -> u64 {
        u64::from(u32::BITS - names.saturating_sub(1).leading_zeros()) + 1
    }
    fn counted(names: u32, operation: Operation, seed: Seed) -> [u64; 7] {
        let initial = names - u32::from(matches!(operation, Operation::Insert));
        let mut sim = Sim::new::<Field>([0, initial], 1, Identity::default()).unwrap();
        sim.present(&Settings::default());
        let mut reader = PublicationReader::default();
        reader.take(&sim, &mut |_| {});
        match seed {
            Seed::None => {}
            Seed::LinearSearch => reader.names.seed_linear_search(),
            Seed::WithdrawalRebuild => reader.names.seed_withdrawal_rebuild(),
        }
        let before = reader.work();
        match operation {
            Operation::Update => sim.step(2),
            Operation::Insert => sim.edit(|w| w.resource_mut::<Names>().0 = names),
            Operation::Withdraw => sim.edit(|w| w.resource_mut::<Names>().0 = names - 1),
        }
        sim.present(&Settings::default());
        reader.take(&sim, &mut |_| {});
        let work = std::array::from_fn(|i| reader.work()[i] - before[i]);
        let n = u64::from(names);
        let changes = if matches!(operation, Operation::Update) {
            n
        } else {
            1
        };
        assert_eq!(
            work[..3],
            [changes, 2 * changes, changes],
            "visits and lookups follow changed publications"
        );
        let (core_lookups, reader_lookups, shifts) = match operation {
            Operation::Update => (2 * n, n, 0),
            Operation::Insert => (3, 2, n),
            Operation::Withdraw => (3, 2, n),
        };
        let logarithmic = depth(names);
        println!("publications={names} operation={operation:?} work={work:?}");
        assert!(
            work[3] <= core_lookups * logarithmic,
            "the core table uses at most {logarithmic} comparisons per lookup"
        );
        assert!(
            work[5] <= reader_lookups * logarithmic,
            "the reader table uses at most {logarithmic} comparisons per lookup"
        );
        assert!(
            work[4] <= shifts,
            "the core table shifts at most all {names} names on membership change"
        );
        assert!(
            work[6] <= shifts,
            "the reader table shifts at most all {names} names on membership change"
        );
        work
    }
    #[test]
    fn name_table_work_follows_publications_at_eightfold_sizes() {
        for names in [8, 64] {
            counted(names, Operation::Update, Seed::None);
            counted(names, Operation::Insert, Seed::None);
            counted(names, Operation::Withdraw, Seed::None);
        }
    }
    #[test]
    fn seeded_linear_name_search_is_refused() {
        for names in [8, 64] {
            assert!(std::panic::catch_unwind(|| {
                counted(names, Operation::Update, Seed::LinearSearch)
            })
            .is_err());
        }
    }
    #[test]
    fn seeded_withdrawal_table_rebuild_is_refused() {
        for names in [8, 64] {
            assert!(std::panic::catch_unwind(|| {
                counted(names, Operation::Withdraw, Seed::WithdrawalRebuild)
            })
            .is_err());
        }
    }

    fn turn_work(visuals: u32, names: u32, scan: bool) {
        let mut sim = Sim::new::<Field>([visuals, names], 1, Identity::default()).unwrap();
        sim.present(&Settings::default());
        let mut reader = PublicationReader::default();
        reader.take(&sim, &mut |_| {});
        for tick in 1..=2 {
            let before = reader.work();
            sim.step(1);
            sim.present(&Settings::default());
            if scan {
                for _ in sim.looks().changes(reader.serial) {
                    reader.work.seed_visual_scan();
                }
            }
            reader.take(&sim, &mut |_| {});
            let work = std::array::from_fn::<_, 7, _>(|i| reader.work()[i] - before[i]);
            let n = if tick == 1 { 0 } else { u64::from(names) };
            println!("publications={names} visuals={visuals} tick={tick} work={work:?}");
            assert_eq!(
                work[..3],
                [n, 2 * n, n],
                "reader work follows changed publications"
            );
        }
    }

    #[test]
    fn unchanged_turn_and_visual_count_do_not_add_reader_work() {
        for (visuals, names) in [(1_000, 8), (8_000, 64)] {
            turn_work(visuals, names, false);
        }
    }

    #[test]
    fn seeded_visual_scan_is_refused() {
        for (visuals, names) in [(1_000, 8), (8_000, 64)] {
            assert!(std::panic::catch_unwind(|| turn_work(visuals, names, true)).is_err());
        }
    }

    #[test]
    fn cumulative_work_crosses_u32_max_through_the_reader() {
        let mut sim = Sim::new::<Field>([0, 8], 1, Identity::default()).unwrap();
        sim.present(&Settings::default());
        let mut reader = PublicationReader::default();
        reader.take(&sim, &mut |_| {});
        sim.looks()
            .seed_publication_name_work([u64::from(u32::MAX) - 1, 0]);
        sim.step(2);
        sim.present(&Settings::default());
        reader.take(&sim, &mut |_| {});
        let work: [u64; 7] = reader.work();
        println!("counter started={} work={work:?}", u64::from(u32::MAX) - 1);
        assert!(work[3] > u64::from(u32::MAX));
    }

    #[test]
    fn replacement_world_starts_its_own_core_count() {
        let mut reader = PublicationReader::default();
        let mut first = Sim::new::<Field>([0, 8], 1, Identity::default()).unwrap();
        first.present(&Settings::default());
        reader.take(&first, &mut |_| {});
        let old_world = first.looks().publication_name_work()[0];
        let before = reader.work()[3];

        let mut replacement = Sim::new::<Field>([0, 64], 1, Identity::default()).unwrap();
        replacement.present(&Settings::default());
        reader.take(&replacement, &mut |_| {});
        let new_world = replacement.looks().publication_name_work()[0];

        println!(
            "old-world={old_world} new-world={new_world} added={}",
            reader.work()[3] - before
        );
        assert!(
            new_world > old_world,
            "the fixture exercises successful subtraction"
        );
        assert_eq!(reader.work()[3] - before, new_world);
    }
}
