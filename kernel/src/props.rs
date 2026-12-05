#[cfg(test)]
use crate::generated::{PropId, PropKind};
pub use exact_scene_schema::dom::props::{PropList, PropValue};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_inline_and_long_text_clones_share_storage() {
        for text in ["", "a", "界é", "12345678901234567890123"] {
            let PropValue::Str(value) = PropValue::from(text) else {
                unreachable!()
            };
            assert!(!value.is_heap_allocated());
            assert_eq!(value.as_str(), text);
            assert_eq!(PropValue::from(text.to_string()).as_str(), Some(text));
        }
        for text in ["123456789012345678901234", "界".repeat(1024).as_str()] {
            let value = PropValue::from(text);
            let kept = value.clone();
            assert_eq!(
                value.as_str().unwrap().as_ptr(),
                kept.as_str().unwrap().as_ptr()
            );
            drop(value);
            assert_eq!(kept.as_str(), Some(text));
        }
    }

    #[test]
    fn text_storage_preserves_wire_exports_and_independent_kernel_forks() {
        use crate::{wire, Kernel, MonospaceMeasurer, NodeType, Op};
        for text in [
            "".to_string(),
            "12345678901234567890123".to_string(),
            "123456789012345678901234".to_string(),
            "界é\0e\u{301}\r\n".repeat(300),
            "\n\n          ".repeat(8),
        ] {
            let set = Op::SetProp {
                id: 1,
                prop: PropId::Text,
                value: text.as_str().into(),
            };
            let mut encoded = wire::codec::Writer::new();
            set.encode_payload(&mut encoded);
            let mut expected = wire::codec::Writer::new();
            expected.u16(PropId::Text as u16);
            expected.u8(PropKind::Str as u8);
            expected.string(&text);
            assert_eq!(encoded.into_vec(), expected.into_vec());
            let ops = [
                Op::CreateView {
                    id: 1,
                    node_type: NodeType::Text,
                },
                set,
                Op::AttachRoot { id: 1 },
            ];
            let mut structured = Kernel::with_monospace();
            structured.apply(0, 1, &ops).unwrap();
            let mut decoded = Kernel::with_monospace();
            decoded.apply_frame(&wire::encode(0, 1, &ops)).unwrap();
            drop(ops);
            assert_eq!(
                structured.export(None).unwrap(),
                decoded.export(None).unwrap()
            );
            let snapshot = crate::export::decode(&decoded.export(None).unwrap()).unwrap();
            assert_eq!(snapshot.props[0].str(PropId::Text), Some(text.as_str()));
            let fork = structured.rehydrate(Box::new(MonospaceMeasurer::default()));
            structured
                .apply(
                    0,
                    2,
                    &[Op::SetProp {
                        id: 1,
                        prop: PropId::Text,
                        value: "changed".into(),
                    }],
                )
                .unwrap();
            assert_eq!(
                fork.node(1).unwrap().props.str(PropId::Text),
                Some(text.as_str())
            );
            assert_eq!(
                decoded.node(1).unwrap().props.str(PropId::Text),
                Some(text.as_str())
            );
        }
    }

    #[test]
    fn set_get_remove_keep_sorted_order() {
        let mut list = PropList::new();
        assert!(list.set(PropId::TestId, "b".into()).is_none());
        assert!(list.set(PropId::Text, "a".into()).is_none());
        assert!(list.set(PropId::Disabled, true.into()).is_none());
        let ids: Vec<_> = list.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, vec![PropId::Text, PropId::Disabled, PropId::TestId]);
        assert_eq!(list.str(PropId::Text), Some("a"));
        assert_eq!(list.bool(PropId::Disabled), Some(true));
        assert_eq!(
            list.set(PropId::Text, "c".into()),
            Some(PropValue::Str("a".into()))
        );
        assert_eq!(list.remove(PropId::Disabled), Some(PropValue::Bool(true)));
        assert!(list.remove(PropId::Disabled).is_none());
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn kinds_match_declared_kinds() {
        assert_eq!(PropValue::from("x").kind(), PropKind::Str);
        assert_eq!(PropValue::from(true).kind(), PropKind::Bool);
        assert_eq!(PropValue::from(3i64).kind(), PropKind::Int);
        assert_eq!(PropValue::from(1.5f64).kind(), PropKind::Float);
        assert_eq!(PropId::Text.kind(), PropKind::Str);
        assert_eq!(PropId::Disabled.kind(), PropKind::Bool);
        assert_eq!(PropId::TabIndex.kind(), PropKind::Int);
        assert_eq!(PropId::Volume.kind(), PropKind::Float);
    }
    fn native_rows_agree(schema: &serde_json::Value) -> bool {
        PropId::ALL.into_iter().all(|p| {
            let row = schema["props"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == p as u16);
            match p.image_hint() {
                Some((values, native)) => row.is_some_and(|r| {
                    r["image_hint"][0] == serde_json::json!(values)
                        && r["image_hint"][1] == native
                        && native.starts_with("inert:")
                }),
                None => true,
            }
        })
    }

    #[test]
    fn image_hint_schema_comparison_sees_native_inert_rows() {
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../tables/schema.json")).unwrap();
        assert_eq!(
            PropId::ALL
                .into_iter()
                .filter(|p| p.image_hint().is_some())
                .count(),
            2
        );
        assert!(native_rows_agree(&schema));
        for prop in ["loading", "fetchpriority"] {
            let mut seed = schema.clone();
            seed["props"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|r| r["name"] == prop)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("image_hint");
            assert!(!native_rows_agree(&seed));
        }
    }
}
