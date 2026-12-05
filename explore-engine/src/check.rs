use crate::{Boundary, CannotTake, Harness, Prepared, Subject};
use exact_model::{PressMode, Schedule};

#[derive(Debug, Default)]
pub struct Comparison {
    pub differences: Vec<Difference>,
    pub runner_cannot_take: Option<CannotTake>,
    pub engine_cannot_take: Option<CannotTake>,
    pub not_driven: Vec<(usize, &'static str)>,
    pub compared: usize,
    pub blocked_steps: usize,
}

#[derive(Debug)]
pub struct Difference {
    pub kind: String,
    pub step: usize,
    pub detail: String,
}

impl Harness {
    pub fn compare(&self, runner: &Prepared, schedule: &Schedule) -> Comparison {
        self.compare_on(runner, schedule, self.subject(PressMode::Posted))
    }

    pub(crate) fn compare_on<E: Boundary>(
        &self,
        runner: &Prepared,
        schedule: &Schedule,
        mut engine: Subject<'_, E>,
    ) -> Comparison {
        let mut report = Comparison::default();
        let reference = Harness::new(runner).expect("build reference harness");
        let mut subject = reference.subject(PressMode::Posted);
        for (step, command) in schedule.commands.iter().enumerate() {
            let expected = advance(&mut report.runner_cannot_take, || {
                subject.try_step(command.clone())
            });
            let observed = advance(&mut report.engine_cannot_take, || {
                engine.try_step(command.clone())
            });
            let (Some(expected), Some(observed)) = (expected, observed) else {
                report.blocked_steps += 1;
                continue;
            };
            if let Some(reason) = engine.not_driven() {
                report.not_driven.push((step, reason));
            } else {
                report.compared += 1;
                let differences = &mut report.differences;
                let mut add = |kind: &str, detail: String| {
                    differences.push(Difference {
                        kind: kind.into(),
                        step,
                        detail,
                    });
                };
                if observed.verdict != expected.verdict {
                    add(
                        &format!("verdict/{:?}/{:?}", expected.verdict, observed.verdict),
                        format!(
                            "reference {:?}, engine {:?}",
                            expected.verdict, observed.verdict
                        ),
                    );
                }
                if let (Some(ref_host), Some(host)) = (&subject.host, &engine.host) {
                    let expect = &ref_host.effects;
                    let actual = &host.effects;
                    for (kind, detail) in [
                        unequal("calls", &expect.calls, &actual.calls),
                        unequal("writes", &expect.writes, &actual.writes),
                        unequal("deadlines", &expect.deadline, &actual.deadline),
                        unequal("content", &ref_host.content, &host.content),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        add(kind, detail);
                    }
                }
            }
        }
        report
    }
}

fn advance<T>(
    blocked: &mut Option<CannotTake>,
    step: impl FnOnce() -> Result<T, CannotTake>,
) -> Option<T> {
    if blocked.is_some() {
        return None;
    }
    step().map_err(|reason| *blocked = Some(reason)).ok()
}

fn unequal<T: std::fmt::Debug + PartialEq>(
    kind: &'static str,
    expected: &T,
    actual: &T,
) -> Option<(&'static str, String)> {
    (expected != actual).then(|| (kind, format!("reference {expected:?}, engine {actual:?}")))
}
