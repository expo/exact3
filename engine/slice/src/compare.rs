use super::*;
use exact_scene::{each_side, Side, Tables, Visit};

/// Both acceptance reports and the first differing row at every differing step.
pub struct Comparison {
    pub left: Report,
    pub right: Report,
    pub differences: Vec<String>,
}
#[derive(Default)]
struct Seen {
    calls: Vec<String>,
    rows: BTreeMap<String, String>,
}
struct Recorded<'a, E: Engine> {
    engine: &'a mut E,
    calls: Vec<String>,
    labels: BTreeMap<Ticket, usize>,
}
impl<E: Engine> Recorded<'_, E> {
    fn note<T: std::fmt::Debug>(&mut self, name: &str, result: T) -> T {
        self.calls.push(format!("{name}: {result:?}"));
        result
    }
}
impl<E: Engine> Engine for Recorded<'_, E> {
    type Capability = E::Capability;
    fn info(c: &Self::Capability) -> CapabilityInfo {
        E::info(c)
    }
    fn completions_held(&self) -> bool {
        self.engine.completions_held()
    }
    fn post(&mut self, event: Event) -> Verdict {
        let v = self.engine.post(event);
        self.note("post", v)
    }
    fn run(&mut self) -> Verdict {
        let v = self.engine.run();
        self.note("run", v)
    }
    fn sync(&mut self, q: Question) -> Result<Answered, Verdict> {
        let name = format!("question {q:?}");
        let v = self.engine.sync(q);
        self.note(&name, v)
    }
    fn deliver(&mut self, c: &Self::Capability, reply: Reply) -> Verdict {
        let v = self.engine.deliver(c, reply);
        self.note("deliver", v)
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        let work = self.engine.take_work();
        for w in &work {
            let n = self.labels.len();
            self.labels.insert(E::info(&w.capability).ticket, n);
            self.calls.push(format!(
                "work {n}: {:?}",
                (&w.target, &w.method, &w.url, &w.headers, &w.body, w.forced)
            ));
        }
        work
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        let v = self.engine.take_cancelled();
        let labels: Vec<_> = v.iter().map(|t| self.labels.get(t)).collect();
        self.calls.push(format!("cancelled: {labels:?}"));
        v
    }
    fn resize(&mut self, v: Viewport) -> Verdict {
        let v = self.engine.resize(v);
        self.note("resize", v)
    }
    fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        let v = self.engine.acknowledge(a);
        self.note("acknowledge", v)
    }
    fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        let v = self.engine.refuse(a);
        self.note("refuse", v)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        let v = self.engine.take_revision();
        let _ = self.note(
            "revision whole",
            v.as_ref().map(|r| r.as_ref().map(|r| r.header.whole)),
        );
        v
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let v = self.engine.open(url);
        let _ = self.note("open", v.as_ref().map_err(|_| "Refused"));
        v
    }
    fn url(&self) -> String {
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }
    fn next_turn_index(&self) -> u64 {
        self.engine.next_turn_index()
    }
}
struct Rows<'a>(&'a Tables, BTreeMap<String, String>);
impl Visit for Rows<'_> {
    fn side<R: Side>(&mut self) {
        for (key, row) in R::of(&self.0.sides) {
            self.1
                .insert(format!("{:?} row {key}", R::TABLE), format!("{row:?}"));
        }
    }
}
fn recorded<E: Engine>(
    engine: &mut E,
    app: &Path,
    implementation: &str,
) -> Checked<(Report, Vec<Seen>)> {
    let mut e = Recorded {
        engine,
        calls: vec![],
        labels: BTreeMap::new(),
    };
    let mut steps = vec![];
    let report = run_steps(
        &mut e,
        app,
        true,
        (Construction::Delivered, implementation),
        |e, snapshot| {
            let tables = snapshot.tables();
            let mut rows = Rows(&tables, BTreeMap::new());
            each_side(&mut rows);
            rows.1.insert("roots".into(), format!("{:?}", tables.roots));
            for item in &tables.items {
                rows.1
                    .insert(format!("Node row {}", item.node.node), format!("{item:?}"));
            }
            e.calls.push(format!("url: {}", e.url()));
            steps.push(Seen {
                calls: std::mem::take(&mut e.calls),
                rows: rows.1,
            });
        },
    )?;
    Ok((report, steps))
}
/// Drive the same steps on both engines and compare every call and applied scene table.
pub fn run_both<L: Engine, R: Engine>(
    left: &mut L,
    right: &mut R,
    app: &Path,
) -> Checked<Comparison> {
    let (left, a) = recorded(left, app, "interim")?;
    let (right, b) = recorded(right, app, "shell")?;
    let differences = a
        .iter()
        .zip(&b)
        .zip(&left.0)
        .filter_map(|((a, b), step)| {
            let call = a
                .calls
                .iter()
                .zip(&b.calls)
                .enumerate()
                .find(|(_, (a, b))| a != b)
                .map(|(i, (a, b))| format!("call {i}: {a} != {b}"))
                .or_else(|| {
                    (a.calls.len() != b.calls.len())
                        .then(|| format!("calls: {} != {}", a.calls.len(), b.calls.len()))
                });
            let row = a
                .rows
                .keys()
                .chain(b.rows.keys())
                .find(|k| a.rows.get(*k) != b.rows.get(*k))
                .map(|k| format!("{k}: {:?} != {:?}", a.rows.get(k), b.rows.get(k)));
            call.or(row).map(|why| format!("{}: {why}", step.name))
        })
        .collect();
    Ok(Comparison {
        left,
        right,
        differences,
    })
}
