//! The core's own counted work for each Rows operation on its product links, in a
//! development build, at 10 and 10,000 rows: the scene, layout and demand counters
//! `CoreEngine::work` exports, beside the instruction table.
use exact_core_cost::drive::{rows_op, Op};
use exact_core_cost::*;

fn counted(n: usize, op: Op) -> Vec<(String, i64)> {
    let decoded = decode(product::rows::BYTES);
    let mut readings = vec![];
    let e = product::rows::core(&decoded);
    rows_op(e, n, op, |e| readings.push(counts(e)));
    let before = if readings[0].is_empty() {
        readings[1].iter().map(|(k, _)| (k.clone(), 0)).collect()
    } else {
        readings[0].clone()
    };
    delta(&before, &readings[1])
}

#[test]
#[ignore = "development counters over every Rows operation at 10 and 10,000 rows"]
fn rows_counted_work() {
    assert!(cfg!(debug_assertions), "counting is development-only");
    let sizes: Vec<usize> = std::env::var("EXACT_CORE_COST_SIZES")
        .map(|v| v.split(',').map(|n| n.parse().unwrap()).collect())
        .unwrap_or(vec![10, 10_000]);
    for &n in &sizes {
        for op in Op::matrix(n) {
            let work = counted(n, op);
            println!(
                "COUNTED {}",
                serde_json::json!({"n": n, "op": op.name(n), "work": work})
            );
        }
    }
}
