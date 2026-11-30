//! Generated programs, each run through the core and the current engine.
//!
//! Every program the census admits must publish the same scenes and turn outcomes in
//! both; a program it refuses is counted with its key. A generator whose forms the
//! census mostly refuses checks nothing, so each table asserts how many it admitted.
use super::*;

#[path = "absolute.rs"]
mod absolute;
#[path = "buttons.rs"]
mod buttons;
#[path = "columns.rs"]
mod columns;
#[path = "differences.rs"]
mod differences;
#[path = "edits.rs"]
mod edits;
#[path = "fit.rs"]
mod fit;
#[path = "lines.rs"]
mod lines;
#[path = "matrix.rs"]
pub(super) mod matrix;
#[path = "measured.rs"]
mod measured;
#[path = "roots.rs"]
mod roots;
#[path = "shrink.rs"]
mod shrink;
#[path = "style_values.rs"]
mod style_values;
#[path = "themes.rs"]
mod themes;

pub enum Outcome {
    /// The compiler refused the source; neither engine sees it.
    Uncompiled,
    /// The census refused the plan, with its keys.
    Refused(String),
    Ran(Run),
}

/// One generated source and the number of edits sent to the node `label`.
pub fn outcome(source: &str, edits: usize) -> Outcome {
    scrolled(source, edits, &[])
}

/// As [`outcome`], then each scroll container named in `ports` moved to its end and to
/// an offset, so that both engines' scroll ranges reach the turn journal.
pub fn scrolled(source: &str, edits: usize, ports: &[&str]) -> Outcome {
    let Ok(plan) = contract::compile(source) else {
        return Outcome::Uncompiled;
    };
    compiled(plan, edits, ports)
}

/// As [`scrolled`], for a plan compiled with its files.
pub fn compiled(plan: exact_plan::Plan, edits: usize, ports: &[&str]) -> Outcome {
    compare_plan(plan, edits, ports, |_| {})
}

