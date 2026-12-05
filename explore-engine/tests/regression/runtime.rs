use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_ticket_laws_refuse_a_wrong_delivery_verdict() {
        for (fixture, text) in [
            (
                Fixture::RetiredReply,
                include_str!("restored-request-ticket-alias.schedule"),
            ),
            (
                Fixture::Timer,
                include_str!("restored-timer-instance-alias.schedule"),
            ),
        ] {
            let mut prepared = Prepared::compile(fixture)
                .unwrap()
                .with_host(HostPolicy::Keep);
            let schedule = exact_model::Schedule::from_text(text).unwrap();
            assert_eq!(crate::replay_checked(&prepared, &schedule), Ok(None));
            prepared.wrong_delivery_refusal = true;
            let failure = crate::replay_checked(&prepared, &schedule)
                .unwrap()
                .expect("the retained delivery reported the wrong reason");
            assert_eq!(failure.law, exact_explore::Law::SessionIsolation);
            assert_eq!(
                failure.detail,
                "The door did not return its required refusal."
            );
            assert_eq!(failure.schedule, schedule);
        }
    }

    #[test]
    fn an_injected_flag_without_a_trap_cannot_report_refusal() {
        let mut prepared = Prepared::compile(Fixture::Overlap).unwrap();
        let source =
            include_str!("../../apps/overlap.contract").replace("reply.reject ? 0 : 1", "1");
        prepared.plan = Arc::new(contract::compile(&source).unwrap());
        let mut runner = prepared.boot(vec![]);
        runner.act("a0", vec![Value::Bool(false)]).unwrap();
        let requests = runner.take_requests();
        let delivery = deliver(
            &mut runner,
            requests[1].ticket,
            Completion {
                sequence: 0,
                answer: WireAnswer::Value(1),
            },
            true,
        );
        assert_eq!(delivery, Some(Delivery::Reported(Verdict::Accepted)));
        assert_eq!(state(&runner)[&0], 1);
    }

    #[test]
    fn a_carried_timer_keeps_its_due_time_under_a_new_scope() {
        let prepared = Prepared::compile(Fixture::Timer).unwrap();
        let mut original = prepared.boot(vec![]);
        original.act("a0", vec![Value::Bool(false)]).unwrap();
        original.advance(0.5).unwrap();
        let due = original.timer_due_ms().unwrap();
        let old = original.completion_scope();
        let carried = original.carry();
        let with_delivery = Runner::boot_with_delivery(
            prepared.plan().clone(),
            prepared.carrier(),
            Kernel::with_monospace(),
            Some(&carried),
            vec![],
            Default::default(),
            Default::default(),
            "/",
        )
        .unwrap();
        assert_eq!(due, 1.);
        for mut reloaded in [prepared.reload(&carried), with_delivery] {
            assert_eq!(reloaded.timer_due_ms(), Some(due));
            assert_eq!(
                reloaded.deliver_scoped(&old, |_| -> () { panic!("a stale arm cannot run") }),
                Err(exact_runner::runner::StaleCompletion),
            );
            assert_eq!(reloaded.now_ms(), 0.5);
            assert_eq!(reloaded.timer_due_ms(), Some(due));
            let current = reloaded.completion_scope();
            let fired = reloaded
                .deliver_scoped(&current, |r| r.advance(due))
                .unwrap()
                .unwrap();
            assert_eq!(fired.len(), 1);
            assert_eq!(state(&reloaded)[&0], 1);
            assert_eq!(reloaded.timer_due_ms(), None);
        }
    }
}
