//! W1 OTA delivery tests for `LLP 1229.003` D1.1 & D2.4:
//! - Release channel refuses `PROVISIONAL_V7_DIGEST`, dev channel (`allow_provisional_v7`) admits it.
//! - Mode-1 `AdmissionMode::ExactBody` treats empty `linked_body_digests` as refuse-all.
//! - Remote rollback via newer higher `sequence` succeeds while replaying lower `sequence` fails.
//! - Local crash recovery rolls back active generation while preserving `targets_floor`.

#[allow(dead_code)]
mod common;

use common::{Fixture, NOW};
use exact_delivery::*;
use exact_plan::asm::Asm;
use exact_plan::{
    BindingKind, BindingsRange, BindingsRow, Code, HandlersRange, NodesRow, Plan, StrId, ViewKind,
    ViewRow, FORMAT_VERSION, KERNEL_PROP_TEXT,
};
use std::collections::BTreeSet;

fn text_plan(label: &str) -> Plan {
    let mut p = Plan::default();
    p.seed_generic_stacks();
    p.strings.push(label.to_owned());
    let mut asm = Asm::new();
    asm.str(StrId(0));
    let bytes = asm.finish();
    let offset = p.code.len() as u32;
    p.code.to_mut().extend_from_slice(&bytes);
    let code = Code {
        offset,
        len: bytes.len() as u32,
    };
    p.bindings.to_mut().push(BindingsRow {
        kind: BindingKind::Prop,
        id: KERNEL_PROP_TEXT,
        expr: code,
        written: true,
    });
    p.nodes.to_mut().push(NodesRow {
        node_type: 1,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: HandlersRange::default(),
        surface: None,
    });
    p.view.to_mut().push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1,
    });
    p
}

fn stage_plan_release(
    fixture: &Fixture,
    store: &mut Delivery,
    sequence: u64,
    plan_bytes: &[u8],
) -> Result<ReleaseId> {
    let manifest = fixture.manifest(&[("app.plan", plan_bytes)]);
    let signed = fixture.signed(sequence, &manifest);
    let id = store.stage_update(signed.input(), common::SCHEMA)?;
    for blob in store.missing_blobs(id)? {
        assert_eq!(blob.bytes, plan_bytes.len() as u64);
        store.stage_blob(id, blob.sha256, plan_bytes)?;
    }
    Ok(id)
}

#[test]
fn release_delivery_refuses_provisional_v7_and_empty_mode1_digests() {
    let plan_v1 = text_plan("Hello v1");
    let bytes_v1 = plan_v1.encode();

    // 1. Release channel (`allow_provisional_v7: false`) MUST refuse PROVISIONAL_V7_DIGEST!
    {
        let mut fixture = Fixture::new();
        fixture.envelope.plan_format = FORMAT_VERSION;
        fixture.envelope.allow_provisional_v7 = false;
        fixture.envelope.admission_mode = AdmissionMode::Mode2Verified;

        let mut store = fixture.open();
        let id = stage_plan_release(&fixture, &mut store, 1, &bytes_v1).expect("stage");
        let err = store
            .activate_at(id, common::SCHEMA, || Some(NOW))
            .expect_err("release channel must refuse provisional Format-7 plan");
        assert!(
            matches!(err, Error::Envelope(ref msg) if msg.contains("provisional")),
            "expected provisional refusal, got {err:?}"
        );
    }

    // 2. Mode-1 ExactBody with empty `linked_body_digests` MUST refuse-all (fail closed)!
    {
        let mut fixture = Fixture::new();
        fixture.envelope.plan_format = FORMAT_VERSION;
        fixture.envelope.allow_provisional_v7 = true;
        fixture.envelope.admission_mode = AdmissionMode::ExactBody;
        fixture.envelope.linked_body_digests = BTreeSet::new();

        let mut store = fixture.open();
        let id = stage_plan_release(&fixture, &mut store, 1, &bytes_v1).expect("stage");
        let err = store
            .activate_at(id, common::SCHEMA, || Some(NOW))
            .expect_err("empty linked_body_digests must refuse Mode-1 activation");
        assert!(
            matches!(err, Error::Envelope(ref msg) if msg.contains("empty linked_body_digests")),
            "expected empty linked_body_digests refusal, got {err:?}"
        );
    }

    // 3. Dev channel (`allow_provisional_v7: true`) with Mode-1 digests admits pure copy edit!
    {
        let mut fixture = Fixture::new();
        fixture.envelope.plan_format = FORMAT_VERSION;
        fixture.envelope.allow_provisional_v7 = true;
        fixture.envelope.admission_mode = AdmissionMode::ExactBody;
        fixture.envelope.linked_body_digests =
            collect_mode1_body_digests(&plan_v1).expect("collect digests");
        assert!(!fixture.envelope.linked_body_digests.is_empty());

        let bytes_v2_copy = text_plan("Hello v2 copy edit!").encode();
        let mut store = fixture.open();
        let id = stage_plan_release(&fixture, &mut store, 1, &bytes_v2_copy).expect("stage");
        store
            .activate_at(id, common::SCHEMA, || Some(NOW))
            .expect("Mode-1 copy edit with matching display-relocated digest must activate");
    }
}

