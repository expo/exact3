use super::*;

#[test]
fn row_storage_reserves_the_declared_fields_together() {
    let node = Node {
        row: Row {
            key: String::from("a"),
            text: Some(String::from("body")),
            test_id: None,
        },
        declaration: 17,
        kind: LayoutKind::Text,
        fields: Vec::new(),
        children: Vec::new(),
    };
    let (fields, _, _) = scalars(node.clone(), String::as_str);
    assert_eq!(matches_row(&fields, &node, String::as_str), Some(true));
    assert_eq!(fields.capacity(), 7);
}

#[test]
fn borrowed_comparison_rejects_each_changed_child_scalar() {
    let node = Node {
        row: Row {
            key: String::from("a"),
            text: Some(String::from("message")),
            test_id: Some(String::from("row")),
        },
        kind: LayoutKind::Container,
        declaration: 5,
        fields: Vec::new(),
        children: Vec::new(),
    };
    let (fields, _, _) = scalars(node.clone(), String::as_str);
    assert_eq!(matches_row(&fields, &node, String::as_str), Some(true));
    for i in 0..fields.len() {
        let mut changed = fields.clone();
        changed[i] = match &fields[i] {
            Scalar::Utf8(_) => Scalar::Utf8("different".into()),
            Scalar::U32(v) => Scalar::U32(v.wrapping_add(1)),
            Scalar::Bool(v) => Scalar::Bool(!v),
            _ => panic!("unexpected child field"),
        };
        assert_eq!(
            matches_row(&changed, &node, String::as_str),
            (i != 0).then_some(false),
            "field {i}"
        );
    }
    assert_eq!(matches_row(&fields[..6], &node, String::as_str), None);

    let mut empty = node;
    empty.row.test_id = None;
    empty.row.text = None;
    let (fields, _, _) = scalars(empty.clone(), String::as_str);
    assert_eq!(matches_row(&fields, &empty, String::as_str), Some(true));
    empty.row.text = Some(String::new());
    assert_eq!(matches_row(&fields, &empty, String::as_str), Some(false));
    empty.row.text = None;
    empty.row.test_id = Some(String::new());
    assert_eq!(matches_row(&fields, &empty, String::as_str), Some(false));
}
