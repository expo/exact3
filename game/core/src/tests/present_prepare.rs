//! Preparation refuses faults before any committed state moves.
use super::*;
use crate::*;
use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
const PENDING: &[&str] = &[];
#[cfg(debug_assertions)]
#[path = "present_publication.rs"]
mod publication;
fn acceptance(name: &str, passes: bool) {
    assert_eq!(passes, !PENDING.contains(&name), "{name}");
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Member;
#[derive(Clone, Copy, Default, Data)]
struct Amount(u32);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen(u32);
#[derive(Clone, Debug, PartialEq)]
struct Named(String);
/// A look that holds a token: the token's other holders are the looks alive.
#[derive(Clone, Debug, PartialEq)]
struct Held(Rc<u32>);
/// A look whose clone panics, as game code may.
#[derive(Debug, PartialEq)]
struct Brittle;
impl Clone for Brittle {
    fn clone(&self) -> Brittle {
        panic!("a look whose clone panics");
    }
}
components! { saved: [Member], resources: [Amount], looks: [Seen, Named, Held, Brittle], }
struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Amount(0));
        for _ in 0..3 {
            w.spawn(Member);
        }
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
}
/// The scene with a list that declares tracks, so a present keeps deadlines;
/// `LATE` reads them after publication.
struct TrackedScene<const LATE: bool>;
mod tracked {
    use crate::*;
    /// A chime, whose track no scene here declares: its list installs the keeper.
    #[derive(Clone, Debug, PartialEq)]
    pub(super) struct Chime(pub Track<f32>);
    components! { tracks: [Chime(0)], }
}
impl<const LATE: bool> Game for TrackedScene<LATE> {
    type Args = ();
    fn registration() -> Registration {
        let registration = Scene::registration().list(tracked::list());
        #[cfg(debug_assertions)]
        if LATE {
            return registration.seed_deadlines(DeadlineFault::ReadAfterPublication);
        }
        registration
    }
    fn setup(w: &mut World, _: &()) {
        Scene::setup(w, &());
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
}
#[derive(PartialEq)]
struct Snapshot {
    outside: Dependencies,
    epochs: Vec<u32>,
    since: Revision,
    groups: Vec<GroupReads>,
}
#[derive(PartialEq)]
struct GroupReads {
    scopes: Vec<Dependencies>,
    users: Vec<(Dep, u32)>,
    columns: Vec<[u32; 3]>,
    kinds: Vec<u32>,
}
fn dependencies(s: &Scopes) -> Snapshot {
    let groups = s
        .groups
        .iter()
        .map(|g| {
            let mut reads = Vec::new();
            for page in &g.scopes.pages {
                for i in page * 512..page * 512 + 512 {
                    if let Some(scope) = g.scope(i) {
                        reads.push(scope.reads.clone());
                    }
                }
            }
            if let Some(scope) = &g.world {
                reads.push(scope.reads.clone());
            }
            GroupReads {
                scopes: reads,
                users: g.users.keys().copied().collect(),
                columns: g.columns.clone(),
                kinds: g.kinds.clone(),
            }
        })
        .collect();
    Snapshot {
        outside: s.outside.clone(),
        epochs: s.outside_epochs.clone(),
        since: s.since,
        groups,
    }
}
fn observable(a: &Looks, b: &Looks) -> bool {
    a.first_unlike(b).is_none()
}
struct Harness {
    sim: Sim,
    looks: Looks,
    scopes: Scopes,
}
fn harness() -> Harness {
    Harness {
        sim: Sim::new::<Scene>((), 1, Identity::default()).unwrap(),
        looks: Looks::default(),
        scopes: Scopes::default(),
    }
}
fn tracked_harness<const LATE: bool>() -> Harness {
    Harness {
        sim: Sim::new::<TrackedScene<LATE>>((), 1, Identity::default()).unwrap(),
        looks: Looks::default(),
        scopes: Scopes::default(),
    }
}
fn drive(sim: &mut Harness, call: impl FnOnce(&Read, &mut Present, &Settings)) {
    present(
        Read {
            world: &sim.sim.world,
            epochs: &sim.sim.epochs,
            recorder: None,
        },
        &mut sim.looks,
        &mut sim.scopes,
        &Settings::default(),
        call,
        None,
    );
}
fn read_scene(w: &Read, p: &mut Present, failure: u8) {
    let _ = w.resource::<Amount>();
    p.each_always::<Member>(w, |e, _, out| {
        let n = w.resource::<Amount>().0;
        if e.index == 2 && failure == 1 {
            panic!("scope failure");
        }
        if failure != 4 {
            out.look(Seen(n));
        }
    });
    if failure == 2 {
        panic!("outside failure");
    }
    p.each_always::<Member>(w, |_, _, out| {
        if failure == 3 {
            out.look(Seen(4));
        }
    });
}
fn outside_atomic(failure: u8, seed: bool) -> bool {
    let mut sim = harness();
    drive(&mut sim, |w, p, _| read_scene(w, p, 0));
    #[cfg(debug_assertions)]
    if seed {
        sim.scopes.inject(PresentFault::ClearOutsideReads);
    }
    let _ = seed;
    let before = dependencies(&sim.scopes);
    let looks = sim.looks.clone();
    sim.sim.edit(|w| {
        w.resource_mut::<Amount>().0 = 1;
        w.teleport(Entity {
            index: 0,
            generation: 0,
        });
    });
    let pending = sim.sim.world.breaks.borrow().clone();
    let result = catch_unwind(AssertUnwindSafe(|| {
        drive(&mut sim, |w, p, _| {
            if failure == 4 {
                let _ = catch_unwind(AssertUnwindSafe(|| read_scene(w, p, 1)));
            } else {
                read_scene(w, p, failure);
            }
        })
    }));
    assert!(failure == 4 || result.is_err());
    dependencies(&sim.scopes) == before
        && observable(&sim.looks, &looks)
        && *sim.sim.world.breaks.borrow() == pending
}
#[test]
fn every_abort_preserves_committed_dependencies() {
    for failure in 1..=4 {
        acceptance("outside", outside_atomic(failure, false));
    }
}

#[derive(Default)]
struct Control {
    clone: Cell<u32>,
    until: Cell<u32>,
    drop_value: Cell<Option<(u32, u32)>>,
}
struct Fragile {
    value: u32,
    copy: u32,
    control: Rc<Control>,
}
impl Clone for Fragile {
    fn clone(&self) -> Self {
        let n = self.control.clone.get();
        if n > 0 {
            self.control.clone.set(n - 1);
            assert!(n != 1, "clone failure");
        }
        Self {
            value: self.value,
            copy: self.copy + 1,
            control: self.control.clone(),
        }
    }
}
impl PartialEq for Fragile {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}
impl Drop for Fragile {
    fn drop(&mut self) {
        if self.control.drop_value.get() == Some((self.value, self.copy)) {
            self.control.drop_value.set(None);
            panic!("drop failure");
        }
    }
}
impl exact_game_store::Component for Fragile {
    const ID: u64 = 0x123456;
    const LIST: exact_game_store::ListId = exact_game_store::ListId(99);
    const INDEX: u32 = 0;
    const CLASS: exact_game_store::Class = exact_game_store::Class::Look;
    const LISTED: exact_game_store::Listed = exact_game_store::Listed::by_the_list_macro();
}
impl Look for Fragile {
    fn until(&self) -> Option<Tick> {
        let n = self.control.until.get();
        if n > 0 {
            self.control.until.set(n - 1);
            assert!(n != 1, "until failure");
        }
        Some(Tick(u64::from(self.value)))
    }
}
fn fragile_scene(w: &Read, p: &mut Present, control: &Rc<Control>, value: u32, remove: bool) {
    let _ = w.resource::<Amount>();
    let _ = w.alive(Entity {
        index: 100 + value,
        generation: 0,
    });
    p.each_always::<Member>(w, |e, _, out| {
        let _ = w.resource::<Amount>();
        let _ = w.alive(Entity {
            index: e.index + value,
            generation: 0,
        });
        if !remove || e.index != 1 {
            out.look(Fragile {
                value: value + e.index,
                copy: 0,
                control: control.clone(),
            });
        }
    });
}
fn preparation_atomic(until: bool, seed: bool) -> bool {
    let make = match (until, seed) {
        (false, _) => harness,
        (true, false) => tracked_harness::<false>,
        (true, true) => tracked_harness::<true>,
    };
    let scene = |w: &Read, p: &mut Present, c: &Rc<Control>, value| {
        if until {
            fragile_scene(w, p, c, value, false);
        } else {
            p.each_always::<Member>(w, |_, _, out| {
                let _ = w.resource::<Amount>();
                out.instance(&value).look(Fragile {
                    value,
                    copy: 0,
                    control: c.clone(),
                });
            });
        }
    };
    let mut sim = make();
    let control = Rc::new(Control::default());
    let mut clean = make();
    let quiet = Rc::new(Control::default());
    drive(&mut clean, |w, p, _| scene(w, p, &quiet, 0));
    clean.sim.edit(|w| {
        w.resource_mut::<Amount>().0 += 1;
        w.teleport(Entity {
            index: 0,
            generation: 0,
        })
    });
    drive(&mut sim, |w, p, _| scene(w, p, &control, 0));
    let looks = sim.looks.clone();
    let deps = dependencies(&sim.scopes);
    let deadlines = crate::deadlines::seen(&sim.scopes, &sim.looks);
    sim.sim.edit(|w| {
        w.resource_mut::<Amount>().0 += 1;
        w.teleport(Entity {
            index: 0,
            generation: 0,
        })
    });
    let pending = sim.sim.world.breaks.borrow().clone();
    assert_ne!(deps.since, sim.sim.world.store.revision());
    #[cfg(debug_assertions)]
    if seed && !until {
        sim.scopes.inject(PresentFault::CloneDuringPublish);
    }
    if until {
        control.until.set(3);
    } else {
        control.clone.set(3);
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        drive(&mut sim, |w, p, _| scene(w, p, &control, 10))
    }));
    assert!(result.is_err());
    let ok = observable(&sim.looks, &looks)
        && dependencies(&sim.scopes) == deps
        && crate::deadlines::seen(&sim.scopes, &sim.looks) == deadlines
        && *sim.sim.world.breaks.borrow() == pending;
    control.clone.set(0);
    control.until.set(0);
    drive(&mut sim, |w, p, _| scene(w, p, &control, 10));
    drive(&mut clean, |w, p, _| scene(w, p, &quiet, 10));
    // A retried insertion has a fresh internal slot lifetime.
    ok && sim.looks == clean.looks
        && sim
            .looks
            .changes(0)
            .map(|c| (c.owner(), c.look(), c.change()))
            .eq(clean
                .looks
                .changes(0)
                .map(|c| (c.owner(), c.look(), c.change())))
        && dependencies(&sim.scopes) == dependencies(&clean.scopes)
        && crate::deadlines::seen(&sim.scopes, &sim.looks)
            == crate::deadlines::seen(&clean.scopes, &clean.looks)
        && sim.looks.changes(looks.serial()).count() == if until { 3 } else { 6 }
        && sim.looks.breaks() == pending
}
#[test]
fn a_third_clone_cannot_publish_a_prefix() {
    acceptance("clone", preparation_atomic(false, false));
}
/// A look whose deadline panics as a present reads it leaves the looks, the
/// pending breaks and the deadlines as they were; the next present publishes
/// what a present that never failed does.
#[test]
fn a_deadline_cannot_consume_a_pending_break() {
    acceptance("until", preparation_atomic(true, false));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_deadlines_read_after_publication_are_refused() {
    assert!(!preparation_atomic(true, true));
}

#[cfg(debug_assertions)]
fn bulk_scene(w: &Read, p: &mut Present, n: u32, swapped: bool) {
    let stage = |out: &mut GlobalOut, start: u32| {
        for i in (start..start + n).rev() {
            let _ = w.alive(Entity {
                index: i,
                generation: 0,
            });
            out.instance(&i).look(Seen(i));
        }
    };
    p.global(|out| stage(out, if swapped { n } else { 0 }));
    p.global(|out| stage(out, if swapped { 0 } else { n }));
}
#[cfg(debug_assertions)]
fn handoff_cost(n: u32, seed: bool) -> bool {
    let mut sim = harness();
    drive(&mut sim, |w, p, _| bulk_scene(w, p, n, false));
    sim.scopes.settings = None;
    sim.scopes.reset();
    if seed {
        sim.scopes.inject(PresentFault::ScanHandoff);
    }
    drive(&mut sim, |w, p, _| bulk_scene(w, p, n, true));
    let comparisons = sim.scopes.work().judgments;
    println!(
        "handoff N={n} comparisons={comparisons} bound={} seed={seed}",
        8 * n
    );
    sim.looks.len() == 2 * n as usize && comparisons <= u64::from(8 * n)
}
#[cfg(debug_assertions)]
#[test]
fn bulk_handoff_judgment_is_linear() {
    for n in [32, 256] {
        acceptance("handoff", handoff_cost(n, false));
    }
}

#[cfg(debug_assertions)]
pub(super) fn staged_bytes(s: &Scopes) -> usize {
    s.staging.retained_bytes()
        + (s.active.capacity() + s.targets.capacity()) * std::mem::size_of::<usize>()
        + s.staging
            .iter()
            .map(|r| {
                r.index.0.as_ref().map_or(0, |index| {
                    std::mem::size_of_val(&**index) + index.retained_storage().0
                }) + r.key_peak.saturating_mul(2).max(8)
                    + r.rows.capacity() * std::mem::size_of::<Declaration>()
                    + r.keys.capacity() * std::mem::size_of::<RowKey>()
                    + r.rows
                        .iter()
                        .map(|(key, v, _)| {
                            std::mem::size_of_val(&**v)
                                + match &key.0 {
                                    Owner::Instance { key, .. } => key.len(),
                                    _ => 0,
                                }
                        })
                        .sum::<usize>()
                    + r.reads.other.capacity() * std::mem::size_of::<Dep>()
                    + r.reads.own.capacity() * 8
            })
            .sum::<usize>()
}
#[cfg(debug_assertions)]
fn contraction(n: u32, seed: bool) -> bool {
    let mut sim = harness();
    drive(&mut sim, |w, p, _| bulk_scene(w, p, n, false));
    let before = staged_bytes(&sim.scopes);
    if seed {
        sim.scopes.inject(PresentFault::RetainDeclarations);
    }
    let mut ok = true;
    for now in [n / 8, 1] {
        for _ in 0..1 {
            sim.scopes.settings = None;
            drive(&mut sim, |w, p, _| bulk_scene(w, p, now, false));
        }
        let bytes = staged_bytes(&sim.scopes);
        let bound = 2
            * now as usize
            * 4
            * (std::mem::size_of::<Declaration>() + std::mem::size_of::<Dep>() + 56);
        println!("contraction N={n} live={now} bytes={before}->{bytes} bound={bound} seed={seed}");
        ok &= bytes <= bound;
    }
    ok
}
#[cfg(debug_assertions)]
#[test]
fn staged_storage_follows_current_declarations() {
    for n in [64, 512] {
        acceptance("storage", contraction(n, false));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_cleared_outside_reads_are_refused() {
    for failure in 1..=4 {
        assert!(!outside_atomic(failure, true));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_handoff_scan_is_refused() {
    for n in [32, 256] {
        assert!(!handoff_cost(n, true));
    }
}

fn drop_atomic(remove: bool) -> bool {
    let mut sim = harness();
    let mut clean = harness();
    let control = Rc::new(Control::default());
    let quiet = Rc::new(Control::default());
    for (s, c) in [(&mut sim, &control), (&mut clean, &quiet)] {
        for n in [0, 10] {
            drive(s, |w, p, _| fragile_scene(w, p, c, n, false));
        }
        s.sim.edit(|w| {
            w.resource_mut::<Amount>().0 += 1;
            w.teleport(Entity {
                index: 0,
                generation: 0,
            })
        });
    }
    control
        .drop_value
        .set(Some(if remove { (11, 0) } else { (0, 1) }));
    let result = catch_unwind(AssertUnwindSafe(|| {
        drive(&mut sim, |w, p, _| {
            fragile_scene(w, p, &control, 20, remove)
        })
    }));
    control.drop_value.set(None);
    drive(&mut clean, |w, p, _| {
        fragile_scene(w, p, &quiet, 20, remove)
    });
    let ok = result.is_err()
        && observable(&sim.looks, &clean.looks)
        && dependencies(&sim.scopes) == dependencies(&clean.scopes)
        && !sim.scopes.unfinished
        && sim.sim.world.breaks.borrow().is_empty();
    drive(&mut sim, |w, p, _| {
        fragile_scene(w, p, &control, 20, remove)
    });
    drive(&mut clean, |w, p, _| {
        fragile_scene(w, p, &quiet, 20, remove)
    });
    ok && observable(&sim.looks, &clean.looks)
}
#[test]
fn dropping_replaced_and_removed_values_leaves_a_complete_present() {
    for remove in [false, true] {
        assert!(drop_atomic(remove), "remove={remove}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_uncontracted_staging_is_refused() {
    for n in [64, 512] {
        assert!(!contraction(n, true));
    }
}
#[cfg(debug_assertions)]
#[test]
fn seeded_clone_in_publication_is_refused() {
    assert!(!preparation_atomic(false, true));
}

#[cfg(debug_assertions)]
fn key_scratch_contracts(n: usize, seed: bool) -> bool {
    let mut sim = harness();
    if seed {
        sim.scopes.inject(PresentFault::RetainDeclarations);
    }
    let large = "k".repeat(n);
    for key in [large.as_str(), "k", "k"] {
        sim.scopes.settings = None;
        drive(&mut sim, |_, p, _| {
            p.global(|out| {
                out.instance(key).look(Seen(1));
            });
        });
    }
    let capacity = std::mem::take(&mut sim.scopes.staging[0].writer)
        .into_bytes()
        .capacity();
    println!("key scratch N={n} capacity={capacity} bound=32 seed={seed}");
    capacity <= 32
}
#[cfg(debug_assertions)]
#[test]
fn a_short_key_releases_a_large_writing_scratch() {
    for n in [131_072, 1_048_576] {
        acceptance("key scratch", key_scratch_contracts(n, false));
    }
}
#[cfg(debug_assertions)]
#[test]
fn seeded_retained_key_scratch_is_refused() {
    for n in [131_072, 1_048_576] {
        assert!(!key_scratch_contracts(n, true));
    }
}
#[cfg(debug_assertions)]
fn exhausted_diagnostics(seed: bool) -> bool {
    let mut sim = harness();
    let mut clean = harness();
    for s in [&mut sim, &mut clean] {
        drive(s, |w, p, _| read_scene(w, p, 0));
        s.sim.edit(|w| {
            w.resource_mut::<Amount>().0 += 1;
        });
    }
    sim.scopes.work.set(PresentWork {
        scope_slots: u64::MAX - 1,
        lookups: u64::MAX,
        page_probes: u64::MAX,
        row_probes: u64::MAX,
        ..PresentWork::default()
    });
    if seed {
        sim.scopes.inject(PresentFault::CheckedCounters);
    }
    drive(&mut clean, |w, p, _| read_scene(w, p, 4));
    let result = catch_unwind(AssertUnwindSafe(|| {
        drive(&mut sim, |w, p, _| read_scene(w, p, 4))
    }));
    result.is_ok()
        && !sim.scopes.unfinished
        && observable(&sim.looks, &clean.looks)
        && dependencies(&sim.scopes) == dependencies(&clean.scopes)
        && sim.scopes.work().scope_slots == u64::MAX
}
#[cfg(debug_assertions)]
#[test]
fn diagnostic_exhaustion_cannot_interrupt_publication() {
    acceptance("diagnostics", exhausted_diagnostics(false));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_checked_diagnostics_are_refused() {
    assert!(!exhausted_diagnostics(true));
}

#[cfg(debug_assertions)]
fn reused_look_slot(seed: bool) {
    let mut sim = harness();
    if seed {
        sim.scopes.inject(PresentFault::StaleLookSlot);
    }
    for state in 0..4 {
        sim.scopes.settings = None;
        let before = sim.looks.clone();
        let result = catch_unwind(AssertUnwindSafe(|| {
            drive(&mut sim, |_, p, _| {
                p.global(|out| {
                    if state == 0 || state == 3 {
                        out.instance("a").look(Seen(10));
                    }
                });
                p.global(|out| {
                    if state >= 2 {
                        out.instance("b").look(Seen(20));
                    }
                });
            });
        }));
        if seed && state == 3 {
            let refusal = result.expect_err("a stale slot must refuse ownership");
            let message = refusal.downcast_ref::<String>().unwrap();
            assert!(
                message.contains("declare owner") && message.contains("declare it in one scope")
            );
            assert!(
                observable(&sim.looks, &before),
                "a refused present publishes nothing"
            );
            assert_eq!(sim.looks.serial(), before.serial());
        } else {
            result.unwrap();
        }
    }
    let values = sim
        .looks
        .instances::<Seen>()
        .map(|(_, v)| v.0)
        .collect::<Vec<_>>();
    assert_eq!(values, if seed { vec![20] } else { vec![10, 20] });
}
#[cfg(debug_assertions)]
#[test]
fn a_declaration_cannot_reuse_another_rows_slot() {
    reused_look_slot(false);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_stale_slot_is_refused() {
    reused_look_slot(true);
}

/// After a present, no staged value of a look with a destructor is left to drop.
#[cfg(debug_assertions)]
fn staged_dropped(seed: bool) -> bool {
    let mut sim = harness();
    if seed {
        sim.scopes.seed(PresentSeed::KeepStaged);
    }
    for n in 0..3 {
        drive(&mut sim, |w, p, _| {
            p.each_always::<Member>(w, |_, _, out| {
                out.look(Named(n.to_string()));
            })
        });
    }
    let staged = sim.scopes.staging.iter().flat_map(|run| &run.rows);
    let mut held = staged.filter(|(_, value, _)| {
        let value: &dyn std::any::Any = &**value;
        value
            .downcast_ref::<Buffer<Named>>()
            .is_some_and(|b| b.0.is_some())
    });
    held.next().is_none()
}
#[cfg(debug_assertions)]
#[test]
fn staged_values_with_destructors_are_dropped_after_publication() {
    assert!(staged_dropped(false));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_staged_values_left_to_the_next_present_are_refused() {
    assert!(!staged_dropped(true));
}

/// A scope that declares another look in its last one's place removes the last one.
#[cfg(debug_assertions)]
fn keys_in_place(seed: bool) -> bool {
    let mut sim = harness();
    if seed {
        sim.scopes.seed(PresentSeed::AssumeSameKeys);
    }
    for n in 0..2 {
        drive(&mut sim, |w, p, _| {
            p.each_always::<Member>(w, |_, _, out| {
                match n {
                    0 => out.look(Seen(0)),
                    _ => out.look(Named("x".into())),
                };
            })
        });
    }
    let seen = (0..3).filter_map(|index| {
        sim.looks.get::<Seen>(Entity {
            index,
            generation: 0,
        })
    });
    sim.looks.len() == 3 && seen.count() == 0
}
#[cfg(debug_assertions)]
#[test]
fn a_scope_that_changes_a_key_in_place_removes_the_last() {
    assert!(keys_in_place(false));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_keys_taken_as_unchanged_are_refused() {
    assert!(!keys_in_place(true));
}

/// A value compared as it is staged is compared with its own row: here its old
/// slot holds another entity's equal look by then.
#[cfg(debug_assertions)]
fn prejudged_own_row(seed: bool) -> bool {
    let mut sim = harness();
    if seed {
        sim.scopes.seed(PresentSeed::PrejudgeAnyRow);
    }
    // Entity 0's row goes, entity 1's takes its slot, then entity 0 declares again.
    for declared in [&[0][..], &[], &[1], &[0, 1, 2]] {
        drive(&mut sim, |w, p, _| {
            p.each_always::<Member>(w, |e, _, out| {
                if declared.contains(&e.index) {
                    out.look(Seen(7));
                }
            })
        });
    }
    let entity = |index| Entity {
        index,
        generation: 0,
    };
    let seen = |index| sim.looks.get::<Seen>(entity(index)).copied();
    (seen(0), seen(1), seen(2)) == (Some(Seen(7)), Some(Seen(7)), Some(Seen(7)))
}
#[cfg(debug_assertions)]
#[test]
fn a_value_compared_as_staged_is_compared_with_its_own_row() {
    assert!(prejudged_own_row(false));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_a_comparison_with_whatever_holds_the_slot_is_refused() {
    assert!(!matches!(
        catch_unwind(AssertUnwindSafe(|| prejudged_own_row(true))),
        Ok(true)
    ));
}

/// A present that aborted after staging a look with a destructor, retried with
/// scopes that declare none: the abort, the retry and one more present leave none
/// of the staged looks alive. The abort is in the callback, before anything is
/// prepared, or in preparation, after the first scope's insertion is cloned.
#[cfg(debug_assertions)]
fn retried_releases_staged(prepared: bool, seed: Option<PresentSeed>) -> bool {
    let mut sim = harness();
    if let Some(seed) = seed {
        sim.scopes.seed(seed);
    }
    let token = Rc::new(0);
    let once = |sim: &mut Harness, n: u32, held: Option<&Rc<u32>>| {
        drive(sim, |w, p, _| {
            p.each_always::<Member>(w, |e, _, out| {
                out.look(Seen(n));
                match (held, e.index) {
                    (None, _) => {}
                    (Some(token), 0) => {
                        out.look(Held(token.clone()));
                    }
                    (Some(_), _) if prepared => {
                        out.look(Brittle);
                    }
                    (Some(_), _) => panic!("a scope that panics before preparation"),
                }
            })
        })
    };
    once(&mut sim, 0, None);
    let aborted = catch_unwind(AssertUnwindSafe(|| once(&mut sim, 1, Some(&token))));
    once(&mut sim, 2, None);
    once(&mut sim, 3, None);
    aborted.is_err() && Rc::strong_count(&token) == 1
}
#[cfg(debug_assertions)]
#[test]
fn a_retried_present_releases_what_the_aborted_one_staged() {
    assert!(retried_releases_staged(false, None));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_cleanup_forgotten_when_a_scope_is_prepared_again_is_refused() {
    assert!(!retried_releases_staged(
        false,
        Some(PresentSeed::ForgetPendingCleanup)
    ));
}
#[cfg(debug_assertions)]
#[test]
fn a_retried_present_releases_what_the_aborted_preparation_cloned() {
    assert!(retried_releases_staged(true, None));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_prepared_spares_left_by_the_cleanup_are_refused() {
    assert!(!retried_releases_staged(
        true,
        Some(PresentSeed::KeepSpares)
    ));
}
#[cfg(debug_assertions)]
#[path = "present_values.rs"]
mod values;

#[cfg(debug_assertions)]
#[path = "present_reads.rs"]
mod reads;

#[test]
fn duplicate_ownership_abandons_the_dense_arrival_before_the_swap() {
    let mut sim = harness();
    let draw = |p: &mut Present, n: u32, duplicate: bool| {
        p.global(|out| {
            for key in 0..n {
                out.instance(&key).look(Seen(key));
            }
        });
        p.global(|out| {
            if duplicate {
                out.instance(&(n - 1)).look(Seen(0));
            }
        });
    };
    drive(&mut sim, |_, p, _| draw(p, 2, false));
    let before = sim.looks.clone();
    sim.scopes.settings = None;
    let failure = catch_unwind(AssertUnwindSafe(|| {
        drive(&mut sim, |_, p, _| draw(p, 256, true));
    }))
    .expect_err("two owners of the last arriving key must refuse the batch");
    assert!(failure
        .downcast_ref::<String>()
        .unwrap()
        .contains("declare it in one scope"));
    assert!(observable(&sim.looks, &before));
    assert_eq!(sim.looks.serial(), before.serial());
    drive(&mut sim, |_, p, _| draw(p, 256, false));
    assert_eq!(sim.looks.instances::<Seen>().count(), 256);
}
