//! Integration and seeded tests for `exact-core-origin` (LLP 1210.003 D1, D2).

use exact_collection_api::origin::{collection_id, Write};
use exact_collection_api::{
    Collection, Descriptor, Field, Holding, Projection, Row, Scalar, Value as RecordValue,
};
use exact_core_origin::{CollectionLinks, CoreOriginError, CoreOriginSession};
use exact_data_actor_api::{
    DeliveryVerdict, Envelope, OwnerLife, PassthroughGrant, WireError, WIRE_VERSION_V2,
};
use exact_js_api::{CallSignature, EngineConfig};
use exact_js_ibex::IbexEngine;
use exact_js_value::slab::{decode_rows, SlabLayout, StringOffsetUnit};
use exact_js_value::Shape;
use exact_plan::Value;
use exact_store_file_host::{collection_partition, NativeDirectory};
use tempfile::TempDir;

const APP_ID: &str = "dev.exact.notes";
const COLL_NAME: &str = "notes";
const SHAPE_ID: u32 = 0x1210_0003;

fn notes_descriptor() -> (u32, &'static Descriptor<'static>) {
    let cid = collection_id(APP_ID, COLL_NAME).expect("collection id");
    let fields: &'static [Field] = Box::leak(Box::new([
        Field {
            number: 1,
            scalar: Scalar::Text,
            nullable: false,
            apart: None,
        },
        Field {
            number: 2,
            scalar: Scalar::Text,
            nullable: false,
            apart: None,
        },
    ]));
    let primary: &'static [u32] = Box::leak(Box::new([1]));
    let order: &'static [Projection] = Box::leak(Box::new([Projection {
        field: 1,
        descending: false,
    }]));
    let collections: &'static [Collection<'static>] = Box::leak(Box::new([Collection {
        id: cid,
        holding: Holding::Windowed,
        shape: SHAPE_ID,
        version: 1,
        fields,
        primary,
        order,
        prefix_len: 0,
    }]));
    let desc = Box::leak(Box::new(Descriptor {
        sources: &[],
        collections,
    }));
    (cid, desc)
}

#[test]
fn unified_core_session_runs_app_ts_on_ibex3_alongside_durable_format2_collection() {
    let dir = TempDir::new().unwrap();
    let (cid, desc) = notes_descriptor();
    let native_dir =
        NativeDirectory::new(collection_partition(APP_ID, COLL_NAME), Default::default());
    let store = native_dir.create(dir.path(), 1, 1).expect("format 2 store");

    let mut session = CoreOriginSession::new("acct-1", 7);
    let head0 = session
        .mount_collection(cid, store, desc, APP_ID, COLL_NAME, None)
        .expect("mount Format 2 origin collection");
    assert_eq!(head0.seq, 0);

    // Mount ibex3 app.ts module inside the EXACT SAME session (no app.ts + origin refusal!).
    let ibex = IbexEngine::new(EngineConfig::default()).expect("ibex3 engine");
    let module = exact_js_ibex_compile::compile_module(
        "app.ts",
        "export function formatNote(title) { return 'Note: ' + title; }",
    )
    .expect("compile ibex3 module");
    session.mount_module(ibex, module);

    // Write durable note row to Format 2 collection.
    let head1 = session
        .edit_collection(
            cid,
            vec![Write::Add(Row {
                shape: SHAPE_ID,
                version: 1,
                fields: vec![
                    RecordValue::Text("note-1".into()),
                    RecordValue::Text("Buy milk".into()),
                ],
            })],
        )
        .expect("commit note");
    assert_eq!(head1.seq, 1);

    // Pack bounded window into IBSL v1 TypedSlab frame and ship across actor_v2 wire door.
    let shape = Shape::Record(vec![
        ("id".into(), Shape::String),
        ("title".into(), Shape::String),
    ]);
    let layout = SlabLayout::compile(&shape).expect("slab layout");
    let frame = session
        .read_window_slab(cid, 16, &layout, StringOffsetUnit::Utf8Bytes)
        .expect("read slab window");
    assert_eq!(frame.row_count, 1);

    let grant = PassthroughGrant {
        correlation: 10,
        grant_id: 20,
        account_partition_id: "acct-1".into(),
        account_partition_epoch: 7,
        carrier_generation: 1,
        permitted_shape_id: SHAPE_ID,
        stream_id: 1,
    };
    session
        .open_stream(grant.clone(), 8, 65_536)
        .expect("open stream");
    let wire_bytes = session
        .frame_window_envelope(&grant, 1, "notes:primary", &frame)
        .expect("encode v2 envelope");

    let mut delivered_rows = Vec::new();
    let verdict = session
        .admit_wire_envelope(&wire_bytes, |env| {
            let rows = decode_rows(&env.payload, &layout).expect("decode IBSL v1 slab");
            delivered_rows = rows;
            Ok(())
        })
        .expect("admit v2 envelope");
    assert!(matches!(verdict, DeliveryVerdict::Accepted { .. }));
    assert_eq!(delivered_rows.len(), 1);

    // Call ibex3 app.ts export in the exact same session.
    let sig = CallSignature {
        args: vec![Shape::String],
        result: Some(Shape::String),
    };
    let answer = session
        .call_module("formatNote", &[Value::str("Buy milk")], Some(&sig))
        .expect("call ibex3 export");
    assert_eq!(answer, Value::str("Note: Buy milk"));

    // Transition screen stream owner to Retired -> subsequent stream frame is dropped atomically.
    session
        .set_owner_life(grant.stream_id, OwnerLife::Retired)
        .expect("retire stream");
    let wire_bytes_2 = session
        .frame_window_envelope(&grant, 2, "notes:primary", &frame)
        .expect("encode second envelope");
    let verdict2 = session
        .admit_wire_envelope(&wire_bytes_2, |_| panic!("retired owner must not deliver"))
        .expect("dropped for retired owner");
    assert_eq!(verdict2, DeliveryVerdict::DroppedOwnerEnded);
}

