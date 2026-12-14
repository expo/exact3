//! The route-history product run against the emitted publication, hostless, through the one comparison.
use super::{generate, routes};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};

/// Word `index` of exactly `length` operations over the alphabet, least significant first.
pub fn word(alphabet: &[Value], length: usize, mut index: usize) -> Vec<Value> {
    (0..length)
        .map(|_| {
            let op = alphabet[index % alphabet.len()].clone();
            index /= alphabet.len();
            op
        })
        .collect()
}
/// Every word up to length four is the prefix of a word of length four, and the comparison
/// checks every prefix's checkpoint, so the length-four words run the whole product.
pub fn length_four() -> Vec<Vec<Value>> {
    let a = generate::alphabet();
    (0..a.len().pow(4)).map(|i| word(&a, 4, i)).collect()
}
/// The blocking selection: every word through length two, and `sampled` length-four words
/// drawn by a fixed linear congruential sequence from `seed`.
pub fn blocking(seed: u64, sampled: usize) -> Vec<Vec<Value>> {
    let a = generate::alphabet();
    let mut out: Vec<_> = (0..a.len().pow(2)).map(|i| word(&a, 2, i)).collect();
    out.extend(seeded(seed, sampled));
    out
}
/// `n` length-four words drawn by a fixed linear congruential sequence from `seed`.
pub fn seeded(seed: u64, n: usize) -> Vec<Vec<Value>> {
    let a = generate::alphabet();
    let mut state = seed;
    (0..n)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            word(&a, 4, (state >> 33) as usize % a.len().pow(4))
        })
        .collect()
}
pub fn page(steps: &[Value], plan: &exact_plan::Plan, title: &str) -> Value {
    routes::trace_plan(
        &generate::case("history", generate::FIXTURE, "/items/a", json!(steps), &[]),
        plan.clone(),
        title.into(),
    )
}
/// The history as the carriers print it: the entry, then each step.
pub fn history(entry: &str, steps: &[Value]) -> String {
    std::iter::once(entry.to_owned())
        .chain(steps.iter().map(|s| {
            [&s["op"], &s["url"], &s["ticket"], &s["id"], &s["value"]]
                .iter()
                .filter(|v| !v.is_null())
                .map(|v| v.as_str().map_or(v.to_string(), str::to_owned))
                .collect::<Vec<_>>()
                .join(" ")
        }))
        .collect::<Vec<_>>()
        .join(" · ")
}
#[derive(Default)]
pub struct Run {
    pub runs: usize,
    pub failed: usize,
    pub frames: usize,
    pub ms: f64,
    pub failures: Vec<(String, String)>,
    pub stacks: BTreeSet<String>,
    pub missing_pushes: BTreeMap<String, String>,
    pub missing_push_runs: usize,
}
impl Run {
    pub fn include(&mut self, segment: Self) {
        self.runs += segment.runs;
        self.failed += segment.failed;
        self.frames += segment.frames;
        self.failures.extend(segment.failures);
        self.stacks.extend(segment.stacks);
        self.missing_pushes.extend(segment.missing_pushes);
        self.missing_push_runs += segment.missing_push_runs;
    }

    pub fn report(&self, product: &str, elapsed: std::time::Duration) -> String {
        let mut ordered: Vec<_> = self.failures.iter().collect();
        ordered.sort_by_key(|(h, _)| (h.matches(" · ").count(), h.len(), h));
        let mut groups = [
            ("visit,visits", vec![]),
            ("stack", vec![]),
            ("value", vec![]),
            ("other", vec![]),
        ];
        for (h, reason) in ordered {
            let fields = reason.split_once(": ").unwrap().1;
            let mut names = false;
            let mut value = false;
            let mut other = false;
            for field in fields.split(',') {
                match field {
                    "visit" | "visits" => names = true,
                    "value" => value = true,
                    _ => other = true,
                }
            }
            let stack = self.stacks.contains(h);
            for (group, differs) in groups
                .iter_mut()
                .zip([names && !stack, stack, value, other])
            {
                if differs {
                    group.1.push(format!("{h} ({reason})"));
                }
            }
        }
        let mut report = format!(
            "{product}: {} segments, {} failed, {} checkpoints in agreeing segments, {} distinct failing prefixes, {:.2}s wall",
            self.runs, self.failed, self.frames, self.failures.len(), elapsed.as_secs_f64()
        );
        for (name, rows) in groups {
            report += &format!("\n  {name} = {}", rows.len());
            for row in rows.iter().take(3) {
                report += &format!("\n    {row}");
            }
        }
        if self.missing_push_runs != 0 {
            let mut addresses = BTreeMap::new();
            for url in self.missing_pushes.values() {
                *addresses.entry(url).or_insert(0) += 1;
            }
            report += &format!(
                "\n  redo without a usable push in {} segments: {:?}",
                self.missing_push_runs, addresses
            );
        }
        report
    }

