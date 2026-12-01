//! The first change from each original continuation. Gathers and joint
//! visits are counted only in development.
pub(super) struct Difference {
    pub tick: usize,
    pub reason: &'static str,
    fields: &'static [(&'static str, &'static str, &'static str)],
}

/// These historical continua first attempt an out-of-domain rate on this root.
pub(super) fn rate_bound(world: &str) -> Option<u32> {
    Some(match world {
        "generated-4" | "generated-64" | "generated-115" | "generated-134" | "generated-518"
        | "generated-565" => 1,
        "generated-106" | "generated-179" | "generated-307" => 3,
        "generated-478" => 4,
        "generated-147" => 5,
        "generated-408" => 7,
        _ => return None,
    })
}

pub(super) fn pinned(world: &str) -> Option<Difference> {
    let (tick, reason, fields): (_, _, &[_]) = match world {
        "generated-9" => (
            0,
            "the loaded normal balances its held impulse on the first step",
            &[("save", "3ebcb5a4afa22c21", "c14efb505ff330a9")],
        ),
        "generated-121" => (
            0,
            "the resting contact carries its held normal impulse into the first step",
            &[("save", "705555dd563b0fae", "03f5efbe87f4193e")],
        ),
        "generated-184" => (
            0,
            "the resting normal admits the bias balanced by the saved support",
            &[("save", "3349c542235aeadf", "2272328c98f299da")],
        ),
        "generated-228" => (
            1,
            "the second step reaches a loaded contact inside the resting speed threshold",
            &[("save", "79c8a03fc2f4e93d", "076ac92edffeed16")],
        ),
        "generated-151" | "generated-190" | "generated-211"
        | "generated-559" => (
            0,
            "the midpoint angular rate must be finite before the pair can advance",
            &[(
                "outcome",
                "refused Invalid(\"nonfinite scalar\")",
                "refused Invalid(\"quaternion\")",
            )],
        ),
        "generated-119" => (
            0,
            "one swept strike is published and the projected velocities leave two supporting manifolds",
            &[
                ("save", "fac7e5d5b00255f8", "600268d1df10f6f0"),
                ("events", "abbe6fc25034309c", "7409f52d7daa9b1e"),
                ("support_manifolds", "3", "2"),
                ("support_points", "5", "3"),
                ("scalar_visits", "84", "92"),
                ("published_events", "5", "1"),
            ],
        ),
        "generated-122" => (
            0,
            "the closing manifold supplies one point and the held velocity satisfies the loaded normal after relaxation",
            &[
                ("save", "649d0eeb51500375", "e0b33d4c4540315a"),
                ("events", "3f8d5f12e97374b0", "3a4d2ddf2f3f5da0"),
                ("support_manifolds", "0", "1"),
                ("support_points", "0", "1"),
                ("scalar_visits", "59", "80"),
                ("changed_manifold_rows", "2", "3"),
                ("active_gathers", "6", "3"),
                ("joint_visits", "6", "3"),
                ("written_rows", "4", "2"),
                ("published_events", "5", "1"),
            ],
        ),
        _ => return None,
    };
    Some(Difference {
        tick,
        reason,
        fields,
    })
}

impl Difference {
    pub fn compare(&self, old: &[&str], actual: &[String]) -> Result<(), &'static str> {
        let i = self.tick * 2;
        if old.iter().zip(actual).position(|(a, b)| a != b) != Some(i) {
            return Err("first differing tick");
        }
        if self.apply(old[i]) != actual[i] {
            return Err("unexplained field");
        }
        Ok(())
    }

    fn apply(&self, original: &str) -> String {
        let mut line = original.to_owned();
        for &(field, before, after) in self.fields {
            if field == "outcome" {
                let prefix = line.strip_suffix(before).expect("recorded refusal");
                line = format!("{prefix}{after}");
                continue;
            }
            if !cfg!(debug_assertions) && matches!(field, "active_gathers" | "joint_visits") {
                continue;
            }
            let (separator, end) = if matches!(field, "save" | "events") {
                ("=", " ")
            } else {
                (": ", ",")
            };
            let key = format!(" {field}{separator}");
            assert_eq!(line.matches(&key).count(), 1, "expected one {field}");
            let at = line.find(&key).unwrap() + key.len();
            // A structure's last field ends at its closing brace.
            let rest = &line[at..];
            assert!(
                rest.starts_with(&format!("{before}{end}"))
                    || end == "," && rest.starts_with(&format!("{before} }}")),
                "{field} differs in original"
            );
            line.replace_range(at..at + before.len(), after);
        }
        line
    }
}

#[test]
fn a_second_changed_counter_is_refused() {
    use super::*;
    let name = "generated-122";
    let old = std::fs::read_to_string(expected(&format!("saved-{name}"))).unwrap();
    let rows: Vec<_> = old.lines().collect();
    let save = unhex(&std::fs::read_to_string(saves().join(format!("{name}.save.hex"))).unwrap());
    let change = pinned(name).unwrap();
    let mut clean = Sim::load::<Observed>(&save).unwrap();
    let ordinary = observe(name, &mut clean, 1, |_, _| {}).0;
    assert_eq!(
        change.compare(&rows, &ordinary),
        Ok(()),
        "{}\n{}",
        rows[0],
        ordinary[0]
    );
    let mut seeded = Sim::load::<Observed>(&save).unwrap();
    let (extra, accepted) = observe(name, &mut seeded, 1, |w, _| {
        w.resource_mut::<Limits>().max_iterations += 1;
        w.resource_mut::<PhysicsConfig>().velocity_iterations += 1;
    });
    assert_eq!(accepted, 1);
    let visits = |sim: &mut Sim| tool_report(sim).report.scalar_visits;
    let ordinary_visits = visits(&mut clean);
    let extra_visits = visits(&mut seeded);
    println!("saved step scalar visits: {ordinary_visits}, extra iteration: {extra_visits}");
    assert!(extra_visits > ordinary_visits);
    assert_eq!(change.compare(&rows, &extra), Err("unexplained field"));
}