#[test]
fn seeded_version_disagreement_and_stale_epoch_refused_and_core_data_stays_pure() {
    // Seed 1: engine/core-data/Cargo.toml must stay pure (no store/collection or exact-js-api; P9).
    let core_data_toml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../core-data/Cargo.toml"
    ))
    .expect("read engine/core-data/Cargo.toml");
    assert!(
        !core_data_toml.contains("exact-collection") && !core_data_toml.contains("exact-js-api"),
        "engine/core-data must stay pure without store/collection or exact-js-api"
    );

    // Seed 2: v1 wire envelope refused with VersionDisagreement without retiring carrier.
    let dir = TempDir::new().unwrap();
    let (cid, desc) = notes_descriptor();
    let native_dir =
        NativeDirectory::new(collection_partition(APP_ID, COLL_NAME), Default::default());
    let store = native_dir.create(dir.path(), 1, 1).unwrap();
    let mut session: CoreOriginSession<_, IbexEngine> = CoreOriginSession::new("acct-1", 7);
    session
        .mount_collection(cid, store, desc, APP_ID, COLL_NAME, None)
        .unwrap();

    let bad_ver = Envelope {
        version: 1,
        correlation: 1,
        grant_id: 2,
        stream_id: 1,
        seq: 1,
        account_partition_epoch: 7,
        shape_id: SHAPE_ID,
        ordering_key: "k".into(),
        payload: vec![1, 2],
    }
    .encode()
    .unwrap();
    assert_eq!(
        session.admit_wire_envelope(&bad_ver, |_| Ok(())),
        Err(CoreOriginError::Wire(WireError::VersionDisagreement {
            expected: WIRE_VERSION_V2,
            got: 1,
        }))
    );

    // Seed 3: stale account epoch refused.
    let stale = Envelope {
        version: WIRE_VERSION_V2,
        correlation: 1,
        grant_id: 2,
        stream_id: 1,
        seq: 1,
        account_partition_epoch: 6,
        shape_id: SHAPE_ID,
        ordering_key: "k".into(),
        payload: vec![1, 2],
    }
    .encode()
    .unwrap();
    assert!(matches!(
        session.admit_wire_envelope(&stale, |_| Ok(())),
        Err(CoreOriginError::Actor(_))
    ));

    // Verify CollectionLinks const flags.
    let links = CollectionLinks::FLAT
        .with_mapped_fields()
        .with_served_order();
    assert!(links.has_mapped_fields() && links.has_served_order() && !links.has_projected_order());
}
