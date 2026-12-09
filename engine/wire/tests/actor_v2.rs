//! Acceptance & seeded tests for P15-generated `actor_v2` Rust and JS codecs
//! (LLP 1192 D1, LLP 1210.003 D2).

use exact_engine_wire::{
    Ack, DecodeBudget, Envelope, GrantCredit, Message, OwnerLife, Prepare, RetireCarrier,
    StatelessCall, StatelessReply, StreamDeltaMsg, WireError, PAGE_MODULE, VERSION,
};

#[test]
fn envelope_and_all_v2_messages_round_trip_exactly() {
    let budget = DecodeBudget::default();
    let env = Envelope {
        version: VERSION,
        correlation: 11,
        grant_id: 22,
        stream_id: 33,
        seq: 1,
        account_partition_epoch: 44,
        shape_id: 55,
        ordering_key: "notes:primary".into(),
        payload: vec![1, 2, 3, 4],
    };
    let bytes = env.encode().expect("encode envelope");
    let decoded = Envelope::decode(&bytes, &budget).expect("decode envelope");
    assert_eq!(decoded, env);

    let messages = vec![
        Message::StreamDeltaMsg(StreamDeltaMsg {
            seq: 7,
            ordering_key: "k".into(),
            shape_id: 9,
            account_partition_epoch: 3,
            payload: vec![9, 8, 7],
        }),
        Message::GrantCredit(GrantCredit {
            stream_id: 33,
            add_items: 16,
            add_bytes: 65_536,
        }),
        Message::RetireCarrier(RetireCarrier {
            carrier_generation: 4,
        }),
        Message::Prepare(Prepare {
            op_id: 101,
            attempt_id: 2,
            idempotency_key: "idem-101".into(),
        }),
        Message::Ack(Ack {
            op_id: 101,
            attempt_id: 2,
            ok: true,
            detail: "committed".into(),
        }),
        Message::StatelessCall(StatelessCall {
            correlation: 99,
            grant_id: 1,
            export_name: "sum".into(),
            args_bytes: vec![0x10, 0x20],
        }),
        Message::StatelessReply(StatelessReply {
            correlation: 99,
            ok: true,
            value_bytes: vec![0x30],
            error_text: String::new(),
        }),
    ];
    for msg in messages {
        let encoded = msg.encode().expect("encode message");
        let back = Message::decode(&encoded, &budget).expect("decode message");
        assert_eq!(back, msg);
    }
}

#[test]
fn seeded_version_disagreement_trailing_bytes_and_budget_overflow_refused() {
    let budget = DecodeBudget::default();
    let env = Envelope {
        version: VERSION,
        correlation: 1,
        grant_id: 2,
        stream_id: 3,
        seq: 4,
        account_partition_epoch: 5,
        shape_id: 6,
        ordering_key: "k".into(),
        payload: vec![7, 8],
    };
    let mut bytes = env.encode().unwrap();

    // Seed 1: version disagreement (v1 frame) refused without panic.
    let mut wrong_ver = bytes.clone();
    wrong_ver[0] = 1;
    wrong_ver[1] = 0;
    assert_eq!(
        Envelope::decode(&wrong_ver, &budget),
        Err(WireError::VersionDisagreement {
            expected: VERSION,
            got: 1
        })
    );

    // Seed 2: trailing byte refused.
    bytes.push(0xFF);
    assert_eq!(
        Envelope::decode(&bytes, &budget),
        Err(WireError::TrailingBytes { remaining: 1 })
    );

    // Seed 3: unknown message id and enum variant refused.
    let bad_msg = [VERSION.to_le_bytes()[0], VERSION.to_le_bytes()[1], 99];
    assert_eq!(
        Message::decode(&bad_msg, &budget),
        Err(WireError::UnknownMessage(99))
    );
    assert_eq!(
        OwnerLife::decode(250),
        Err(WireError::UnknownVariant {
            enum_name: "OwnerLife",
            value: 250
        })
    );

    // Seed 4: oversized length prefix refused by DecodeBudget before allocation.
    let mut bomb = env.encode().unwrap();
    let key_len_offset = 2 + 8 * 5 + 4;
    bomb[key_len_offset..key_len_offset + 4].copy_from_slice(&(10_000u32).to_le_bytes());
    assert!(matches!(
        Envelope::decode(&bomb, &budget),
        Err(WireError::Budget(_))
    ));
}

#[test]
fn generated_js_module_matches_rust_wire_bytes_byte_for_byte() {
    let env = Envelope {
        version: VERSION,
        correlation: 123,
        grant_id: 456,
        stream_id: 789,
        seq: 1,
        account_partition_epoch: 2,
        shape_id: 7,
        ordering_key: "notes".into(),
        payload: vec![1, 2, 3, 255],
    };
    let rust_env_bytes = env.encode().unwrap();
    let rust_msg_bytes = Message::GrantCredit(GrantCredit {
        stream_id: 789,
        add_items: 8,
        add_bytes: 4096,
    })
    .encode()
    .unwrap();

    let dir = std::env::temp_dir().join(format!("exact-wire-v2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mod_path = dir.join("wire.mjs");
    let test_path = dir.join("check.mjs");
    std::fs::write(&mod_path, PAGE_MODULE).unwrap();
    std::fs::write(
        &test_path,
        format!(
            r#"
import {{ VERSION, OwnerLife, encodeEnvelope, decodeEnvelope, encodeMessage, decodeMessage }} from "./wire.mjs";
const expectedEnv = new Uint8Array({rust_env_bytes:?});
const expectedMsg = new Uint8Array({rust_msg_bytes:?});
const env = decodeEnvelope(expectedEnv);
if (env.version !== VERSION || env.ordering_key !== "notes" || env.seq !== 1n) {{
  throw new Error("env decode mismatch");
}}
const reEnv = encodeEnvelope(env);
if (reEnv.length !== expectedEnv.length || reEnv.some((b, i) => b !== expectedEnv[i])) {{
  throw new Error("env re-encode mismatch");
}}
const msg = decodeMessage(expectedMsg);
if (msg.kind !== "GrantCredit" || msg.body.add_items !== 8) {{
  throw new Error("msg decode mismatch");
}}
const reMsg = encodeMessage(msg.kind, msg.body);
if (reMsg.length !== expectedMsg.length || reMsg.some((b, i) => b !== expectedMsg[i])) {{
  throw new Error("msg re-encode mismatch");
}}
if (OwnerLife.Retired !== 4) throw new Error("OwnerLife mismatch");
"#
        ),
    )
    .unwrap();

    let out = std::process::Command::new("bun")
        .arg(&test_path)
        .output()
        .expect("run bun wire parity check");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "bun wire parity failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
