//! A Forma template keeps its identity from the compiler through the Apple catalogue.
use exact_apple_stamp::vectors::{bake, needed};
use exact_vector::record::{decode_runtime, Paint};
use std::fs;

fn plan(source: &str) -> exact_plan::Plan {
    let app = tempfile::tempdir().unwrap();
    let dir = app.path();
    fs::create_dir(dir.join("assets")).unwrap();
    fs::write(dir.join("assets/shape.svg"), r#"<svg viewBox="-2 -1 12 8" fill="currentColor"><path fill-rule="evenodd" d="M0 0h7v6H0ZM1 1h4v4H1Z"/><path fill-rule="evenodd" d="M8 0h1v2H8Z"/></svg>"#).unwrap();
    fs::write(
        dir.join("app.json"),
        r#"{"app":{"id":"dev.test.icons","name":"Icons"},"host":{"ios":{}}}"#,
    )
    .unwrap();
    fs::write(dir.join("app.forma"), "forma app\n\ntheme\n  ink = #000000\n\nicons\n  icon.shape = icon(svg \"shape.svg\")\n  icon.system = icon(sf \"heart.fill\", svg \"shape.svg\")\n").unwrap();
    let file = dir.join("app.contract");
    fs::write(&file, format!("component App:\n  view:\n    column:\n      image \"symbol:icon.{source}\"\n      image \"symbol:icon.{source}\"\n")).unwrap();
    contract::compile_path(&file).unwrap()
}

fn image_key(p: &exact_plan::Plan) -> &str {
    let role = p
        .strings
        .iter()
        .filter_map(|s| s.strip_prefix("symbol:"))
        .find(|r| exact_schema::Icon::parse(r).is_some())
        .unwrap();
    exact_schema::apple_symbol_name(role)
}

#[test]
fn apple_template_keeps_its_name_and_is_baked_once() {
    let p = plan("shape");
    assert!(needed(&p));
    assert_eq!(image_key(&p), "shape.svg");
    let bytes = bake(&p).unwrap();
    // Zero SVG sites. Two uses share one named record, in UTF-8 byte order.
    assert_eq!(&bytes[..12], &[0, 0, 0, 0, 1, 0, 0, 0, 9, 0, 0, 0]);
    assert_eq!(&bytes[12..21], image_key(&p).as_bytes());
    assert_eq!(
        u32::from_le_bytes(bytes[21..25].try_into().unwrap()) as usize,
        bytes.len() - 25
    );
    let record = decode_runtime(&bytes[25..]).unwrap();
    assert_eq!(record.view_box, Some([-2., -1., 12., 8.]));
    assert_eq!(record.nodes.len(), 2);
    let shapes: Vec<_> = record
        .nodes
        .iter()
        .map(|n| n.shape.as_ref().unwrap())
        .collect();
    for shape in &shapes {
        assert_eq!(shape.fill, Paint::Current);
        assert_eq!(shape.stroke, Paint::None);
        assert!(shape.even_odd);
    }
    assert_eq!(shapes[0].geometry.segments().len(), 10);
    assert_eq!(shapes[1].geometry.segments().len(), 5);
}

#[test]
fn a_system_symbol_does_not_pay_for_the_fallback() {
    let p = plan("system");
    assert_eq!(image_key(&p), "heart.fill");
    assert!(!needed(&p));
    assert_eq!(bake(&p).unwrap(), [0; 4]);
}

#[test]
fn a_partial_path_or_degenerate_view_box_is_refused() {
    for (bounds, d) in [
        ("0 0 0 2", "M0 0Z"),
        ("0 0 1 1", "M0 0L3"),
        ("0 0 1 1", "M0 0Z;"),
    ] {
        assert!(exact_vector::lower::template(bounds, d, false).is_err());
    }
}
