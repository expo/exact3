//! Generated programs, each run through the core and the current engine.
//!
//! Every program the census admits must publish the same scenes and turn outcomes in
//! both; a program it refuses is counted with its key. A generator whose forms the
//! census mostly refuses checks nothing, so each table asserts how many it admitted.
use super::*;

#[path = "lines.rs"]
mod lines;
#[path = "measured.rs"]
mod measured;
#[path = "style_values.rs"]
mod style_values;

pub enum Outcome {
    /// The compiler refused the source; neither engine sees it.
    Uncompiled,
    /// The census refused the plan, with its keys.
    Refused(String),
    Ran(Run),
}

/// One generated source and the number of edits sent to the node `label`.
pub fn outcome(source: &str, edits: usize) -> Outcome {
    let Ok(plan) = contract::compile(source) else {
        return Outcome::Uncompiled;
    };
    match exact_core_plan::admit(&plan) {
        Ok(a) if a.missing.is_empty() => {}
        Ok(a) => {
            let keys: Vec<_> = a.missing.keys().cloned().collect();
            return Outcome::Refused(keys.join(" "));
        }
        Err(e) => return Outcome::Refused(e),
    }
    let mut run = Run::default();
    let (mut core, mut interim) = match hosts(&plan, false) {
        Ok(pair) => pair,
        Err(e) => {
            run.difference("construct", e);
            return Outcome::Ran(run);
        }
    };
    open(&mut run, &mut core, &mut interim);
    for i in 0..edits {
        let step = format!("edit {i}");
        let found = [label(&mut core), label(&mut interim)];
        let [Some(a), Some(b)] = found else {
            run.compare(&step, "label node", found[0].is_some(), found[1].is_some());
            break;
        };
        let event = |node| Event::Text {
            node,
            text: i.to_string(),
        };
        let verdicts = (core.send(event(a)), interim.send(event(b)));
        run.compare(&step, "edit verdicts", verdicts.0, verdicts.1);
        run.checkpoint(&step, &mut core, &mut interim);
    }
    Outcome::Ran(run)
}

fn label(host: &mut Host<impl Engine + Deadlines>) -> Option<u32> {
    match host.engine.sync(Question::Find {
        test_id: "label".into(),
    }) {
        Ok(Answered::Node(Some(node))) => Some(node),
        _ => None,
    }
}

/// What a table of generated programs did, by outcome.
#[derive(Default)]
pub struct Tally {
    pub uncompiled: usize,
    pub refused: BTreeMap<String, usize>,
    pub equal: usize,
    /// Each admitted program the engines disagree on, with the first difference.
    pub differ: Vec<String>,
    pub lines: String,
}

impl Tally {
    pub fn note(&mut self, name: &str, outcome: Outcome) {
        let (class, detail) = match outcome {
            Outcome::Uncompiled => {
                self.uncompiled += 1;
                ("uncompiled", String::new())
            }
            Outcome::Refused(keys) => {
                *self.refused.entry(keys.clone()).or_default() += 1;
                ("refused", keys)
            }
            Outcome::Ran(run) => match (run.other, run.geometry) {
                (None, None) => {
                    self.equal += 1;
                    ("equal", String::new())
                }
                (Some(d), _) | (None, Some(d)) => {
                    self.differ.push(format!("{name}\t{d}"));
                    ("differ", d)
                }
            },
        };
        writeln!(self.lines, "{name}\t{class}\t{detail}").unwrap();
    }

    pub fn admitted(&self) -> usize {
        self.equal + self.differ.len()
    }

    /// Writes the per-program lines where `EXACT_CORE_GENERATED_OUTPUT` names a
    /// directory, and returns a failure for any admitted difference or an admission
    /// under `floor`.
    pub fn check(&self, table: &str, floor: usize) -> Vec<String> {
        if let Some(dir) = std::env::var_os("EXACT_CORE_GENERATED_OUTPUT") {
            std::fs::write(Path::new(&dir).join(format!("{table}.tsv")), &self.lines).unwrap();
        }
        println!(
            "{table}: {} equal, {} differ, {} uncompiled, refused {:?}",
            self.equal,
            self.differ.len(),
            self.uncompiled,
            self.refused
        );
        let mut failures: Vec<_> = self
            .differ
            .iter()
            .map(|d| format!("{table}\t{d}"))
            .collect();
        if self.admitted() < floor {
            failures.push(format!(
                "{table}: admitted {} programs, under the floor {floor}",
                self.admitted()
            ));
        }
        failures
    }
}