fn compare_plan(
    plan: Plan,
    edits: usize,
    ports: &[&str],
    read: impl FnOnce(&Host<Interim>),
) -> Outcome {
    match exact_core_link::admit(&plan) {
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
    if !run.refused && interim.scene.header.revision != 0 {
        read(&interim);
    }
    for i in 0..edits {
        let step = format!("edit {i}");
        let found = [label(&mut core), label(&mut interim)];
        let [Some(a), Some(b)] = found else {
            run.difference(
                &step,
                format!("edit requires a target in both scenes: {found:?}"),
            );
            break;
        };
        let event = |node| Event::Text {
            node,
            text: i.to_string(),
        };
        let verdicts = (core.send(event(a)), interim.send(event(b)));
        run.compare(&step, "edit verdicts", verdicts.0, verdicts.1);
        if verdicts.0 != (Verdict::Queued, Verdict::Accepted) {
            run.difference(
                &step,
                format!("expected a committed edit, got {:?}", verdicts.0),
            );
        }
        run.checkpoint(&step, &mut core, &mut interim);
    }
    for port in ports {
        let found = [find(&mut core, port), find(&mut interim, port)];
        let [Some(a), Some(b)] = found else {
            if found != [None, None] {
                run.difference(port, format!("scroll target in one scene: {found:?}"));
            }
            continue;
        };
        compare_scroll(&mut run, port, a, b, &mut core, &mut interim);
    }
    Outcome::Ran(run)
}

fn label(host: &mut Host<impl Engine + Deadlines>) -> Option<u32> {
    find(host, "label")
}

pub fn find(host: &mut Host<impl Engine + Deadlines>, test_id: &str) -> Option<u32> {
    match host.engine.sync(Question::Find {
        test_id: test_id.into(),
    }) {
        Ok(Answered::Node(Some(node))) => Some(node),
        _ => None,
    }
}

/// The column of this build's catalogue in the tables of cases equal on main: default,
/// native, fields, native with typography, images.
pub fn catalogue_column() -> usize {
    match exact_core_plan::CATALOGUE {
        "-images" => 4,
        "-fields" => 2,
        "-native" if cfg!(exact_typography) => 3,
        "-native" => 1,
        _ => 0,
    }
}

/// What a table of generated programs did, by outcome.
#[derive(Default)]
pub struct Tally {
    pub uncompiled: usize,
    pub refused: BTreeMap<String, usize>,
    pub equal: usize,
    pub unit: usize,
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
            Outcome::Ran(run) if run.refused => {
                let detail =
                    "both hosts refused a census-admitted generator input at boot".to_string();
                self.differ.push(format!("{name}\t{detail}"));
                ("differs", detail)
            }
            Outcome::Ran(run) => match (run.other.or(run.summed), run.geometry) {
                (None, None) => {
                    self.equal += 1;
                    ("equal", String::new())
                }
                (None, Some(detail)) => {
                    self.unit += 1;
                    ("unit", detail)
                }
                (Some(d), _) => {
                    self.differ.push(format!("{name}\t{d}"));
                    ("differs", d)
                }
            },
        };
        writeln!(self.lines, "{name}\t{class}\t{detail}").unwrap();
    }

    pub fn admitted(&self) -> usize {
        self.equal + self.unit + self.differ.len()
    }

    /// Writes the per-program lines where `EXACT_CORE_GENERATED_OUTPUT` names a
    /// directory, and returns a failure for each admitted difference the work list
    /// does not name, each work-list row whose count moved, each case equal on main
    /// that is now neither equal, within the unit nor a named difference, and an
    /// admission under `floor`.
    ///
    /// The current engine's frame is evidence, not the bar (the bar is the browser's
    /// recording, `browser.rs`): a case the two engines differ on stays admitted where
    /// `work-list.tsv` names its family and says whose the difference is.
    pub fn check(&self, table: &str, floor: usize) -> Vec<String> {
        if let Some(dir) = std::env::var_os("EXACT_CORE_GENERATED_OUTPUT") {
            std::fs::write(Path::new(&dir).join(format!("{table}.tsv")), &self.lines).unwrap();
        }
        println!(
            "{table}: {} equal, {} unit, {} differs, {} uncompiled, refused {:?}",
            self.equal,
            self.unit,
            self.differ.len(),
            self.uncompiled,
            self.refused
        );
        let column = catalogue_column();
        let list = include_str!("../work-list.tsv");
        let (mut failures, _) = work_list(table, &self.differ, list, column == 0);
        // Every case this table read as equal on main is admitted now, by name.
        let admitted: std::collections::BTreeSet<_> = self
            .lines
            .lines()
            .filter_map(|l| {
                l.strip_suffix("\tequal\t").or_else(|| {
                    let (case, rest) = l.split_once("\tunit\t").or(l.split_once("\tdiffers\t"))?;
                    (!rest.is_empty()).then_some(case)
                })
            })
            .collect();
        for line in include_str!("../equal-main.tsv").lines().skip(1) {
            let (row, flags) = line.rsplit_once('\t').unwrap();
            let (name, case) = row.split_once('\t').unwrap();
            if name == table && flags.as_bytes()[column] == b'1' && !admitted.contains(case) {
                failures.push(format!(
                    "{table}\t{case}\twas equal on main and is not admitted now"
                ));
            }
        }
        if self.admitted() < floor {
            failures.push(format!(
                "{table}: admitted {} programs, under the floor {floor}",
                self.admitted()
            ));
        }
        failures
    }
}

/// A difference with its numbers removed: the family a work-list row names.
pub fn family(detail: &str) -> String {
    let mut out = String::new();
    let mut chars = detail.chars().peekable();
    while let Some(c) = chars.next() {
        let signed = c == '-' && chars.peek().is_some_and(char::is_ascii_digit);
        if c.is_ascii_digit() || signed {
            while chars
                .peek()
                .is_some_and(|d| d.is_ascii_digit() || *d == '.')
            {
                chars.next();
            }
            out.push('N');
        } else {
            out.push(c);
        }
    }
    out
}

