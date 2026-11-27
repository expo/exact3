use exact_core::{
    codec::{FieldDesc, TypeDesc, WireKind},
    keyed::{KeyedEdit, KeyedReceipt, RowBinding, RowSchema, Scalar},
    layout_seam::{Constraints, LayoutKind},
    style_ir::StyleSite,
    CoreSession, SlotId,
};

pub const DESC: TypeDesc = TypeDesc {
    tag: 31,
    version: 1,
    fields: &[
        FieldDesc {
            id: 1,
            wire_kind: WireKind::U32,
            offset: 0,
            max_len: 4,
        },
        FieldDesc {
            id: 2,
            wire_kind: WireKind::Utf8,
            offset: 4,
            max_len: 2048,
        },
    ],
};
pub fn mount(position: bool) -> (CoreSession, SlotId) {
    mount_with_binding(if position {
        RowBinding::positioned(1, |title, count, position| {
            Ok(format!("{title} at {position} ({count})"))
        })
    } else {
        RowBinding::text(1)
    })
}
pub fn mount_with_binding(binding: RowBinding) -> (CoreSession, SlotId) {
    let mut session = CoreSession::new(19);
    let parent = session
        .turn(|t| {
            let p = t.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(64000, 64000),
                StyleSite::default(),
            )?;
            t.mount_collection(
                p,
                RowSchema {
                    desc: DESC,
                    key_field: 0,
                },
                binding,
            )?;
            Ok(p)
        })
        .unwrap();
    (session, parent)
}
pub fn receipt(s: &CoreSession, p: SlotId, edits: Vec<KeyedEdit>) -> KeyedReceipt {
    KeyedReceipt {
        base: s.collection(p).unwrap().base(),
        edits,
    }
}
pub fn apply(s: &mut CoreSession, p: SlotId, edits: Vec<KeyedEdit>) {
    let r = receipt(s, p, edits);
    s.turn(|t| t.apply_keyed(r)).unwrap()
}
pub fn insert(at: u32, key: u32) -> KeyedEdit {
    KeyedEdit::Insert {
        at,
        fields: vec![Scalar::U32(key), Scalar::Utf8(format!("Note {key}"))],
    }
}
pub fn settle(s: &mut CoreSession) {
    if let Some(r) = s.take_revision() {
        s.acknowledge(r.epoch).unwrap()
    }
}
