//! Exact publications and node-scoped controls for disputed browser observations.
use super::{attribution, observe_page, Case, Observation};
use std::collections::BTreeMap;
use std::fmt::Write;

type Witness<'a> = (usize, &'a str, usize);

struct Member<'a> {
    class: &'a str,
    controls: &'a str,
    readings: &'a str,
}

pub(super) struct Record<'a> {
    coverage: Option<[usize; 4]>,
    classes: BTreeMap<&'a str, (usize, Witness<'a>)>,
    members: BTreeMap<(&'a str, usize), Member<'a>>,
    observed: BTreeMap<&'a str, (usize, Witness<'a>)>,
    remaining: BTreeMap<(&'a str, usize), String>,
    refusals: BTreeMap<&'a str, usize>,
}

impl Member<'_> {
    fn verify(
        &self,
        errors: &[String],
        mut repaired: impl FnMut(&str, f64) -> bool,
    ) -> Result<(), String> {
        for error in errors {
            if !self.readings.split("; ").any(|r| r == error) {
                return Err(format!(
                    "new field or changed value in {}: {error}",
                    self.class
                ));
            }
        }
        for reading in self.readings.split("; ") {
            if !errors.iter().any(|e| e == reading) {
                let (field, pair) = reading.split_once(" browser ").unwrap();
                let (browser, _) = pair.split_once(" solver ").unwrap();
                if !repaired(field, browser.parse().unwrap()) {
                    return Err(format!(
                        "{field}: the recorded browser value {browser} was not confirmed"
                    ));
                }
            }
        }
        Ok(())
    }

    fn control(&self, case: &Case, browser: &mut attribution::Browser) -> Result<(), String> {
        if self.class == "unreconciled" {
            assert_eq!(self.controls, "-");
            return Ok(());
        }
        let mut control = attribution::clone_case(case);
        for target in self.controls.split_whitespace() {
            let (id, properties) = target.split_once(':').unwrap();
            let id: u32 = id.parse().unwrap();
            let node = control
                .nodes
                .iter_mut()
                .find(|n| n.id == id)
                .ok_or_else(|| format!("missing control node {id}"))?;
            let css = node
                .css
                .split(';')
                .filter(|d| {
                    !d.split_once(':')
                        .is_some_and(|(key, _)| properties.split(',').any(|p| p == key))
                })
                .collect::<Vec<_>>()
                .join(";");
            if css == node.css {
                return Err(format!("control {target} removed no declaration"));
            }
            node.css = css;
        }
        let page = if self.class == "line-clamp" {
            case
        } else {
            &control
        };
        let result = observe_page(browser, &control, page)
            .map_err(|e| format!("{} control: {e:?}", self.class))?;
        if result.differences.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "{} control still differs: {}",
                self.class,
                result.differences.join(", ")
            ))
        }
    }
}

