//! A move a host holds for the next tick is pending state of the world (LLP 1183.008.000
//! W2): a save, a checkpoint and a fork hold it, and a load and a restore give it back,
//! still held. A save of a world that holds none is what it was without the rule.
use exact_game_core::*;

#[derive(Clone, Copy, Default, Data)]
struct Trail(u64);
components! { resources: [Trail] }

/// A game that folds every pointer event it admits into its saved state.
struct Trails;
impl Game for Trails {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Trail(0));
    }
    fn tick(w: &mut World, input: &Input, _: &()) {
        let mut seen = w.resource::<Trail>().0;
        for p in input.player(Player(0)).pointers() {
            seen = seen.rotate_left(7) ^ (p.position[0] as u64).wrapping_add(p.phase as u64);
        }
        w.resource_mut::<Trail>().0 = seen;
    }
}

fn pointer(at: u64, phase: PointerPhase, x: i32) -> InputEvent {
    let pointer = Pointer {
        position: [x, 0],
        view_size: [64, 64],
        view: 0,
        phase,
        ray: None,
    };
    let kind = InputKind::Pointer(pointer);
    InputEvent {
        at: Tick(at),
        player: Player(0),
        kind,
    }
}

/// What a host does when a tick runs: queues what is held, then runs the tick.
fn commit(sim: &mut Sim) -> u64 {
    for held in std::mem::take(sim.held_moves()) {
        sim.input(held).unwrap();
    }
    sim.step(1);
    sim.hash()
}

#[test]
fn a_held_move_is_kept_by_a_save_a_checkpoint_and_a_fork() {
    let mut sim = Sim::new::<Trails>((), 3, Identity::default()).unwrap();
    sim.hold_confirmation();
    sim.input(pointer(0, PointerPhase::Down, 1)).unwrap();
    sim.step(1);
    let (bare, unmoved) = (sim.save(), commit(&mut sim.checkpoint().open()));
    let moved = pointer(1, PointerPhase::Move, 9);
    sim.held_moves().push(moved.clone());
    let held_hash = sim.hash();
    let saved = sim.save();
    assert_ne!(saved, bare, "a save holds the move");
    let mut loaded = Sim::load::<Trails>(&saved).unwrap();
    assert_eq!(
        loaded.save(),
        saved,
        "a load gives back what its save holds"
    );
    let budget = ForkBudget { ticks: 1, bytes: 0 };
    let mut fork = sim.fork(budget).unwrap();
    let checkpoint = sim.checkpoint();
    for other in [&mut loaded, &mut fork] {
        assert_eq!(other.held_moves(), &vec![moved.clone()]);
    }
    assert_eq!(checkpoint.open().hash(), held_hash);
    for other in [&loaded, &fork] {
        assert_eq!(other.hash(), held_hash);
    }
    let straight = commit(&mut sim);
    assert_ne!(straight, unmoved, "the move changes the world");
    sim.restore(&checkpoint).unwrap();
    assert_eq!(sim.hash(), held_hash);
    assert_eq!(sim.held_moves(), &vec![moved], "a restore gives it back");
    for other in [&mut sim, &mut loaded, &mut fork] {
        assert_eq!(commit(other), straight);
    }
}

#[test]
fn a_save_that_holds_no_move_is_what_it_was() {
    let mut sim = Sim::new::<Trails>((), 3, Identity::default()).unwrap();
    sim.input(pointer(0, PointerPhase::Down, 1)).unwrap();
    sim.step(1);
    let bare = sim.save();
    sim.held_moves().push(pointer(1, PointerPhase::Move, 9));
    assert_ne!(sim.save(), bare);
    sim.held_moves().clear();
    assert_eq!(sim.save(), bare);
    let hash = sim.hash();
    sim.held_moves().push(pointer(1, PointerPhase::Move, 9));
    assert_ne!(sim.hash(), hash, "the hash covers a held move");
}

