use super::*;
use exact_game_core::Sim;

#[test]
fn parses_all_say_commands_and_reads_origin_marks() {
    assert_eq!(parse_say("act"), Some((Origin::App, SayAction::Act)));
    assert_eq!(parse_say("buy 0"), Some((Origin::App, SayAction::Buy(0))));
    assert_eq!(parse_say("hold 2"), Some((Origin::App, SayAction::Hold(2))));
    assert_eq!(
        parse_say("sell 42"),
        Some((Origin::App, SayAction::Sell(42)))
    );
    assert_eq!(
        parse_say("compost 7"),
        Some((Origin::App, SayAction::Compost(7)))
    );
    assert_eq!(
        parse_say("away 3600"),
        Some((Origin::App, SayAction::AwaySeconds(3600)))
    );
    assert_eq!(parse_say("look 2"), Some((Origin::App, SayAction::Look(2))));
    assert_eq!(
        parse_say("look next"),
        Some((Origin::App, SayAction::LookNext))
    );
    assert_eq!(
        parse_say("\u{1}origin:tool\u{1}buy 1"),
        Some((Origin::Tool, SayAction::Buy(1)))
    );
    assert_eq!(parse_say("buy 99"), None);
    assert_eq!(parse_say("unknown"), None);
    assert_eq!(parse_say("buy 0 extra"), None);
}

#[test]
fn contract_choices_distinguish_a_default_page_from_an_absent_style() {
    use crate::drawn::{Shown, ViewStyle};

    let mut sim =
        Sim::new::<ContractWindowed>(Args::default(), crate::SEED, crate::IDENTITY).unwrap();
    let mut choose = |commands: &[&str]| {
        for command in commands {
            sim.send(SAY, command.to_string()).unwrap();
        }
        sim.step(1);
        let world = sim.world();
        let pages: Vec<_> = world.query::<&Shown>().iter().map(|(_, s)| *s).collect();
        let styles: Vec<_> = world
            .query::<&ViewStyle>()
            .iter()
            .map(|(_, s)| *s)
            .collect();
        (pages, styles)
    };

    assert_eq!(
        choose(&["look 0", "page 0"]),
        (vec![Shown::DEFAULT], vec![])
    );
    let overview = Shown {
        first: 7,
        overview: true,
        smooth: false,
    };
    assert_eq!(
        choose(&["overview", "smooth", "page 7"]),
        (vec![overview], vec![])
    );
    let closeup = ViewStyle {
        look: 3,
        closeup: true,
    };
    assert_eq!(
        choose(&["closeup", "look 3"]),
        (
            vec![Shown {
                overview: false,
                ..overview
            }],
            vec![closeup]
        )
    );
    assert_eq!(
        choose(&["overview", "look next"]),
        (vec![overview], vec![ViewStyle::DEFAULT])
    );
}

#[test]
fn contract_windowed_accepts_say_messages_and_emits_bounded_json() {
    let mut sim = Sim::new::<ContractWindowed>(Args::default(), crate::SEED, crate::IDENTITY)
        .expect("sim constructs");
    sim.step(1);
    let initial = hud_json_from_sim(&sim, "");
    assert!(initial.len() <= MAX_RECORD_BYTES);
    assert!(initial.contains("\"coins\":20"));
    assert!(initial.contains("\"shop\":["));
    assert!(initial.contains("\"marketRows\":["));

    // Send a Contract postMessage("buy 0", "world") command.
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind: InputKind::Message(Inbound {
            topic: SAY.into(),
            payload: data::encode(&String::from("buy 0")),
        }),
    })
    .unwrap();
    sim.step(1);

    let after_buy = hud_json_from_sim(&sim, "Bought Carrot seed (-10c)");
    assert!(after_buy.contains("\"coins\":10"));
    assert!(after_buy.contains("\"heldCount\":2"));
    assert!(after_buy.contains("\"note\":\"Bought Carrot seed (-10c)\""));

    // Switch visual look preset via Contract command.
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind: InputKind::Message(Inbound {
            topic: SAY.into(),
            payload: data::encode(&String::from("look 1")),
        }),
    })
    .unwrap();
    sim.step(1);
    let after_look = hud_json_from_sim(&sim, "");
    assert!(after_look.contains("\"look\":1"));
    assert!(after_look.contains("\"lookName\":\"Golden hour\""));
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
#[test]
fn apple_world_entry_matches_world_make_and_constructs_plant_life() {
    let make: exact_apple_world::WorldMake = apple_world;
    let sides = exact_apple_world::Sides::new(std::sync::Arc::new(|| {}));
    let made = make("", None, exact_game_host::WallTime(1), sides).expect("apple_world boots");
    assert!(matches!(made, exact_game_host::Made::Ready { .. }));
}

