use super::tests::*;
use super::*;
use faults::{Action, Faults, Row};
use std::collections::BTreeMap;
fn s<'a>(v: &'a toml::Value, k: &str) -> &'a str {
    v.get(k).and_then(|v| v.as_str()).unwrap_or("")
}
fn n(v: &toml::Value, k: &str) -> u64 {
    v.get(k).and_then(|v| v.as_integer()).unwrap_or(0) as u64
}
fn headers(v: &toml::Value) -> Vec<(String, String)> {
    v.get("headers")
        .and_then(|v| v.as_table())
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect()
}
fn expected(req: &toml::Value, got: &[(Exchange, Reply)], name: &str) {
    match s(req, "gets") {
        "pass" | "pending" | "parked" => assert!(got.is_empty(), "{name}: {got:?}"),
        "unreachable" => assert!(
            matches!(got, [(_, Reply::Failed { kind: exact_engine_api::FailureKind::Network, message })] if message.contains("unreachable")),
            "{name}: {got:?}"
        ),
        "dropped" => assert!(
            matches!(got, [(_, Reply::Failed { kind: exact_engine_api::FailureKind::Network, message })] if message.contains("dropped after headers")),
            "{name}: {got:?}"
        ),
        status => {
            assert!(
                matches!(got, [(_, Reply::Response { status: seen, .. })] if seen.to_string()==status),
                "{name}: {got:?}"
            );
            if let [(
                _,
                Reply::Response {
                    body,
                    headers: seen,
                    ..
                },
            )] = got
            {
                if req.get("body").is_some() {
                    assert_eq!(body, s(req, "body").as_bytes(), "{name}");
                }
                if req.get("headers").is_some() {
                    assert_eq!(*seen, headers(req), "{name}");
                }
            }
        }
    }
}
#[derive(Default)]
struct ReferenceFaults(Vec<(String, Option<u32>, Option<u32>, u32, bool)>);

impl ReferenceFaults {
    fn arm(&mut self, prefix: &str, times: Option<u32>) -> Result<(), String> {
        self.0.retain(|f| f.0 != prefix);
        self.0.push((prefix.to_string(), times, times, 0, true));
        Ok(())
    }

    fn pass(&mut self, prefix: &str) -> bool {
        let entry = self.0.iter_mut().find(|f| f.0 == prefix);
        entry.map(|f| f.4 = false).is_some()
    }

    fn take(&mut self, url: &str) -> bool {
        let hit = self
            .0
            .iter_mut()
            .filter(|f| f.4 && f.2 != Some(0) && url.starts_with(&f.0))
            .max_by_key(|f| f.0.len());
        match hit {
            Some(f) => {
                f.3 += 1;
                f.2 = f.2.map(|n| n - 1);
                true
            }
            None => false,
        }
    }

    fn hits(&self) -> Vec<u32> {
        self.0.iter().map(|f| f.3).collect()
    }
}

#[test]
fn cases_agree_with_the_copied_fault_table() {
    let data: toml::Value = toml::from_str(include_str!("../cases.toml")).unwrap();
    let (mut both, mut alone) = (0, 0);
    for case in data["case"].as_array().unwrap() {
        let name = s(case, "name");
        let shared = case["shared"].as_bool().unwrap();
        let mut old = ReferenceFaults::default();
        let mut rows = vec![];
        for r in case["table"].as_array().unwrap() {
            let prefix = s(r, "prefix").to_string();
            let times = r.get("times").map(|v| v.as_integer().unwrap() as u32);
            if shared {
                old.arm(&prefix, times).unwrap();
            }
            let action = match s(r, "action") {
                "unreachable" => Action::Unreachable,
                "pass" => Action::Pass,
                "dropped" => Action::Dropped {
                    status: 200,
                    headers: headers(r),
                },
                _ => Action::Answer(Reply::Response {
                    status: r.get("status").map_or(200, |_| n(r, "status")) as u16,
                    headers: headers(r),
                    body: s(r, "body").as_bytes().to_vec(),
                }),
            };
            rows.push(Row {
                prefix,
                times,
                method: r.get("method").map(|v| v.as_str().unwrap().to_string()),
                action,
                after: n(r, "after"),
                park: r.get("park").and_then(|v| v.as_bool()).unwrap_or(false),
            });
        }
        let mut faults = Faults::new(rows).unwrap();
        let (mut loader, mut engine) = (Loader::new(1024), Stub::default());
        let mut labels = BTreeMap::new();
        for req in case["requests"].as_array().unwrap() {
            let pass = s(req, "pass");
            if !pass.is_empty() {
                let passed = faults.pass(pass);
                if shared {
                    assert_eq!(passed, old.pass(pass));
                }
                continue;
            }
            let now = n(req, "now");
            let release = s(req, "release");
            let got = if !release.is_empty() {
                vec![faults.release(&labels[release]).unwrap()]
            } else if req.get("settle").is_some() {
                let settled = faults.settle(n(req, "settle"));
                assert_eq!(settled.parked.len(), n(req, "parked") as usize, "{name}");
                settled.completed
            } else {
                let method = if s(req, "method").is_empty() {
                    "GET"
                } else {
                    s(req, "method")
                };
                let forced = req.get("forced").and_then(|v| v.as_bool()).unwrap_or(true);
                engine.ask(method, forced);
                engine.work[0].url = s(req, "url").into();
                faults.clock(now);
                loader.pump(&mut engine, &mut faults, now);
                let started = faults.take_started();
                assert_eq!(
                    started.len(),
                    1,
                    "{name}: every request starts its own exchange"
                );
                labels.insert(s(req, "label").to_string(), started[0].capability.clone());
                let settled = faults.settle(now);
                if s(req, "gets") == "parked" {
                    assert!(!settled.parked.is_empty(), "{name}");
                }
                settled.completed
            };
            expected(req, &got, name);
            if shared {
                assert_eq!(old.take(s(req, "url")), !got.is_empty(), "{name}");
            }
            for (x, reply) in got {
                loader.complete(&x, reply, now);
            }
            loader.pump(&mut engine, &mut faults, now);
        }
        let hits = case["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_integer().unwrap() as u32)
            .collect::<Vec<_>>();
        assert_eq!(faults.hits(), hits, "{name}");
        if let Some(order) = case.get("order") {
            assert_eq!(
                engine.delivered.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
                order
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_integer().unwrap() as u64)
                    .collect::<Vec<_>>(),
                "{name}"
            );
        }
        if shared {
            assert_eq!(old.hits(), hits);
            both += 1;
        } else {
            alone += 1;
        }
    }
    assert_eq!((both, alone), (3, 6));
    println!("{both} cases against both tables; {alone} loader-only cases");
}