fn held_hash(configure: impl Fn(&mut Sim)) {
    let mut sim = Sim::new::<Trails>((), 3, Identity::default()).unwrap();
    sim.input(pointer(0, PointerPhase::Down, 1)).unwrap();
    sim.step(1);
    configure(&mut sim);
    let bare = sim.hash();
    for (player, view) in [(2, 3), (1, 4), (2, 0), (0, 0)] {
        let mut event = pointer(1, PointerPhase::Move, 9);
        event.player = Player(player);
        if let InputKind::Pointer(p) = &mut event.kind {
            p.view = view;
        }
        sim.held_moves().push(event);
    }
    let hash = sim.hash();
    assert_ne!(hash, bare, "held moves determine the future");
    sim.held_moves().reverse();
    assert_eq!(sim.hash(), hash, "held moves hash by player and view");
    assert_eq!(sim.hash_uncached(), hash);
    assert_eq!(Sim::load::<Trails>(&sim.save()).unwrap().hash(), hash);
    sim.held_moves().clear();
    assert_eq!(sim.hash(), bare, "an empty held list preserves every pin");
}

#[test]
fn held_moves_hash_canonically() {
    held_hash(|_| {});
}

fn admission(configure: impl Fn(&mut Sim)) {
    for phase in [PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel] {
        let mut sim = Sim::new::<Trails>((), 3, Identity::default()).unwrap();
        sim.input(pointer(0, PointerPhase::Down, 1)).unwrap();
        sim.step(1);
        sim.held_moves().push(pointer(1, PointerPhase::Move, 9));
        let mut other = pointer(1, PointerPhase::Move, 4);
        other.player = Player(1);
        sim.held_moves().push(other.clone());
        configure(&mut sim);
        sim.input(pointer(1, phase, 10)).unwrap();
        assert_eq!(
            sim.held_moves(),
            &[other],
            "an admission consumes its held slot alone"
        );
    }
}

#[test]
fn an_admission_consumes_the_held_move_it_supersedes() {
    admission(|_| {});
}

#[cfg(debug_assertions)]
#[test]
fn seeded_held_moves_omitted_from_the_hash_are_refused() {
    let refused = std::panic::catch_unwind(|| {
        held_hash(|s| s.inject_input_fault(InputFault::HashOmitsHeldMoves))
    });
    assert!(refused.is_err(), "the held moves were absent from the hash");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_admission_leaving_the_saved_slot_is_refused() {
    let refused = std::panic::catch_unwind(|| {
        admission(|s| s.inject_input_fault(InputFault::AdmissionKeepsHeldMove))
    });
    assert!(refused.is_err(), "the saved held slot was not consumed");
}

#[cfg(exact_game_two_contacts)]
#[test]
fn two_contacts_keep_their_own_anchors_through_a_save_and_either_release_order() {
    use ContactSlot::{First, Second};
    let contact = |at, slot, phase, x| {
        let mut sample = pointer(at, phase, x);
        let InputKind::Pointer(pointer) = sample.kind else {
            unreachable!()
        };
        sample.kind = InputKind::Contact(slot, pointer);
        sample
    };
    for (released, held, held_x) in [(First, Second, 90), (Second, First, 10)] {
        let mut sim = Sim::new::<Trails>((), 3, Identity::default()).unwrap();
        sim.input(contact(0, First, PointerPhase::Down, 10))
            .unwrap();
        sim.input(contact(0, Second, PointerPhase::Down, 90))
            .unwrap();
        sim.step(1);
        let mut restored = Sim::load::<Trails>(&sim.save()).unwrap();
        let mut checkpoint = sim.checkpoint().open();
        for run in [&mut sim, &mut restored, &mut checkpoint] {
            run.input(contact(1, released, PointerPhase::Up, 30))
                .unwrap();
            run.input(contact(1, held, PointerPhase::Move, 40)).unwrap();
            assert_eq!(run.slot_anchor(Player(0), 0, released), None);
            assert_eq!(run.slot_anchor(Player(0), 0, held), Some([held_x, 0]));
            run.step(1);
            assert_eq!(run.slot_anchor(Player(0), 0, held), Some([held_x, 0]));
            run.input(contact(2, held, PointerPhase::Cancel, 40))
                .unwrap();
            run.step(1);
            assert_eq!(run.slot_anchor(Player(0), 0, held), None);
        }
        assert_eq!(restored.hash(), sim.hash());
        assert_eq!(checkpoint.hash(), sim.hash());
    }
}
