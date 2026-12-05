//! Entries for an engine built over the interim in its own crate, such as the origin
//! collection's (`engine/interim/origin`). Each is generic, so a host that names no such
//! engine compiles none of them.
use super::*;

impl<S: Answering> Interim<S> {
    /// The runner, once the app is open, for the selected engine's own state.
    #[doc(hidden)]
    pub fn selected_runner(&mut self) -> Option<&mut Runner<S>> {
        self.runner.as_mut()
    }

    /// The runner, once the app is open, for a check of the selected engine.
    #[doc(hidden)]
    pub fn selected_runner_ref(&self) -> Option<&Runner<S>> {
        self.runner.as_ref()
    }

    /// Whether the latest recorded turn wrote a slot, for the selected engine's retry rule.
    #[doc(hidden)]
    pub fn selected_wrote(&self) -> bool {
        self.last_record()
            .is_some_and(|turn| !turn.writes.is_empty())
    }

    /// Run `act` as one recorded turn caused by delivering `ticket`, after the selected
    /// door admitted it. A refused commit is recorded with its cause.
    #[doc(hidden)]
    pub fn selected_delivery<F>(&mut self, ticket: Ticket, act: F) -> Verdict
    where
        F: FnOnce(&mut Runner<S>) -> Result<exact_kernel::CommitReceipt, RunnerError>,
    {
        self.turn(Cause::Deliver(ticket), |me| {
            let Some(runner) = me.runner.as_mut() else {
                return Verdict::Ended;
            };
            match act(runner) {
                Ok(_) => Verdict::Accepted,
                Err(error) => {
                    me.at.refusal = Some(format!("{error:?}"));
                    Verdict::CommitRefused
                }
            }
        })
    }

    /// Every claim the instance tree makes of a node it owns, in the tree's order and none
    /// left out: the node's number, the plan site that made it and the rows it is in,
    /// outermost first, each as its key and which repeat of that key the row is in its
    /// list (0 for the first), for a comparison that holds two engines' nodes to one
    /// place. A node the tree shows twice is stated twice.
    #[doc(hidden)]
    pub fn selected_places(&self) -> Vec<(Node, u32, Vec<(Value, u32)>)> {
        let mut places = Vec::new();
        if let Some(runner) = &self.runner {
            runner.rows_all(|view, site, rows| places.push((view, site.0, rows.to_vec())));
        }
        places
    }

    /// Each row holder and spacer owned by a windowed collection, as the runner itself
    /// holds them: `(child, list, Ok((key, repeat)))` for a holder and
    /// `(child, list, Err(ordinal))` (1-based) for a gap. Generic, so no product links it.
    #[doc(hidden)]
    pub fn selected_windowed_children(&self) -> Vec<(Node, Node, Result<(Value, u32), usize>)> {
        let mut children = Vec::new();
        if let Some(runner) = &self.runner {
            runner.windowed_children_all(|child, list, kind| {
                let kind = kind.map(|(k, dup)| (k.clone(), dup));
                children.push((child, list, kind));
            });
        }
        children
    }
}
