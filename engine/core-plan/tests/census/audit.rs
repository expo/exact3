//! Two independent counts: the encoded table directory and the runner's VM decoder.
use exact_core_plan::Counts;
use exact_plan::{bytes::Reader, BindingKind, Plan, Stdlib};
use serde_json::Value;

fn width(codec: &str) -> usize {
    match codec.split(':').next().unwrap() {
        "bool" | "u8" | "enum" => 1,
        "u16" => 2,
        "u32" | "i32" | "idx" | "opt" | "str" => 4,
        "f64" | "range" | "bytes" | "code" => 8,
        other => panic!("unknown row codec {other}"),
    }
}

pub fn check(p: &Plan, bytes: &[u8], usage: &Counts, schema: &Value) {
    let mut r = Reader::new(bytes);
    assert_eq!(r.bytes(4).unwrap(), exact_plan::MAGIC);
    assert_eq!(r.u32().unwrap(), 6);
    r.bytes(24).unwrap();
    for field in schema["header"].as_array().unwrap() {
        if field["codec"] == "string" {
            r.str().unwrap();
        } else {
            r.u32().unwrap();
        }
    }
    for _ in 0..r.u32().unwrap() {
        r.str().unwrap();
    }
    for _ in 0..2 {
        let n = r.u32().unwrap() as usize;
        r.bytes(n).unwrap();
    }
    for t in schema["tables"].as_array().unwrap() {
        let n = if r.is_empty() {
            assert!(t["omit_empty_tail"] == true || t["format_extension"] == true);
            0
        } else {
            r.u32().unwrap() as usize
        };
        let name = t["name"].as_str().unwrap();
        assert_eq!(
            usage.get(&format!("table.{name}")).copied().unwrap_or(0),
            n,
            "{name}"
        );
        let row: usize = t["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| width(f["codec"].as_str().unwrap()))
            .sum();
        r.bytes(n * row).unwrap();
    }
    assert!(r.is_empty());
    let mut vm = Counts::new();
    p.each_code(&mut |c| {
        let mut r = Reader::new(p.code(c));
        while !r.is_empty() {
            let (op, args) = exact_core_eval::instruction(&mut r).unwrap();
            *vm.entry(format!("opcode.{op:?}")).or_default() += 1;
            if op == exact_plan::Opcode::Call {
                let f = Stdlib::from_wire(args[0] as u8).unwrap();
                *vm.entry(format!("stdlib.{}", f.name())).or_default() += 1;
            }
        }
    });
    let reported: Counts = usage
        .iter()
        .filter(|(k, _)| k.starts_with("opcode.") || k.starts_with("stdlib."))
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    assert_eq!(vm, reported);
    let total = |prefix: &str| {
        usage
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(_, v)| v)
            .sum::<usize>()
    };
    assert_eq!(total("node."), p.nodes.len());
    let styles = p
        .bindings
        .iter()
        .filter(|b| b.kind == BindingKind::Style)
        .count();
    assert_eq!(total("style."), styles);
    // Ownership restrictions are separate from the prop's wire identity.
    assert_eq!(
        total("prop.")
            - usage.get("prop.text.non-text-node").copied().unwrap_or(0)
            - usage
                .get("prop.imageSource.non-image-node")
                .copied()
                .unwrap_or(0),
        p.bindings.len() - styles
    );
}
