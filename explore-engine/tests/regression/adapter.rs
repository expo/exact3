use super::*;
use exact_plan::Value;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpaired_runner_work_fails_the_checked_response() {
        for refuse in [false, true] {
            let prepared = Prepared::compile(Fixture::RetiredReply).unwrap();
            let mut subject = prepared.subject(PressMode::Posted);
            for command in Fixture::RetiredReply.setup() {
                subject.step(command);
            }
            subject
                .runner
                .as_mut()
                .unwrap()
                .act("a1", vec![Value::Bool(false)])
                .unwrap();
            if refuse {
                subject.step(Command::RefuseNext);
            }
            let response = subject.step(Command::Delay);
            assert!(!subject.mismatches.is_empty());
            assert_ne!(
                response.verdict,
                Verdict::Delayed,
                "unpaired work must affect the checked result"
            );
        }
    }
}

#[cfg(test)]
mod timer_identity_regression {
    use super::*;

    #[test]
    fn rearming_at_the_same_deadline_does_not_revive_the_old_instance() {
        let prepared = Prepared::compile(Fixture::Timer).unwrap();
        let mut subject = prepared.subject(PressMode::Posted);
        for command in Fixture::Timer.setup() {
            subject.step(command);
        }
        let old = subject.bindings[&1].clone();
        assert!(subject.settle_action(0, false));
        let runner = subject.runner.as_ref().unwrap();
        assert_eq!(runner.timer_due_ms(), Some(1.0));
        assert!(!old.1.held(runner));
    }
}

#[cfg(test)]
mod retained_timer_regression {
    use super::*;

    #[test]
    fn an_earlier_refused_timer_keeps_the_selected_firing_pending() {
        let mut prepared = Prepared::compile(Fixture::Timer).unwrap();
        let source = include_str!("../../apps/timer.contract")
            .replace("after(1, fire)", "after(2, fire)")
            .replace("  state serial = 0", "  state blocking = false\n  state serial = 0")
            .replace("  task ticking", "  task blocker when armed and blocking key=serial\n    after(2, blockedFire)\n  task ticking")
            .replace("  action configure", "  action enableBlocker\n    blocking = true\n  action blockedFire\n    divisor = 0\n  action configure");
        prepared.plan = std::sync::Arc::new(contract::compile(&source).unwrap());
        let mut subject = prepared.subject(PressMode::Posted);
        for command in Fixture::Timer.setup() {
            subject.step(command);
        }
        subject.step(Command::RefuseNext);
        subject
            .runner
            .as_mut()
            .unwrap()
            .act("enableBlocker", vec![])
            .unwrap();
        let response = subject.step(Command::Deliver {
            ticket: 1,
            completion: Completion {
                sequence: 0,
                answer: Answer::Value(1),
            },
        });
        assert_eq!(subject.runner.as_ref().unwrap().timer_due_ms(), Some(2.0));
        assert_eq!(
            response.observation.capabilities[0].status,
            Status::Pending { next: 0 }
        );
    }
}

#[test]
fn subscription_carrier_verdict_distinguishes_terminal_refusal_from_gap() {
    let prepared = Prepared::compile(Fixture::Subscription).unwrap();
    let mut runner = <Runner<Carrier> as Subject>::boot(&prepared, vec![]);
    assert!(runner.action(0, false));
    let work = RawWork::Subscription {
        ticket: 1,
        deliver: std::rc::Rc::new(runner.bind_subscription(1).unwrap()),
    };
    let completion = |sequence| Completion {
        sequence,
        answer: Answer::Value(7),
    };
    for (sequence, refuse, want) in [
        (1, false, Delivery::Gap),
        (0, false, Delivery::Reported(Verdict::Accepted)),
        (0, false, Delivery::Duplicate),
        (1, true, Delivery::Reported(Verdict::CommitRefused)),
        (1, false, Delivery::Reported(Verdict::Consumed)),
    ] {
        assert_eq!(
            runner.deliver_work(&work, completion(sequence), refuse),
            Some(want)
        );
    }
    assert!(runner.action(0, false));
    let ticket = runner.streams()[0].1;
    let cancelled = RawWork::Subscription {
        ticket,
        deliver: std::rc::Rc::new(runner.bind_subscription(ticket).unwrap()),
    };
    runner.act("cancelPrimary", vec![]).unwrap();
    assert_eq!(
        runner.deliver_work(&cancelled, completion(0), false),
        Some(Delivery::Ended)
    );
}

#[cfg(test)]
mod waited_verdict_regression {
    use super::*;
    use crate::replay_checked_on;
    use exact_explore::Law;

    struct Wrapped<const MODE: u8>(Runner<Carrier>);

    const FLIP_A2: u8 = 0;
    const ACCEPT_A1: u8 = 1;
    const DROP_REQUESTS: u8 = 2;

