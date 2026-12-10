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
    assert_eq!(r.u32().unwrap(), exact_plan::FORMAT_VERSION);
    r.bytes(16).unwrap(); // format_digest + kernel_schema_digest
    r.str().unwrap(); // app_id
    let header_mask = r.u8().unwrap();
    let header_fields = schema["header"].as_array().unwrap();
    for (bit, field) in header_fields[1..].iter().enumerate() {
        if (header_mask & (1u8 << bit)) == 0 {
            continue;
        }
        if field["codec"] == "string" {
            r.str().unwrap();
        } else {
            r.u32().unwrap();
        }
    }
    if (header_mask & exact_plan::HEADER_EXT_FEATURES) != 0 {
        r.bytes(16).unwrap(); // req_tables: u128
        let opt_count = r.u8().unwrap() as usize;
        for _ in 0..opt_count {
            r.u8().unwrap();
            r.u64().unwrap();
        }
    }
    if (header_mask & exact_plan::HEADER_COMPILER_IDENTITY) != 0 {
        r.u64().unwrap();
    }
    let pool_mask = r.u8().unwrap();
    if (pool_mask & 1) != 0 {
        for _ in 0..r.u32().unwrap() {
            r.str().unwrap();
        }
    }
    if (pool_mask & 2) != 0 {
        let n = r.u32().unwrap() as usize;
        r.bytes(n).unwrap();
    }
    if (pool_mask & 4) != 0 {
        let n = r.u32().unwrap() as usize;
        r.bytes(n).unwrap();
    }
    let tables = schema["tables"].as_array().unwrap();
    let table_count = r.u8().unwrap() as usize;
    let mut counts = vec![0usize; tables.len()];
    let mut dir = Vec::with_capacity(table_count);
    for _ in 0..table_count {
        let entry = r.u32().unwrap();
        let id = (entry >> 24) as usize;
        let count = (entry & exact_plan::MAX_TABLE_ROWS) as usize;
        counts[id] = count;
        dir.push((id, count));
    }
    for (id, t) in tables.iter().enumerate() {
        let name = t["name"].as_str().unwrap();
        assert_eq!(
            usage.get(&format!("table.{name}")).copied().unwrap_or(0),
            counts[id],
            "{name}"
        );
    }
    for (id, n) in dir {
        let row: usize = tables[id]["fields"]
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
        for instruction in exact_plan::bytecode::instructions(p.code(c)) {
            let i = instruction.unwrap();
            *vm.entry(format!("opcode.{:?}", i.op)).or_default() += 1;
            if i.op == exact_plan::Opcode::Call {
                let f = Stdlib::from_wire(i.args[0] as u8).unwrap();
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