#[test]
fn remote_rollback_via_higher_sequence_succeeds_and_local_recovery_preserves_floor() {
    let bytes_v1 = text_plan("v1").encode();
    let bytes_v2 = text_plan("v2").encode();

    let mut fixture = Fixture::new();
    fixture.envelope.plan_format = FORMAT_VERSION;
    fixture.envelope.allow_provisional_v7 = true;
    fixture.envelope.admission_mode = AdmissionMode::Mode2Verified;

    let mut store = fixture.open();
    // Activate v1 at seq=1 and mark healthy.
    let id1 = stage_plan_release(&fixture, &mut store, 1, &bytes_v1).unwrap();
    store
        .activate_at(id1, common::SCHEMA, || Some(NOW))
        .unwrap();
    let mut store = fixture.restart(store);
    let boot1 = store.begin_launch(common::SCHEMA).unwrap();
    assert_eq!(boot1.active, ActiveRelease::Staged(id1));
    let bid1 = boot1.boot_id.unwrap();
    store.mark_first_pixel(bid1, 1_000).unwrap();
    store.mark_healthy(bid1, 35_000).unwrap();
    store.mark_clean_exit(bid1).unwrap();

    // Activate v2 at seq=2 and mark healthy.
    let id2 = stage_plan_release(&fixture, &mut store, 2, &bytes_v2).unwrap();
    store
        .activate_at(id2, common::SCHEMA, || Some(NOW))
        .unwrap();
    let mut store = fixture.restart(store);
    let boot2 = store.begin_launch(common::SCHEMA).unwrap();
    assert_eq!(boot2.active, ActiveRelease::Staged(id2));
    let bid2 = boot2.boot_id.unwrap();
    store.mark_first_pixel(bid2, 1_000).unwrap();
    store.mark_healthy(bid2, 35_000).unwrap();
    store.mark_clean_exit(bid2).unwrap();

    // Replaying lower sequence (seq=1) MUST be refused by monotonic anti-replay floor!
    let replay_m = fixture.manifest(&[("app.plan", &bytes_v1)]);
    let replay = fixture.signed(1, &replay_m);
    assert!(
        store.stage_update(replay.input(), common::SCHEMA).is_err(),
        "replaying older sequence 1 must be refused"
    );

    // Remote rollback to v1 bytes via higher sequence (seq=3) MUST succeed!
    let id3_rollback = stage_plan_release(&fixture, &mut store, 3, &bytes_v1).unwrap();
    store
        .activate_at(id3_rollback, common::SCHEMA, || Some(NOW))
        .expect("remote rollback via higher sequence 3 must activate");

    // Crash-loop seq=3 twice so local last-known-good recovery falls back to seq=2,
    // while `targets_floor` stays >= 3 (still refusing replay of seq=2)!
    for _ in 0..2 {
        store = fixture.restart(store);
        let b = store.begin_launch(common::SCHEMA).unwrap();
        assert_eq!(b.active, ActiveRelease::Staged(id3_rollback));
        store.mark_abnormal_exit(b.boot_id.unwrap(), 500).unwrap();
    }
    store = fixture.restart(store);
    let recovered = store.begin_launch(common::SCHEMA).unwrap();
    assert_eq!(
        recovered.active,
        ActiveRelease::Staged(id2),
        "crash loop must recover to last-known-good seq=2"
    );
    let replay2_m = fixture.manifest(&[("app.plan", &bytes_v2)]);
    let replay2 = fixture.signed(2, &replay2_m);
    assert!(
        store.stage_update(replay2.input(), common::SCHEMA).is_err(),
        "local crash recovery must preserve targets_floor >= 3 and refuse replaying seq=2"
    );
}