    impl<const MODE: u8> Subject for Wrapped<MODE> {
        fn boot(prepared: &Prepared, stored: Vec<(String, Vec<u8>)>) -> Self {
            Self(<Runner<Carrier> as Subject>::boot(prepared, stored))
        }
        fn reload(self, prepared: &Prepared) -> Self {
            Self(self.0.reload(prepared))
        }
        fn action(&mut self, action: u16, refuse: bool) -> bool {
            let real = self.0.action(action, refuse);
            match MODE {
                FLIP_A2 if action == 2 => !real,
                ACCEPT_A1 if action == 1 => true,
                _ => real,
            }
        }
        fn act(&mut self, action: &str, args: Vec<Value>) -> Result<(), String> {
            <Runner<Carrier> as Subject>::act(&mut self.0, action, args)
        }
        fn bind_work(&self, work: RawWork) -> RawWork {
            <Runner<Carrier> as Subject>::bind_work(&self.0, work)
        }
        fn deliver_work(
            &mut self,
            work: &RawWork,
            completion: Completion,
            refuse: bool,
        ) -> Option<Delivery> {
            <Runner<Carrier> as Subject>::deliver_work(&mut self.0, work, completion, refuse)
        }
        fn take_requests(&mut self) -> Vec<(u64, crate::differential::RequestDescription)> {
            let requests = <Runner<Carrier> as Subject>::take_requests(&mut self.0);
            if MODE == DROP_REQUESTS {
                vec![]
            } else {
                requests
            }
        }
        fn take_cancelled(&mut self) -> Vec<u64> {
            self.0.take_cancelled()
        }
        fn holds(&self, ticket: u64) -> bool {
            self.0.holds(ticket)
        }
        fn pending(&self) -> Vec<(String, u64)> {
            self.0.pending()
        }
        fn timer(&self) -> Option<(f64, u64)> {
            self.0.timer()
        }
        fn state(&self) -> State {
            self.0.state()
        }
        fn key(&self) -> String {
            self.0.key()
        }
        fn stored(self) -> Vec<(String, Vec<u8>)> {
            self.0.stored()
        }
        fn can_step(&self, command: &Command) -> Result<(), String> {
            self.0.can_step(command)
        }
    }

    fn schedule(app: Fixture, tail: &[Command]) -> Schedule {
        Schedule {
            scenario: app as u16,
            seed: 0,
            commands: [app.setup(), tail.to_vec()].concat(),
        }
    }

    #[test]
    fn waited_turns_project_real_subject_verdicts_and_release_mismatches() {
        let counter = Prepared::compile(Fixture::Counter).unwrap();
        let valid_noop = schedule(
            Fixture::Counter,
            &[
                Command::Call {
                    call: Call::Posted,
                    owner: 3,
                    action: 2,
                },
                Command::Call {
                    call: Call::Sync(SyncCall::Agent),
                    owner: 3,
                    action: 0,
                },
            ],
        );
        let failure = replay_checked_on::<Wrapped<FLIP_A2>>(&counter, &valid_noop)
            .unwrap()
            .expect("wrong acceptance on valid waited no-op must fail");
        assert_eq!(failure.law, Law::CommitVerdict);

        let refused_noop = schedule(
            Fixture::Counter,
            &[
                Command::RefuseNext,
                Command::Call {
                    call: Call::Posted,
                    owner: 3,
                    action: 2,
                },
                Command::Call {
                    call: Call::Sync(SyncCall::Agent),
                    owner: 3,
                    action: 0,
                },
            ],
        );
        let failure = replay_checked_on::<Wrapped<FLIP_A2>>(&counter, &refused_noop)
            .unwrap()
            .expect("wrong acceptance on refused waited no-op must fail");
        assert_eq!(failure.law, Law::CommitVerdict);

        let trapping = schedule(
            Fixture::Counter,
            &[
                Command::Call {
                    call: Call::Posted,
                    owner: 3,
                    action: 1,
                },
                Command::Call {
                    call: Call::Sync(SyncCall::Agent),
                    owner: 3,
                    action: 2,
                },
            ],
        );
        let failure = replay_checked_on::<Wrapped<ACCEPT_A1>>(&counter, &trapping)
            .unwrap()
            .expect("wrong acceptance on trapping waited action must fail");
        assert_eq!(failure.law, Law::FreshEvaluation);

        let refused_commit = Prepared::compile(Fixture::RefusedCommit).unwrap();
        let mut subject = refused_commit.subject_with::<Wrapped<DROP_REQUESTS>>(PressMode::Posted);
        for command in Fixture::RefusedCommit.setup() {
            subject.step(command);
        }
        subject.step(Command::Call {
            call: Call::Posted,
            owner: 3,
            action: 0,
        });
        let response = subject.step(Command::Call {
            call: Call::Sync(SyncCall::Agent),
            owner: 3,
            action: 2,
        });
        assert_eq!(response.waited.len(), 1);
        assert_eq!(response.waited[0].verdict, Verdict::AppRefused);
        assert_eq!(response.waited[0].records[0].verdict, Verdict::AppRefused);
        assert_eq!(response.records[0].waited[0].verdict, Verdict::AppRefused);
    }
}