/// A failure for each difference of `table` no row of the work list names and, where
/// `counted`, for each row whose count is not the number of differences it names; with
/// the number named. A row is `table`, a prefix of the case's name (its fields parted
/// by `|`), the family of its last difference, the count on the default catalogue, a
/// class, the recording the class rests on and a note; a difference is counted by the
/// first row that names it. The class says whose the difference is: `core` where the
/// named recording of the pinned browser states the differing field for that shape and
/// gives the solvers' answer, `summed` where the frame is on the grid and within one
/// unit for each measured text, `precision` where the current engine's binary32 cannot
/// hold the frame, and `unrecorded` where no recording states the case. `browser.rs`
/// holds each class to that.
pub fn work_list(
    table: &str,
    differ: &[String],
    list: &str,
    counted: bool,
) -> (Vec<String>, usize) {
    let rows: Vec<Vec<&str>> = list
        .lines()
        .skip(1)
        .map(|l| l.split('\t').collect())
        .filter(|r: &Vec<&str>| r[0] == table)
        .collect();
    let mut found = vec![0usize; rows.len()];
    let mut failures = vec![];
    for d in differ {
        let detail = d.rsplit('\t').next().unwrap();
        let last = family(detail);
        let names = |r: &&Vec<&str>| d.starts_with(&r[1].replace('|', "\t")) && last == r[2];
        match rows.iter().position(|r| names(&r)) {
            Some(row) => {
                found[row] += 1;
                if rows[row].get(4) == Some(&"precision") {
                    failures.extend(binary32(detail).err().map(|e| format!("{table}\t{d}: {e}")));
                }
            }
            None => failures.push(format!("{table}\t{d}")),
        }
    }
    for (row, &n) in rows.iter().zip(&found) {
        if counted && row[3].parse() != Ok(n) {
            failures.push(format!(
                "{table}: the work list names {} of {:?} {:?}, and {n} differ so",
                row[3], row[1], row[2]
            ));
        }
    }
    (failures, found.iter().sum())
}

/// The check a `precision` row names: the core's coordinate is one binary32 cannot
/// hold, and the current engine's is the binary32 value nearest it.
pub fn binary32(detail: &str) -> Result<(), String> {
    let number = |label: &str| {
        let at = detail.find(label)? + label.len();
        let text: String = detail[at..]
            .chars()
            .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | 'e'))
            .collect();
        text.parse::<f64>().ok()
    };
    let (Some(core), Some(current)) = (number("core "), number("interim ")) else {
        return Err("states no core and current coordinate".into());
    };
    let nearest = f64::from(core as f32);
    if nearest == core {
        return Err(format!("binary32 holds the core's {core}"));
    }
    if current != nearest {
        return Err(format!(
            "the current engine's {current} is not binary32's {nearest}"
        ));
    }
    Ok(())
}

impl Tally {
    /// A failure for each named case whose class is not the one stated: `equal` (which
    /// a case within the unit also is, the core's frames being on the solvers' grid),
    /// `unit`, `differs` (which the work list then names), or a refusal that carries
    /// the stated key.
    pub fn expect(&self, table: &str, cases: &[(&str, &str)]) -> Vec<String> {
        let mut failures = vec![];
        for &(case, want) in cases {
            let found = self.lines.lines().find_map(|l| {
                let (class, detail) = l.strip_prefix(case)?.strip_prefix('\t')?.split_once('\t')?;
                (!class.contains('\t')).then_some((class, detail))
            });
            let met = match found {
                Some(("equal", _)) => want == "equal",
                Some(("unit", _)) => want == "unit" || want == "equal",
                Some(("differs", _)) => want == "differs",
                Some(("refused", keys)) => keys.split(' ').any(|k| k == want),
                _ => false,
            };
            if !met {
                failures.push(format!("{table}\t{case}\twants {want}, was {found:?}"));
            }
        }
        failures
    }

