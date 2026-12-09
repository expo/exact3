//! Presentation reactivity checks for the drawn-cubes workload: a look that
//! reads `Spin` reruns on every tick while an unread transform change reruns
//! zero presentation scopes, and quantized spin changes fail to qualify as
//! changing every look.

use exact_game_compare::cubes::{CubesArgs, Seeded};
use exact_game_compare::frame::{Drawn, DrawnArgs, SpinReads, Turning};
use exact_game_core::{Identity, Settings, Sim};

#[test]
fn a_spin_read_reruns_while_an_unread_transform_does_not() {
    for n in [8, 64] {
        let args = DrawnArgs {
            cubes: CubesArgs {
                n,
                seeded: Seeded::None,
            },
            turning: Turning::All,
        };
        let settings = Settings::default();
        let mut constant = Sim::new::<Drawn>(args, 1, Identity::default()).unwrap();
        let mut reading = Sim::new::<SpinReads>(args, 1, Identity::default()).unwrap();
        constant.present(&settings);
        reading.present(&settings);
        constant.step(1);
        reading.step(1);
        assert_eq!(constant.present_all(&settings).unwrap().scopes_rerun, 0);
        let report = reading.present_all(&settings).unwrap();
        assert_eq!(report.scopes_rerun, n as u64);
        assert_eq!(report.changed, n as u64, "every look changes");
    }
}

#[test]
fn seeded_quantized_spin_does_not_qualify_every_look_changing() {
    for n in [8, 64] {
        let args = DrawnArgs {
            cubes: CubesArgs {
                n,
                seeded: Seeded::None,
            },
            turning: Turning::All,
        };
        let mut sim = Sim::new::<SpinReads<true>>(args, 1, Identity::default()).unwrap();
        sim.present(&Settings::default());
        sim.step(1);
        assert_ne!(sim.present(&Settings::default()).changed, n as u64);
    }
}