impl<'a> Record<'a> {
    pub(super) fn read(source: &'a str) -> Self {
        let mut r = Self {
            coverage: None,
            classes: BTreeMap::new(),
            members: BTreeMap::new(),
            observed: BTreeMap::new(),
            remaining: BTreeMap::new(),
            refusals: BTreeMap::new(),
        };
        let mut class = None;
        let mut listed = BTreeMap::new();
        for line in source
            .lines()
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let fields: Vec<_> = line.split('\t').collect();
            match fields[..] {
                ["coverage", agree, all_agree, unmeasured, all_unmeasured] => {
                    let counts =
                        [agree, all_agree, unmeasured, all_unmeasured].map(|n| n.parse().unwrap());
                    assert!(r.coverage.replace(counts).is_none(), "{line}");
                }
                ["refused", reason, count] => {
                    assert!(
                        r.refusals.insert(reason, count.parse().unwrap()).is_none(),
                        "{line}"
                    );
                }
                ["class", shape, count, id, turn, boxes] => {
                    let witness = (boxes.parse().unwrap(), id, turn.parse().unwrap());
                    assert!(
                        r.classes
                            .insert(shape, (count.parse().unwrap(), witness))
                            .is_none(),
                        "{line}"
                    );
                    class = Some(shape);
                }
                [id, turn, controls, readings] => {
                    let class = class.unwrap();
                    assert_eq!(controls == "-", class == "unreconciled", "{line}");
                    let key = (id, turn.parse().unwrap());
                    assert!(
                        r.members
                            .insert(
                                key,
                                Member {
                                    class,
                                    controls,
                                    readings
                                }
                            )
                            .is_none(),
                        "{line}"
                    );
                    *listed.entry(class).or_insert(0) += 1;
                }
                _ => panic!("invalid admission record: {line}"),
            }
        }
        for (&class, (count, (_, id, turn))) in &r.classes {
            assert_eq!(
                listed.get(class),
                Some(count),
                "{class}: count the listed turns"
            );
            assert_eq!(
                r.members[&(*id, *turn)].class,
                class,
                "{class}: identify its witness"
            );
        }
        r
    }

    pub(super) fn was_clamp_partial(&self, id: &str, turn: usize) -> bool {
        self.members
            .get(&(id, turn))
            .is_some_and(|m| m.class == "line-clamp")
    }

    fn member(
        &self,
        id: &'a str,
        turn: usize,
        errors: &[String],
    ) -> Result<Option<&Member<'a>>, String> {
        let member = self.members.get(&(id, turn));
        if member.is_none() && !errors.is_empty() {
            return Err(format!("new turn: {}", errors.join(", ")));
        }
        Ok(member)
    }

    pub(super) fn compare(
        &mut self,
        id: &'a str,
        turn: usize,
        case: &Case,
        observation: &Observation,
        browser: &mut attribution::Browser,
    ) -> Result<(), String> {
        let errors = &observation.differences;
        let Some(member) = self.member(id, turn, errors)? else {
            return Ok(());
        };
        member.verify(errors, |field, expected| {
            let (id, field) = field.strip_prefix('#').unwrap().split_once(' ').unwrap();
            let id: u32 = id.parse().unwrap();
            observation
                .boxes
                .get(&id)
                .and_then(|b| attribution::measured_field(b, field).ok())
                .zip(observation.solved.field(id, field))
                .is_some_and(|((value, rule), got)| {
                    value == expected
                        && attribution::reads(value, got, rule, attribution::Side::Solver)
                })
        })?;
        if errors.is_empty() {
            return Ok(());
        }
        let class = member.class;
        member.control(case, browser)?;
        let witness = (case.nodes.len(), id, turn);
        let (count, smallest) = self.observed.entry(class).or_insert((0, witness));
        *count += 1;
        *smallest = (*smallest).min(witness);
        assert!(
            self.remaining
                .insert((id, turn), errors.join("; "))
                .is_none(),
            "{id} {turn}"
        );
        Ok(())
    }

    pub(super) fn check_coverage(
        &mut self,
        complete: [usize; 2],
        unmeasured: [usize; 2],
        refresh: bool,
        failures: &mut Vec<String>,
    ) {
        let previous = self.coverage.expect("record the admission coverage");
        let live = [complete[0], complete[1], unmeasured[0], unmeasured[1]];
        if complete[0] < previous[0] || complete[1] < previous[1] || (!refresh && live != previous)
        {
            failures.push(format!(
                "complete and unmeasured coverage: recorded {previous:?}, observed {live:?}"
            ));
        }
        self.coverage = Some(live);
    }

    pub(super) fn check_refusals(
        &self,
        counts: &BTreeMap<String, usize>,
        failures: &mut Vec<String>,
    ) {
        for (reason, count) in counts {
            let limit = self.refusals.get(reason.as_str()).copied().unwrap_or(0);
            if *count > limit {
                failures.push(format!(
                    "{reason}: {count} refusals exceed the recorded {limit}"
                ));
            }
        }
    }

    pub(super) fn updated(&self, source: &str, refusals: &BTreeMap<String, usize>) -> String {
        let mut out = String::new();
        for line in source.lines() {
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["coverage", ..] => {
                    let [agree, all_agree, unmeasured, all_unmeasured] = self.coverage.unwrap();
                    writeln!(
                        out,
                        "coverage\t{agree}\t{all_agree}\t{unmeasured}\t{all_unmeasured}"
                    )
                    .unwrap();
                }
                ["class", class, ..] => {
                    if let Some((count, (boxes, id, turn))) = self.observed.get(class) {
                        writeln!(out, "class\t{class}\t{count}\t{id}\t{turn}\t{boxes}").unwrap();
                    }
                }
                ["refused", reason, _] => {
                    if let Some(count) = refusals.get(reason) {
                        writeln!(out, "refused\t{reason}\t{count}").unwrap();
                    }
                }
                [id, t, controls, _] => {
                    if let Some(readings) = self.remaining.get(&(id, t.parse().unwrap())) {
                        writeln!(out, "{id}\t{t}\t{controls}\t{readings}").unwrap();
                    }
                }
                _ => writeln!(out, "{line}").unwrap(),
            }
        }
        out
    }

    pub(super) fn finish(&self, refresh: bool, failures: &mut Vec<String>) -> (usize, usize) {
        for (&class, &(limit, witness)) in &self.classes {
            let current = self.observed.get(class);
            let count = current.map_or(0, |v| v.0);
            if count > limit
                || count == limit && current.map(|v| v.1) != Some(witness)
                || count < limit && !refresh
            {
                failures.push(format!("{class}: recorded {limit}, smallest {witness:?}; observed {current:?}; refresh improvements"));
            }
        }
        if !refresh {
            for (key, fields) in &self.remaining {
                if self.members[key].readings != fields {
                    failures.push(format!(
                        "{} turn {}: refresh the repaired fields",
                        key.0, key.1
                    ));
                }
            }
        }
        let partial = self.observed.get("line-clamp").map_or(0, |v| v.0);
        (partial, self.remaining.len() - partial)
    }
}