    /// A failure unless the table admitted exactly the count pinned for this build's
    /// catalogue (`None` where no row runs the table on that catalogue).
    pub fn pinned(&self, table: &str, counts: [Option<usize>; 5]) -> Vec<String> {
        let want = counts[catalogue_column()];
        if want.is_some_and(|n| n == self.admitted()) {
            return vec![];
        }
        vec![format!(
            "{table}: admitted {} programs, pinned at {want:?} for this catalogue",
            self.admitted()
        )]
    }
}

/// Seed: a pinned count one over what was admitted, a named case wanted equal that was
/// refused and a refusal wanted under another key each fail.
#[test]
fn a_pinned_count_or_a_named_case_that_moved_is_refused() {
    let mut tally = Tally::default();
    tally.note("a\tb", Outcome::Refused("layout.depth".into()));
    tally.equal += 1;
    writeln!(tally.lines, "c\tequal\t").unwrap();
    assert!(tally
        .expect("t", &[("a\tb", "layout.depth"), ("c", "equal")])
        .is_empty());
    assert_eq!(tally.expect("t", &[("a\tb", "equal")]).len(), 1);
    assert_eq!(
        tally.expect("t", &[("a\tb", "layout.overflow-axis")]).len(),
        1
    );
    assert_eq!(tally.expect("t", &[("missing", "equal")]).len(), 1);
    assert!(tally.pinned("t", [Some(1); 5]).is_empty());
    assert_eq!(tally.pinned("t", [Some(2); 5]).len(), 1);
}

/// Seeds: a case equal on main and refused now is a failure by name, and one that is
/// within the unit now is not; a difference no work-list row names, and a row whose
/// count moved, each fail.
#[test]
fn a_case_no_longer_admitted_or_a_difference_off_the_work_list_is_refused() {
    let column = catalogue_column();
    let (case, table) = include_str!("../equal-main.tsv")
        .lines()
        .skip(1)
        .find_map(|line| {
            let (row, flags) = line.rsplit_once('\t')?;
            let (table, case) = row.split_once('\t')?;
            (flags.as_bytes()[column] == b'1').then_some((case, table))
        })
        .unwrap();
    let was_equal = |failures: Vec<String>| {
        let name = format!("{table}\t{case}\twas equal on main");
        failures.iter().any(|f| f.starts_with(&name))
    };
    let mut tally = Tally::default();
    tally.note(case, Outcome::Refused("layout.seeded".into()));
    assert!(was_equal(tally.check(table, 0)));
    let mut tally = Tally::default();
    tally.unit += 1;
    writeln!(tally.lines, "{case}\tunit\tseeded").unwrap();
    assert!(!was_equal(tally.check(table, 0)));

    let list = "table\tcase\tfamily\tcount\tclass\tevidence\tnote\nt\tScroll\twidth: core N, interim N\t2\tunrecorded\t-\tnote\n";
    let differ = |detail: &str| vec![format!("Scroll\ta\topen\t{detail}"); 2];
    let named = differ("width: core 1.5, interim -2");
    assert_eq!(work_list("t", &named, list, true), (vec![], 2));
    assert_eq!(work_list("t", &named[..1], list, true).0.len(), 1);
    assert!(work_list("t", &named[..1], list, false).0.is_empty());
    assert_eq!(
        work_list("t", &differ("height: core 1, interim 2"), list, false)
            .0
            .len(),
        2
    );
    assert_eq!(work_list("u", &named, list, false).0.len(), 2);
}

#[test]
#[ignore = "prints the outcome of the source in EXACT_FIT_PROBE"]
fn outcome_probe() {
    let source = std::env::var("EXACT_FIT_PROBE").unwrap().replace('|', "\n");
    let mut tally = Tally::default();
    tally.note("probe", outcome(&source, 2));
    print!("{}", tally.lines);
}
