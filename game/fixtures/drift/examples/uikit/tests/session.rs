use super::*;

#[test]
fn preview_and_interruption_preserve_the_session() {
    let mut live = Run::new(0);
    live.frame(0);
    live.wants_right = true;
    live.frame(20_000_000);
    assert!(live.held_right);
    let mut expected = Sim::load::<interactive::Drift>(&live.sim.save()).unwrap();
    expected
        .input(InputEvent {
            at: expected.tick(),
            player: Player(0),
            kind: InputKind::Released("right".into()),
        })
        .unwrap();
    expected.advance(1, &Settings::default());
    live.pause();
    assert!(!live.held_right);
    let before = (live.sim.hash(), live.sim.tick());
    for (level, bodies, cell) in [(0, 256, 2), (1, 256, 0), (2, 64, 2)] {
        let preview = map(level);
        assert_eq!(preview.tick().0, 0);
        let cells: Vec<_> = preview
            .world()
            .query::<&Transform>()
            .iter()
            .filter_map(|(e, _)| preview.looks().get::<Sprite>(e))
            .map(|s| s.region.clone())
            .collect();
        assert_eq!(cells.len(), bodies);
        assert_eq!(cells[0], Region::Cell(cell));
    }
    live.frame(8_000_000_000);
    assert_eq!((live.sim.hash(), live.sim.tick()), before);
    live.frame(8_014_000_000);
    assert!(!live.held_right);
    assert_eq!(live.sim.tick().0, before.1 .0 + 1);
}
