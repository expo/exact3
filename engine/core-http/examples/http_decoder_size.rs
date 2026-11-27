#![forbid(unsafe_code)]
#[path = "../../core/tests/support/interim_plan.rs"]
mod interim_plan;
use core::hint::black_box;
use exact_core::{
    codec::{FieldDesc, TypeDesc, WireKind},
    keyed::{KeyedCollection, RowBinding, RowSchema},
    CoreSession,
};
use exact_core_http::StreamingJsonDecoder;
use interim_plan::INTERIM_TEXT_PLAN;
use std::process::ExitCode;

fn probe() -> Option<()> {
    let mut session = CoreSession::new(1);
    session.boot_plan(black_box(INTERIM_TEXT_PLAN)).ok()?;
    black_box(session.take_revision())?;
    let root = session.reader().node_at(0)?.id;
    let fields = &[FieldDesc {
        id: 0,
        wire_kind: WireKind::Utf8,
        offset: 0,
        max_len: 64,
    }];
    let old = KeyedCollection::empty(
        1,
        root,
        RowSchema {
            desc: TypeDesc {
                tag: 1,
                version: 1,
                fields,
            },
            key_field: 0,
        },
        RowBinding::text(0),
    )
    .ok()?;
    let body = black_box(br#"[{"name":"hello"}]"#);
    let decoder = StreamingJsonDecoder::new(&["name"], 64);
    black_box(decoder.decode_stream(body.iter().copied(), &old).ok()?);
    Some(())
}

fn main() -> ExitCode {
    if probe().is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
