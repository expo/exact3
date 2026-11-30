use exact_game_core::{Identity, Sim, Transform};
use exact_game_lantern_isle::{LanternIsle, Piece};

#[test]
fn the_three_lantern_clearances_and_the_release_height_match_the_probes() {
    let sim = Sim::new::<LanternIsle>(Default::default(), 7, Identity::default()).unwrap();
    let mut lights = [None; 4];
    sim.world()
        .query::<(&Piece, &Transform)>()
        .for_each(|(piece, at)| {
            if let Piece::Lantern(i) = *piece {
                let p = at.0.translation;
                assert!(lights[i as usize].replace([p.x, p.y, p.z]).is_none());
            }
        });
    for (p, expected) in lights.into_iter().zip([
        [-4., 0.675, -4.],
        [0., 1.7375, 0.],
        [4., 2.7375, 4.],
        [-4., 1.3899267, 0.],
    ]) {
        let actual = p.expect("a lantern at each of the four probes");
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(x, y)| (x - y).abs() < 0.0001),
            "{actual:?}"
        );
    }
}
