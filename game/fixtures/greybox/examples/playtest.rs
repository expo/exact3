//! Grey Box over the playtest protocol (LLP 1226.003 D1).
use exact_game_audio::{AudioKind, Commands};
use exact_game_core::{Outbound, Read, Tick, Transform};
use exact_game_greybox::{host::CHIME, Args, Beacon, Greybox, Walker, IDENTITY, LIT, SEED};
use exact_game_playtest::{
    run_stdio_jsonl, FactValue, OrderedMap, PlaytestAdapter, PlaytestSession,
};
use exact_game_scenario::{FeedbackChannel::AudioCue, FeedbackCoverage};

#[derive(Clone)]
struct Field;

impl PlaytestAdapter<Greybox> for Field {
    fn observe_facts(&self, read: &Read<'_>, out: &mut OrderedMap<String, FactValue>) {
        // Default args give this session one walker and one beacon.
        let mut walkers = read.query::<(&Walker, &Transform)>();
        let (_, (walker, pose)) = walkers.iter().next().unwrap();
        let mut beacons = read.query::<(&Beacon, &Transform)>();
        let (_, (beacon, target)) = beacons.iter().next().unwrap();
        let here = pose.0.translation;
        let offset = target.0.translation - here;
        let (distance, reachable) = beacon.approach(here, target.0.translation);
        for (name, value) in [
            ("dx_mm", offset.x),
            ("dz_mm", offset.z),
            ("distance_mm", distance),
        ] {
            out.insert(name.into(), FactValue::Int((value * 1000.0).round() as i64));
        }
        out.insert("airborne".into(), FactValue::Bool(walker.airborne));
        out.insert("can_light".into(), FactValue::Bool(reachable));
        out.insert("lit".into(), FactValue::Bool(beacon.lit.is_some()));
    }

    fn tick_events(
        &mut self,
        read: &Read<'_>,
        _: Tick,
        outbound: &[Outbound],
        out: &mut Vec<String>,
    ) {
        let Some(tick) = outbound.iter().find_map(|item| match item {
            Outbound::Message(m) if m.topic == LIT => Some(m.tick),
            _ => None,
        }) else {
            return;
        };
        out.push(LIT.into());
        let mut coverage = FeedbackCoverage::default();
        read.query::<&Beacon>().for_each_entity(|entity, beacon| {
            if beacon.lit == Some(tick) {
                coverage.record_event_for(entity, tick, LIT);
            }
        });
        for command in Commands::from_delivery(outbound) {
            if let AudioKind::Play { key, play } = command.kind {
                if let Some(source) = key.source.filter(|_| play.sound == CHIME) {
                    coverage.record_response_for(source, key.tick, AudioCue);
                }
            }
        }
        let report = coverage.report(0);
        let chime_queued = matches!(report.as_slice(), [event] if event.answered_by == [AudioCue]);
        out.push(
            if chime_queued {
                "greybox.chime"
            } else {
                "greybox.missing_chime"
            }
            .into(),
        );
    }
}

fn session() -> PlaytestSession<Greybox, Field> {
    PlaytestSession::new(Args::default(), SEED, IDENTITY, Field).unwrap()
}

fn main() -> std::io::Result<()> {
    run_stdio_jsonl(
        &mut session(),
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    )
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(test)]
mod tests {
    use super::*;
    use exact_game_core::{Player, ViewId};
    use exact_game_playtest::{FactValue, LookFilter, ObserveMask, StopOn};

    #[test]
    fn seeded_chime_from_the_walker_does_not_answer_the_beacon() {
        use exact_game_core::{Delivery, Policy};
        let mut sim = support::field(Args::default());
        support::axis(&mut sim, [0.0, 1.0]);
        sim.step(90);
        support::tap(&mut sim, "act");
        let mut delivery = Delivery::new(sim.lifetime());
        let mut batch = sim.deliver(&mut delivery, Policy::Live).unwrap();
        let observe = |items: &[Outbound]| {
            let mut events = Vec::new();
            Field.tick_events(&sim.world(), sim.tick(), items, &mut events);
            events
        };
        assert_eq!(observe(&batch), [LIT, "greybox.chime"]);
        for item in &mut batch {
            if let Outbound::Cue(cue) = item {
                if cue.key.kind == exact_game_audio::PLAY.id
                    && cue.value::<exact_game_audio::Play>().unwrap().sound == CHIME
                {
                    cue.key.source = Some(support::world_player(&sim));
                }
            }
        }
        assert_eq!(observe(&batch), [LIT, "greybox.missing_chime"]);
    }

    #[test]
    fn walk_branch_and_replay() {
        let mut game = session();
        let player = Player(0);
        game.tap(player, "act", 1).unwrap();
        game.step(2).unwrap();
        game.axis(player, "move", [0.0, 1.0]).unwrap();
        let approach = game
            .run_until(&StopOn::FactChanged("can_light".into()), 100)
            .unwrap();
        assert_eq!(approach.ticks_run, 85);
        game.axis(player, "move", [0.0; 2]).unwrap();
        game.save_checkpoint("near").unwrap();
        for act in [false, true] {
            game.restore_checkpoint("near").unwrap();
            if act {
                game.tap(player, "act", 1).unwrap();
            }
            game.step(2).unwrap();
            let observation = game.observe(
                ObserveMask(ObserveMask::FACTS.0 | ObserveMask::EVENTS.0),
                &LookFilter::default(),
                ViewId(0),
            );
            let facts = observation.facts.unwrap();
            assert!(facts.contains(&("lit".into(), FactValue::Bool(act))));
            assert!(facts.contains(&("can_light".into(), FactValue::Bool(!act))));
            let expected = if act {
                vec![
                    (Tick(88), "greybox.lit".to_string()),
                    (Tick(88), "greybox.chime".to_string()),
                ]
            } else {
                vec![]
            };
            assert_eq!(observation.events.unwrap(), expected);
        }
        let tape = game.export_capsule_bytes().unwrap();
        let replay = game.replay_capsule_bytes(&tape).unwrap();
        assert!(replay.matched);
        assert_eq!(replay.final_hash, game.world_hash());
    }
}