#[test]
fn contract_hud_single_source_parity_and_bag_cache_invariants() {
    use exact_game_session::{Origin as SessionOrigin, Session};

    // 1. HudJson declares Shape::Str(Cap(65_000)) so Web bridge allows full Contract HUD.
    assert_eq!(HudJson::shape(), data::Shape::Str(data::Cap(65_000)));
    assert_eq!(balance::Rarity::Legendary as u8, 3);
    assert_eq!(rarity_word(balance::Rarity::Legendary), "Legendary");

    // 2. Drawn and ContractWindowed produce byte-identical saves & digests (zero schema drift).
    let mut drawn_sim = Sim::new::<Drawn>(Args::default(), crate::SEED, crate::IDENTITY).unwrap();
    let mut contract_sim =
        Sim::new::<ContractWindowed>(Args::default(), crate::SEED, crate::IDENTITY).unwrap();
    drawn_sim.step(10);
    contract_sim.step(10);
    assert_eq!(drawn_sim.hash(), contract_sim.hash());
    assert_eq!(drawn_sim.save(), contract_sim.save());

    // 3. Session-driven ContractWindowed checks: away 3600 == 108_000 ticks + MAX_AWAY clamp,
    //    jump mutates sim, malformed `buy 0 extra` emits SAY_REFUSED note, valid `buy 0`
    //    emits NOTE toast, timeLabel includes minutes, carried matches bag_kinds, and
    //    time-only ticks perform zero extra harvest_order sorts!
    let mut session = Session::new(0, 0);
    session
        .make(|| {
            Ok(SessionOrigin::of::<ContractWindowed>(
                crate::IDENTITY,
                data::encode(&Args::default()),
                crate::SEED,
                |_| {},
            ))
        })
        .expect("session make");
    session.install_look_rows(default_look_rows()).unwrap();
    let reader = session.reader();
    let mut projector = HudProjector::default();

    let send_say = |session: &mut Session, cmd: &str| {
        let at = session.next_tick().unwrap();
        session
            .input(InputEvent {
                at,
                player: Player(0),
                kind: InputKind::Message(Inbound {
                    topic: SAY.into(),
                    payload: data::encode(&cmd.to_string()),
                }),
            })
            .unwrap();
    };

    session.advance(1).unwrap();
    let initial = session.read(|sim| projector.project_force(sim)).unwrap();
    assert!(initial.contains("\"rarity\":\"Legendary\""), "{initial}");
    // timeLabel must include HH:MM minutes format.
    let tl_idx = initial.find("\"timeLabel\":\"").unwrap() + 13;
    let tl = &initial[tl_idx..tl_idx + 5];
    assert_eq!(&tl[2..3], ":", "timeLabel must be HH:MM, got {tl:?}");
    assert_eq!(projector.sort_count(), 1);

    // `away 3600` advances GardenClock.away by exact 108_000 ticks (30 Hz, NOT 216_000!).
    let away_before = session
        .read(|sim| sim.world().resource::<GardenClock>().away)
        .unwrap();
    send_say(&mut session, "away 3600");
    session.advance(1).unwrap();
    let away_after = session
        .read(|sim| sim.world().resource::<GardenClock>().away)
        .unwrap();
    assert_eq!(
        away_after - away_before,
        108_000,
        "away 3600 must advance 108,000 ticks at 30 Hz"
    );

    // Clamping above MAX_AWAY succeeds without overflow.
    send_say(&mut session, "away 999999999999");
    session.advance(1).unwrap();
    let away_clamped = session
        .read(|sim| sim.world().resource::<GardenClock>().away)
        .unwrap();
    assert!(away_clamped >= away_after + farm::MAX_AWAY);

    // `jump` mutates gardener simulation state (unlike the deleted JS parser).
    let hash_before_jump = session.read(|sim| sim.hash()).unwrap();
    send_say(&mut session, "jump");
    session.advance(1).unwrap();
    let hash_after_jump = session.read(|sim| sim.hash()).unwrap();
    assert_ne!(hash_before_jump, hash_after_jump, "jump must mutate sim");

    // Malformed command `buy 0 extra` emits observable SAY_REFUSED toast note.
    send_say(&mut session, "buy 0 extra");
    session.advance(1).unwrap();
    session
        .take(&reader, &mut |_, unread| {
            projector.observe_entries(unread.entries)
        })
        .unwrap();
    assert!(
        projector
            .last_note()
            .contains("Unknown command: buy 0 extra"),
        "got note {:?}",
        projector.last_note()
    );
    let refused_json = session.read(|sim| projector.project_force(sim)).unwrap();
    assert!(
        refused_json.contains("\"note\":\"Unknown command: buy 0 extra\""),
        "{refused_json}"
    );

    // Valid command emits a non-empty NOTE cue toast (buy 0 costs 10c).
    send_say(&mut session, "buy 0");
    session.advance(1).unwrap();
    session
        .take(&reader, &mut |_, unread| {
            projector.observe_entries(unread.entries)
        })
        .unwrap();
    assert!(
        !projector.last_note().is_empty() && !projector.last_note().contains("Unknown command"),
        "expected non-empty NOTE cue, got {:?}",
        projector.last_note()
    );

    // Time-only ticks update timeLabel with ZERO extra harvest_order sorts!
    let sorts_before_time_ticks = projector.sort_count();
    let mut saw_time_change = false;
    let first_time = session.read(|sim| projector.project_force(sim)).unwrap();
    for _ in 0..30 {
        session.advance(10).unwrap();
        let next_json = session.read(|sim| projector.project_force(sim)).unwrap();
        if next_json != first_time {
            saw_time_change = true;
        }
    }
    assert!(
        saw_time_change,
        "time ticks must update timeLabel/countdowns"
    );
    assert_eq!(
        projector.sort_count(),
        sorts_before_time_ticks,
        "time-only ticks must perform 0 redundant harvest_order sorts"
    );

    // Plant, grow, harvest -> bag changes -> bag fingerprint changes -> sort_count increments!
    send_say(&mut session, "act");
    session.advance(1).unwrap();
    send_say(&mut session, "away 300");
    session.advance(1).unwrap();
    send_say(&mut session, "harvest_all");
    session.advance(1).unwrap();
    let after_harvest = session.read(|sim| projector.project_force(sim)).unwrap();
    assert!(
        projector.sort_count() > sorts_before_time_ticks,
        "bag change must invalidate cache and re-sort immediately"
    );
    let carried = session
        .read(|sim| {
            let farm = *sim.world().resource::<Farm>();
            let k = balance::order(farm.orders).map_or(0, |(k, _, _)| farm.bag_kinds[k as usize]);
            k
        })
        .unwrap();
    assert!(
        after_harvest.contains(&format!("\"carried\":{carried}")),
        "{after_harvest}"
    );
}
