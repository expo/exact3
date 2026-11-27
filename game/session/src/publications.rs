use crate::{Refusal, Session};
use exact_game_core::{publish::PublicationChange, Lifetime, Publish, Sim};
use std::collections::HashMap;

/// A host cursor: withdrawals discard cached bytes; reset reconciles every name.
#[derive(Default)]
pub struct PublicationReader {
    history: Option<Lifetime>,
    serial: u64,
    reset: u64,
    epoch: u64,
    snapshot: bool,
    values: Vec<Publish>,
    names: HashMap<&'static str, usize>,
    #[cfg(debug_assertions)]
    work: [usize; 3],
}
impl PublicationReader {
    fn accept(
        &mut self,
        change: &PublicationChange,
        reset: bool,
        each: &mut dyn FnMut(&PublicationChange),
    ) {
        #[cfg(debug_assertions)]
        {
            self.work[0] += 1;
            self.work[1] += 1;
        }
        let at = self.names.get(change.name()).copied();
        if let Some(value) = change.value() {
            if !reset
                && at.is_some_and(|at| {
                    self.values[at].born() == value.born()
                        && self.values[at].bytes() == value.bytes()
                })
            {
                return;
            }
            match at {
                Some(at) => self.values[at] = value.clone(),
                None => {
                    self.names.insert(value.name(), self.values.len());
                    self.values.push(value.clone());
                }
            }
        } else if let Some(at) = at {
            self.names.remove(change.name());
            self.values.swap_remove(at);
            if let Some(moved) = self.values.get(at) {
                self.names.insert(moved.name(), at);
            }
        } else {
            return;
        }
        #[cfg(debug_assertions)]
        {
            self.work[2] += 1;
        }
        each(change);
    }
    fn history(&mut self, sim: &Sim) -> u64 {
        if self.history.as_ref() != Some(sim.lifetime()) || self.reset != sim.looks().reset_serial()
        {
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
                #[cfg(debug_assertions)]
                {
                    self.work[0] += 1;
                    self.work[1] += 1;
                }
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
                #[cfg(debug_assertions)]
                {
                    self.work[1] += 1;
                }
                if let Some(value) = looks.publication(changed.name()) {
                    self.accept(&PublicationChange::stated(value.clone()), false, each);
                } else {
                    self.accept(&PublicationChange::withdrawn(changed.name()), false, each);
                }
            }
        }
        self.snapshot = false;
        self.serial = looks.serial();
    }
    /// Retained record and payload counts for the development cost check.
    #[cfg(debug_assertions)]
    pub fn retained(&self) -> (usize, usize) {
        (
            self.values.len(),
            self.values.iter().map(|p| p.bytes().len()).sum(),
        )
    }
    /// Visits, name lookups and callbacks since this reader was attached.
    #[cfg(debug_assertions)]
    pub fn work(&self) -> [usize; 3] {
        self.work
    }
}
impl Session {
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
                for name in &NAMES[..names as usize] {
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
    fn counted(visuals: u32, names: u32, scan: bool) {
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
                    reader.work[0] += 1;
                }
            }
            reader.take(&sim, &mut |_| {});
            let work = std::array::from_fn::<_, 3, _>(|i| reader.work()[i] - before[i]);
            let n = if tick == 1 { 0 } else { names as usize };
            println!("publications={names} visuals={visuals} tick={tick} work={work:?}");
            assert_eq!(
                work,
                [n, 2 * n, n],
                "visits and lookups follow changed publications"
            );
        }
    }
    #[test]
    fn work_follows_publications_at_eightfold_sizes() {
        for (visuals, names) in [(1_000, 8), (8_000, 64)] {
            counted(visuals, names, false);
            assert!(std::panic::catch_unwind(|| counted(visuals, names, true)).is_err());
        }
    }
}
