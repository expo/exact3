use exact_game_bridge::{Args, CounterGame};
use exact_game_core::{data, Inbound, InputEvent, InputKind, Player, Tick};
use exact_game_web::{bridge_holding, Session};

#[test]
fn paused_messages_wait_until_a_tick_consumes_them() {
    let mut session = Session::new(1, 1);
    session.bytes = data::encode(&Args {
        names: 1,
        paused: true,
        ..Args::default()
    });
    session.bytes.extend(0u64.to_le_bytes());
    assert_eq!(session.make::<CounterGame>(), 0);
    for _ in 0..64 {
        session.bytes = data::encode(&InputEvent {
            at: Tick(session.next_tick()),
            player: Player(0),
            kind: InputKind::Message(Inbound {
                topic: "add".into(),
                payload: data::encode(&exact_game_bridge::Delta { amount: 1 }),
            }),
        });
        assert_eq!(session.input(), 0);
    }
    for _ in 0..10 {
        assert_eq!(session.advance(1), 0);
        assert_eq!(session.next_tick(), 0);
        assert_eq!(bridge_holding(&mut session), 0);
        let held = data::decode::<Vec<InputEvent>>(&session.output).unwrap();
        assert_eq!(held.len(), 64);
    }
    session.bytes = data::encode(&InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Arguments(data::encode(&Args {
            names: 1,
            ..Args::default()
        })),
    });
    assert_eq!(session.input(), 0);
    assert_eq!(session.advance(1), 0);
    assert_eq!(session.next_tick(), 1);
    assert_eq!(bridge_holding(&mut session), 0);
    assert!(data::decode::<Vec<InputEvent>>(&session.output)
        .unwrap()
        .is_empty());
}

#[test]
fn a_tick_emits_edits_in_the_order_the_inputs_arrived() {
    use exact_game_bridge::Delta;
    use exact_game_core::{Delivery, Identity, Outbound, Policy, Sim};
    let args = Args {
        names: 1,
        every: 1,
        ..Args::default()
    };
    let mut sim = Sim::new::<CounterGame>(args, 0, Identity::default()).unwrap();
    let mut reader = Delivery::new(sim.lifetime());
    for (topic, payload) in [
        ("commands", data::encode(&"add 7".to_owned())),
        ("add", data::encode(&Delta { amount: 5 })),
    ] {
        sim.input(InputEvent {
            at: sim.tick(),
            player: Player(0),
            kind: InputKind::Message(Inbound {
                topic: topic.into(),
                payload,
            }),
        })
        .unwrap();
    }
    sim.step(1);
    let edits: Vec<_> = sim
        .deliver(&mut reader, Policy::Live)
        .unwrap()
        .iter()
        .filter_map(|out| match out {
            Outbound::Message(m) if m.topic == "added" => Some(m.value::<Delta>().unwrap().amount),
            _ => None,
        })
        .collect();
    assert_eq!(edits, [7, 5]);
}
