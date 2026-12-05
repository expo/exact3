//! A declared source's request, written from its row and its arguments, and
//! its reply read (LLP 1162.001 D1, D2). Pure: the runner's `fetches.rs`
//! applies them, and `host/web-js/fetches.js` repeats them for the JS target.

use serde_json::Value as Json;

pub use exact_plan::fetch_template::{argument, encode, expand, Part};

/// Request JSON uses the same finite-number spelling as a URL or text value.
/// Object order and null optionals retain the declared-source wire contract.
pub(crate) fn request_json(json: &Json, out: &mut String) {
    request_json_into(
        json,
        out,
        #[cfg(test)]
        &mut 0,
    );
}

fn request_json_into(json: &Json, out: &mut String, #[cfg(test)] visits: &mut usize) {
    #[cfg(test)]
    {
        *visits += 1;
    }
    match json {
        Json::Number(n) => crate::stdlib::push_number(n.as_f64().expect("a JSON number"), out),
        Json::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                request_json_into(
                    item,
                    out,
                    #[cfg(test)]
                    visits,
                );
            }
            out.push(']');
        }
        Json::Object(fields) => {
            out.push('{');
            for (i, (key, value)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).expect("a JSON key"));
                out.push(':');
                request_json_into(
                    value,
                    out,
                    #[cfg(test)]
                    visits,
                );
            }
            out.push('}');
        }
        _ => out.push_str(&json.to_string()),
    }
}

pub use exact_js_value::declared::{graphql_error, pointer};

#[cfg(test)]
mod tests {
    use super::*;
    use exact_plan::Value;

    #[test]
    fn request_json_visits_each_input_node_once_and_refuses_repeated_work() {
        for n in [8, 64] {
            let input = serde_json::json!({"alpha":24.0,"items":vec![24.5;n]});
            let bound = n + 3; // object, scalar, array, then N array elements
            for repeat in [false, true] {
                let start = std::time::Instant::now();
                let (mut out, mut visits) = (String::new(), 0);
                request_json_into(&input, &mut out, &mut visits);
                if repeat {
                    request_json_into(&input, &mut String::new(), &mut visits);
                }
                assert_eq!(
                    out,
                    format!("{{\"alpha\":24,\"items\":[{}]}}", vec!["24.5"; n].join(","))
                );
                assert_eq!(visits <= bound, !repeat);
                println!("REQUEST_JSON_WORK=N:{n}, visits:{visits}, bound:{bound}, repeated:{repeat}, elapsed_us:{}", start.elapsed().as_micros());
            }
        }
    }

    #[test]
    fn a_template_encodes_all_but_the_unreserved() {
        assert_eq!(encode("Palo Alto & 1/2"), "Palo%20Alto%20%26%201%2F2");
        assert_eq!(encode("a-b.c_d~e"), "a-b.c_d~e");
        assert_eq!(encode("é"), "%C3%A9");
        let names = ["q", "n", "b"];
        let args = [Value::str("a b"), Value::Number(52.5), Value::Bool(true)];
        let url = expand("https://x.test/s?q={q}&n={n}&b={b}", |p| match p {
            Part::Param(name) => argument(&names, &args, name).map(|t| encode(&t)),
            Part::Secret(_) => None,
        });
        assert_eq!(
            url.as_deref(),
            Some("https://x.test/s?q=a%20b&n=52.5&b=true")
        );
        assert_eq!(expand("Bearer {secret:t}", |_| None), None);
    }

    #[test]
    fn a_pointer_reads_rfc_6901() {
        let json: Json = serde_json::from_str(r#"{"a":{"b/c":[1,{"~d":2}]},"":3}"#).unwrap();
        assert_eq!(pointer(&json, ""), Some(&json));
        assert_eq!(pointer(&json, "/a/b~1c/0"), Some(&Json::from(1)));
        assert_eq!(pointer(&json, "/a/b~1c/1/~0d"), Some(&Json::from(2)));
        assert_eq!(pointer(&json, "/"), Some(&Json::from(3)));
        assert_eq!(pointer(&json, "/a/b~1c/01"), None);
        assert_eq!(pointer(&json, "/a/missing"), None);
    }

    #[test]
    fn a_graphql_error_is_its_first() {
        let json: Json = serde_json::from_str(
            r#"{"data":null,"errors":[{"message":"no repo","extensions":{"code":"NOT_FOUND"}},{"message":"x"}]}"#,
        )
       .unwrap();
        assert_eq!(
            graphql_error(&json),
            Some(("no repo".into(), "NOT_FOUND".into()))
        );
        assert_eq!(graphql_error(&serde_json::json!({"data": 1})), None);
        assert_eq!(graphql_error(&serde_json::json!({"errors": []})), None);
    }
}