#[test]
fn a_worse_value_or_a_regression_after_refresh_is_refused() {
    let source = "class\tunreconciled\t1\tsmall\t0\t1\nsmall\t0\t-\t#1 height browser 2 solver 1";
    let r = Record::read(source);
    let original = ["#1 height browser 2 solver 1".to_owned()];
    let member = r.member("small", 0, &original).unwrap().unwrap();
    assert!(member.verify(&original, |_, _| false).is_ok());
    for changed in [
        "#1 height browser 2 solver 0",
        "#1 height browser 3 solver 1",
        "#1 width browser 2 solver 1",
    ] {
        assert!(member.verify(&[changed.into()], |_, _| false).is_err());
    }
    assert!(member.verify(&[], |_, _| false).is_err());
    assert!(member
        .verify(&[], |field, b| field == "#1 height" && b == 2.)
        .is_ok());
    assert!(r.member("small", 1, &original).is_err());
    let mut failures = Vec::new();
    r.finish(false, &mut failures);
    assert_eq!(failures.len(), 1);
    let refreshed = r.updated(source, &BTreeMap::new());
    assert!(Record::read(&refreshed)
        .member("small", 0, &original)
        .is_err());
}

#[test]
fn counting_an_incomplete_reading_as_an_agreement_changes_the_census() {
    let source = "coverage\t1\t2\t1\t1";
    let mut failures = Vec::new();
    let mut record = Record::read(source);
    record.check_coverage([2, 3], [0, 0], false, &mut failures);
    assert_eq!(failures.len(), 1);
    let mut record = Record::read(source);
    failures.clear();
    record.check_coverage([2, 3], [0, 0], true, &mut failures);
    assert!(failures.is_empty());
    let updated = record.updated(source, &BTreeMap::new());
    let mut record = Record::read(&updated);
    record.check_coverage([1, 2], [1, 1], true, &mut failures);
    assert_eq!(failures.len(), 1);
}