    pub fn redo_ledger(
        &self,
        rows: &[Value],
        subject: &str,
        ran: impl Fn(&str) -> bool,
    ) -> (BTreeSet<&str>, Vec<String>) {
        let listed: BTreeMap<_, _> = rows
            .iter()
            .filter(|row| row["subject"] == subject)
            .map(|row| {
                (
                    row["check"].as_str().unwrap(),
                    (
                        row["address"].as_str().unwrap(),
                        row["fields"].as_str().unwrap(),
                        row["stack"] == true,
                    ),
                )
            })
            .collect();
        let accepted: BTreeSet<_> = self
            .failures
            .iter()
            .filter_map(|(h, fields)| {
                let observed = (
                    self.missing_pushes.get(h)?.as_str(),
                    fields.as_str(),
                    self.stacks.contains(h),
                );
                (listed.get(h.as_str()) == Some(&observed)).then_some(h.as_str())
            })
            .collect();
        let errors = self
            .missing_pushes
            .iter()
            .filter(|(h, _)| !accepted.contains(h.as_str()))
            .map(|(h, url)| format!("{h}: redo to {url} has no matching ledger disagreement"))
            .chain(
                listed
                    .keys()
                    .filter(|&&h| ran(h) && !accepted.contains(h))
                    .map(|h| format!("{h}: listed redo disagreement changed or passed")),
            )
            .collect();
        (accepted, errors)
    }
}

#[test]
fn history_report_counts_each_kind_across_segments() {
    let mut run = Run::default();
    for (history, fields, stack) in [
        ("/x · back · forward · reload", "value", false),
        ("/y · back · forward", "visit,visits", true),
        ("/y · back", "visit,visits", false),
        ("/y · reload", "value", false),
        ("/z · reload", "count,value", false),
        ("/x · back · reload", "value", false),
    ] {
        run.include(Run {
            runs: 1,
            failed: 1,
            failures: vec![(history.into(), format!("checkpoint 1: {fields}"))],
            stacks: stack.then(|| history.to_owned()).into_iter().collect(),
            ..Default::default()
        });
    }
    let report = run.report("history", std::time::Duration::ZERO);
    assert!(report.contains("6 segments, 6 failed"));
    for tally in ["visit,visits = 1", "stack = 1", "value = 4", "other = 1"] {
        assert!(report.contains(tally), "{report}");
    }
    assert!(report.contains("/x · back · reload"));
    assert!(!report.contains("/x · back · forward · reload"));
}

