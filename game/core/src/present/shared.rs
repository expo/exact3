//! A column read by several presentation scopes.
use crate::{Read, Stored};

impl Read<'_> {
    /// Shares a summary of one component column for the lifetime of this read.
    /// Calling the returned function records the column in the calling scope.
    /// The first caller runs the query, in entity order.
    pub fn shared_fold<'a, C: Stored, T: Copy + 'a>(
        &'a self,
        initial: T,
        fold: fn(T, &C) -> T,
    ) -> impl Fn() -> T + 'a {
        let summary = std::cell::OnceCell::new();
        move || {
            self.column::<C>();
            *summary.get_or_init(|| {
                let mut total = initial;
                self.world
                    .store
                    .query::<&C>()
                    .for_each(|row| total = fold(total, row));
                total
            })
        }
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use crate::*;

    #[derive(Clone, Copy, Data)]
    struct Member(bool);
    #[derive(Clone, Copy, Data)]
    struct Source(u32);
    #[derive(Clone, Copy, PartialEq)]
    struct Answer(u32);
    components! { saved: [Member, Source], looks: [Answer], }

    struct Field<const REPEAT: bool>;
    fn sum(mut rows: Query<'_, &Source>) -> u32 {
        let mut total = 0;
        rows.for_each(|row| total += row.0);
        total
    }
    impl<const REPEAT: bool> Game for Field<REPEAT> {
        type Args = u32;
        fn registration() -> Registration {
            Registration::new().list(list())
        }
        fn setup(w: &mut World, n: &u32) {
            w.spawn(Source(3));
            w.spawn(Source(4));
            for i in 0..*n {
                w.spawn(Member(i % 2 == 0));
            }
        }
        fn tick(w: &mut World, _: &Input, _: &u32) {
            w.query::<&mut Source>().for_each(|mut row| row.0 += 1);
        }
        fn present(w: &Read, p: &mut Present, _: &Settings) {
            let shared = w.shared_fold(0, |sum, row: &Source| sum + row.0);
            p.each::<Member>(w, |_, member, out| {
                let value = if !member.0 {
                    0
                } else if REPEAT {
                    sum(w.query())
                } else {
                    shared()
                };
                out.look(Answer(value));
            });
        }
    }
    fn holds<const REPEAT: bool>(n: u32) -> u64 {
        let mut sim = Sim::new::<Field<REPEAT>>(n, 1, Identity::default()).unwrap();
        sim.present(&Settings::default());
        sim.step(1);
        sim.reset_counters();
        let report = sim.present(&Settings::default());
        let holds = sim.counters().holds_taken();
        assert_eq!(report.scopes_rerun, u64::from(n / 2));
        assert_eq!(report.changed, report.scopes_rerun);
        assert!(!report.outside_changed);
        sim.world()
            .query::<&Member>()
            .for_each_entity(|entity, member| {
                assert_eq!(
                    sim.looks().get::<Answer>(entity).unwrap().0,
                    if member.0 { 9 } else { 0 }
                );
            });
        holds
    }
    #[test]
    fn a_shared_column_is_held_once_and_wakes_only_its_readers() {
        for n in [32, 256] {
            // One hold for the members' pages and one for the summary.
            let bound = 2;
            let repeat = holds::<true>(n);
            let shared = holds::<false>(n);
            println!("{n} members: {shared} holds, repeated {repeat}");
            assert!(repeat > bound);
            assert!(shared <= bound, "{shared} holds for {n} members");
        }
    }
}
