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

#[test]
fn displaced_leaves_reuse_only_private_storage_and_replace_all_fields() {
    let mut rows = LeafRows::default();
    let mut node = Node {
        row: Row {
            key: "first".into(),
            text: Some(String::from("Ω\0長")),
            test_id: Some(String::from("old name")),
        },
        kind: LayoutKind::Text,
        declaration: 1,
        fields: Vec::new(),
        children: Vec::new(),
    };
    let first = rows.write(node.clone(), String::as_str);
    let storage = first.as_ptr();
    let address = match &first[0] {
        Scalar::Utf8(key) => key.as_ptr(),
        _ => unreachable!(),
    };
    rows.keep(first);
    assert!(rows.take_key(1).is_none());
    node.row.key = rows.take_key(0).unwrap();
    assert!(node.row.key.is_empty());
    node.row.key.push_str("next");
    assert_eq!(node.row.key.as_ptr(), address);
    node.row.text = None;
    node.row.test_id = Some(String::new());
    node.declaration = 2;
    node.kind = LayoutKind::Container;
    let second = rows.write(node.clone(), String::as_str);
    assert_eq!(storage, second.as_ptr());
    assert_eq!(matches_row(&second, &node, String::as_str), Some(true));

    let held = second.clone();
    rows.keep(second);
    assert!(rows.take_key(0).is_none());
    assert_eq!(matches_row(&held, &node, String::as_str), Some(true));
    let mut next = node.clone();
    next.row.text = Some(String::new());
    next.row.test_id = None;
    let third = rows.write(next.clone(), String::as_str);
    assert_ne!(held.as_ptr(), third.as_ptr());
    assert_eq!(matches_row(&held, &node, String::as_str), Some(true));
    assert_eq!(matches_row(&third, &next, String::as_str), Some(true));
}

#[test]
fn displaced_leaf_storage_bounds_count_and_string_capacity() {
    let mut rows = LeafRows::default();
    let row = |key: String, text: String, name: String| -> Rc<[Scalar]> {
        Rc::new([
            Scalar::Utf8(key),
            Scalar::Utf8(text),
            Scalar::Bool(true),
            Scalar::Utf8(name),
            Scalar::Bool(true),
            Scalar::U32(1),
            Scalar::U32(1),
        ])
    };
    rows.keep(row(
        String::with_capacity(64),
        String::with_capacity(64),
        "x".into(),
    ));
    assert!(rows.0.is_empty());
    for _ in 0..17 {
        rows.keep(row("k".into(), "text".into(), "name".into()));
    }
    assert_eq!(rows.0.len(), 16);
}