#[test]
fn redo_ledger_requires_the_address_and_stack_failure() {
    let h = "/x · back · forward";
    let fields = "checkpoint 2: visit,visits";
    let rows = [json!({"subject":"routes-history","check":h,"address":"/",
        "fields":fields,"stack":true})];
    let run = Run {
        failures: vec![(h.into(), fields.into())],
        stacks: BTreeSet::from([h.into()]),
        missing_pushes: BTreeMap::from([(h.into(), "/".into())]),
        ..Default::default()
    };
    let judge = |run: &Run| {
        let (accepted, errors) = run.redo_ledger(&rows, "routes-history", |_| true);
        (accepted.len(), errors.len())
    };
    assert_eq!(judge(&run), (1, 0));
    let mut changed = run;
    changed.stacks.clear();
    assert_eq!(judge(&changed), (0, 2));
    changed.missing_pushes.clear();
    assert_eq!(judge(&changed), (0, 1));
}
/// Trace each word with the runner and compare it in `workers` hostless carriers.
pub fn run(words: Vec<Vec<Value>>, workers: usize) -> Run {
    run_at(words, workers, generate::FIXTURE, "/items/a")
}
pub fn run_at(words: Vec<Vec<Value>>, workers: usize, subject: &str, entry: &str) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    super::publish(subject, &site, true);
    let (plan, title) = routes::subject(subject);
    let chunks: Vec<Vec<Vec<Value>>> = (0..workers)
        .map(|k| words.iter().skip(k).step_by(workers).cloned().collect())
        .collect();
    let outputs: Vec<Value> = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .into_iter()
            .map(|chunk| {
                let (plan, title, site) = (plan.clone(), title.clone(), site.clone());
                scope.spawn(move || {
                    let mut child = std::process::Command::new("bun")
                        .arg("web/tests/routes-hostless.mjs")
                        .arg("--product")
                        .arg(&site)
                        .current_dir(generate::root())
                        .stdin(std::process::Stdio::piped())
                        .stdout(std::process::Stdio::piped())
                        .spawn()
                        .unwrap();
                    let mut stdin = std::io::BufWriter::new(child.stdin.take().unwrap());
                    for steps in chunk {
                        serde_json::to_writer(
                            &mut stdin,
                            &routes::trace_plan(
                                &generate::case("history", subject, entry, json!(steps), &[]),
                                plan.clone(),
                                title.clone(),
                            ),
                        )
                        .unwrap();
                        stdin.write_all(b"\n").unwrap();
                    }
                    drop(stdin);
                    let out = child.wait_with_output().unwrap();
                    assert!(out.status.success(), "hostless product carrier failed");
                    let line = out
                        .stdout
                        .lines()
                        .map(Result::unwrap)
                        .find_map(|l| l.strip_prefix("ROUTES_PRODUCT=").map(str::to_owned))
                        .expect("product summary");
                    serde_json::from_str::<Value>(&line).unwrap()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut failures: Vec<(String, String)> = outputs
        .iter()
        .flat_map(|o| {
            o["failures"].as_array().unwrap().iter().map(|f| {
                (
                    f["history"].as_str().unwrap().to_owned(),
                    f["reason"].as_str().unwrap().to_owned(),
                )
            })
        })
        .collect();
    failures.sort();
    failures.dedup();
    Run {
        runs: outputs
            .iter()
            .map(|o| o["runs"].as_u64().unwrap() as usize)
            .sum(),
        failed: outputs
            .iter()
            .map(|o| o["failed"].as_u64().unwrap() as usize)
            .sum(),
        frames: outputs
            .iter()
            .map(|o| o["frames"].as_u64().unwrap() as usize)
            .sum(),
        ms: outputs
            .iter()
            .map(|o| o["ms"].as_f64().unwrap())
            .fold(0., f64::max),
        failures,
        stacks: outputs
            .iter()
            .flat_map(|o| o["failures"].as_array().unwrap())
            .filter(|f| f["stack"] == true)
            .map(|f| f["history"].as_str().unwrap().to_owned())
            .collect(),
        missing_pushes: outputs
            .iter()
            .flat_map(|o| {
                serde_json::from_value::<Vec<(String, String)>>(o["missingPushes"].clone()).unwrap()
            })
            .collect(),
        missing_push_runs: outputs
            .iter()
            .map(|o| o["missingPushRuns"].as_u64().unwrap() as usize)
            .sum(),
    }
}
/// Compare the product's disagreements with the list's `history` rows. A disagreement is listed by its
/// shortest history; a longer history from the same entry that ends in the same steps, with the same
/// differing fields, is the same disagreement. A listed history that ran and agreed is a failure.
pub fn judge(r: &Run, words: &[Vec<Value>], rows: &[Value]) -> Vec<String> {
    let ran: BTreeSet<String> = words
        .iter()
        .flat_map(|w| (0..=w.len()).map(|n| history("/items/a", &w[..n])))
        .collect();
    let (redo, mut out) = r.redo_ledger(rows, "routes-history", |h| ran.contains(h));
    let rows: Vec<(String, String)> = rows
        .iter()
        .filter(|w| w["subject"] == "history")
        .map(|w| {
            (
                w["check"].as_str().unwrap().to_owned(),
                w["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let fields = |reason: &str| {
        reason
            .split_once(": ")
            .map_or(reason.to_owned(), |(_, f)| f.to_owned())
    };
    let steps = |h: &str| h.split(" · ").map(str::to_owned).collect::<Vec<_>>();
    let covers = |(h0, r0): &(String, String), (h, r): &(String, String)| {
        let (a, b) = (steps(h0), steps(h));
        fields(r0) == fields(r)
            && a[0] == b[0]
            && a.len() <= b.len()
            && b[b.len() - a.len() + 1..] == a[1..]
    };
    out.extend(
        r.failures
            .iter()
            .filter(|f| !redo.contains(f.0.as_str()) && !rows.iter().any(|w| covers(w, f)))
            .map(|(h, reason)| format!("{h}: {reason}: unlisted disagreement")),
    );
    for (h0, r0) in &rows {
        let earlier = r
            .failures
            .iter()
            .any(|(h, _)| h0.starts_with(&format!("{h} · ")));
        if ran.contains(h0) && !earlier && !r.failures.iter().any(|f| f.0 == *h0 && f.1 == *r0) {
            out.push(format!(
                "{h0}: listed as `{r0}` but ran {}",
                r.failures
                    .iter()
                    .find(|f| f.0 == *h0)
                    .map_or("in agreement".to_owned(), |f| format!("as `{}`", f.1))
            ));
        }
    }
    out
}
