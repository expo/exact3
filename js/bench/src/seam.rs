use super::*;
use exact_js_bridge::Bridge;
fn data(n: usize) -> (Shape, Value, Value) {
    let sh = Shape::Record(
        ["id", "platform", "minute", "line", "station", "notice"]
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k.into(), if i < 3 { Shape::Number } else { Shape::String }))
            .collect(),
    );
    let notice = Value::str(&format!("{}Check signs.", "Next stop. ".repeat(14)));
    let long_notice = Value::str(&format!("{} ", notice.text()));
    let rows = |shift| {
        Value::list(
            (0..n)
                .map(|i| {
                    Value::record(vec![
                        Value::Number(i as f64),
                        Value::Number(2.),
                        Value::Number((i % 60) as f64 + shift),
                        Value::str("local"),
                        Value::str("Central"),
                        if i < 1799 {
                            long_notice.clone()
                        } else {
                            notice.clone()
                        },
                    ])
                })
                .collect(),
        )
    };
    (Shape::List(Box::new(sh)), rows(0.), rows(1.))
}
pub(super) fn j2() {
    let (_, p) = program(
        r#"
        let saved;
        export function incoming(rows){saved=rows}
        export function outgoing(){return saved}
        function change(rows){return rows.map(r=>({id:r.id,platform:r.platform,minute:r.minute+1,line:r.line,station:r.station,notice:r.notice}))}
        export function transform(rows){return change(rows)}
        export function wire(text){return JSON.stringify(change(JSON.parse(text)))}"#,
    );
    println!("\n| J2 rows | JSON bytes | Bridge in ms | Bridge out ms | JSON encode ms | JSON decode ms | Cold bridge ms | Cold JSON ms | Warm bridge ms | Warm JSON ms | JSON/bridge | Seam visits | VM fuel |\n|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    let mut cost = Vec::new();
    for n in [512, 4096] {
        let (shape, input, expected) = data(n);
        let sh = std::slice::from_ref(&shape);
        let input = std::slice::from_ref(&input);
        let mut r = load(&p, false);
        Bridge::register_shape(&mut r, &shape).unwrap();
        let incoming = median(|| {
            assert_eq!(
                call(&mut r, "incoming", input, sh, &Shape::Unit),
                Value::Unit
            )
        });
        let outgoing = median(|| assert_eq!(call(&mut r, "outgoing", &[], &[], &shape), input[0]));
        let before = r.fuel_spent();
        let before_visits = r.seam_stats().visits();
        assert_eq!(call(&mut r, "transform", input, sh, &shape), expected);
        let fuel = r.fuel_spent() - before;
        let visits = r.seam_stats().visits() - before_visits;
        cost.push(visits);
        let bridged = median(|| assert_eq!(call(&mut r, "transform", input, sh, &shape), expected));
        let encode = || {
            exact_js_value::to_json(&input[0], &shape)
                .unwrap()
                .to_string()
        };
        let text = encode();
        if n == 4096 {
            assert_eq!(text.len(), 1 << 20);
        }
        let decode =
            |t: &str| exact_js_value::from_json(&serde_json::from_str(t).unwrap(), &shape).unwrap();
        let json_in = median(|| assert_eq!(encode(), text));
        let json_out = median(|| assert_eq!(decode(&text), input[0]));
        let mut json_r = load(&p, false);
        let wire = |realm: &mut Realm| {
            let answer = call(
                realm,
                "wire",
                &[Value::str(&encode())],
                &[Shape::String],
                &Shape::String,
            );
            assert_eq!(decode(answer.text()), expected)
        };
        let json = median(|| wire(&mut json_r));
        let cold_json = median(|| wire(&mut load(&p, false)));
        let cold_bridge = median(|| {
            assert_eq!(
                call(&mut load(&p, false), "transform", input, sh, &shape),
                expected
            )
        });
        println!("| {n} | {} | {incoming:.3} | {outgoing:.3} | {json_in:.3} | {json_out:.3} | {cold_bridge:.3} | {cold_json:.3} | {bridged:.3} | {json:.3} | {:.2}× | {visits} | {fuel} |",text.len(),json/bridged);
    }
    assert_eq!(
        cost[1] - 2,
        8 * (cost[0] - 2),
        "two list roots plus the per-row work"
    );
    println!(
        "\nJ2 8× input used {:.2}× seam visits.",
        cost[1] as f64 / cost[0] as f64
    );
}
