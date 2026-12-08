//! One native generation owns every window and every outstanding submission.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Close {
    Recover,
    Drop,
}

impl<M: Mode> GraphicsQueue<M> {
    pub fn recover_device(&mut self) -> Result<(), String> {
        if self.loss.is_none() {
            return Err("device is live; fix: submit the next frame".into());
        }
        let generation = self
            .generation()
            .checked_add(1)
            .ok_or("Vulkan generation exhausted; fix: open a new device")?;
        self.close_generation(Instant::now() + present::BOUND, Close::Recover)
            .map_err(|e| {
                format!(
                    "Vulkan generation {} could not finish ({e:?}); fix: retry recover_device",
                    self.generation()
                )
            })?;
        let mut next = self.replacement()?;
        next.table.reset(generation);
        #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
        if M::PACED {
            next.mode.pacing().visible = self.mode.shown();
        }
        for (&id, s) in &self.surfaces {
            let surface = s.recovered(&next.cx).map_err(|e| {
                if let ffi::Error::Vulkan(r) = e {
                    next.cx.observe(r);
                }
                let reason = e.reason();
                let cause = reason.split_once("; fix: ").map_or(reason.as_str(), |(cause, _)| cause);
                format!("Vulkan recovery could not rebuild surface {id} ({cause}); fix: retry recover_device")
            })?;
            next.own_surface(SurfaceId(id), surface);
        }
        for &id in self.offscreen.keys() {
            next.table.attach(SurfaceId(id));
        }
        next.offscreen = std::mem::take(&mut self.offscreen);
        next.replies = std::mem::take(&mut self.replies);
        *self = next;
        Ok(())
    }

    // Establish evidence for the entire generation before releasing any chain. A failed
    // recovery retains its window descriptions so that the same recovery can be retried.
    pub(super) fn close_generation(
        &mut self,
        until: Instant,
        close: Close,
    ) -> Result<(), vk::Result> {
        let rule = match self.closure_evidence(until, close) {
            Ok(rule) => rule,
            Err(error) => {
                if close == Close::Recover && self.loss.is_none() && error == vk::Result::TIMEOUT {
                    // Record logical loss without releasing anything an unfinished host call owns.
                    self.record_loss(ffi::Error::from(error).reason());
                }
                return Err(error);
            }
        };
        if close == Close::Recover {
            if self.loss.is_none() && rule == present::Release::Loss {
                self.mark_lost_by(
                    ffi::Error::from(vk::Result::ERROR_DEVICE_LOST).reason(),
                    until,
                );
            }
            #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
            self.flush_all_timings();
        }
        self.release_generation(rule);
        Ok(())
    }

    fn release_generation(&mut self, rule: present::Release) {
        for s in self.surfaces.values_mut() {
            s.release(rule);
        }
        self.flight.clear();
        self.retired.clear();
        self.present_drawer = None;
    }

    fn closure_evidence(
        &mut self,
        until: Instant,
        close: Close,
    ) -> Result<present::Release, vk::Result> {
        // Even a generation with no flight or touched chain can own a host call: a compile
        // thread still inside the driver, which nothing is released under.
        self.launch.end(until)?;
        if self.cx.warming_lost() {
            self.cx.observe(vk::Result::ERROR_DEVICE_LOST);
        }
        let idle = self.cx.finish_idle_wait(until)?;
        let used = !self.flight.is_empty()
            || !self.retired.is_empty()
            || self.surfaces.values().any(present::Surface::touched);
        let rule = if self.cx.native_loss.get() {
            present::Release::Loss
        } else if used {
            let finish = (|| {
                if !idle {
                    present::left(until)?;
                    self.cx.idle_until(until)?;
                }
                // Queue idle proves rendering complete. Present fences still own their chains.
                if close == Close::Recover {
                    while !self.flight.is_empty() {
                        self.complete_front();
                    }
                }
                self.surfaces
                    .values_mut()
                    .try_for_each(|s| s.finish(&self.cx, until))
            })();
            match finish {
                Ok(()) => present::Release::Closure,
                Err(e @ vk::Result::ERROR_DEVICE_LOST) => {
                    self.cx.observe(e);
                    present::Release::Loss
                }
                Err(e) => return Err(e),
            }
        } else {
            present::Release::Evidence
        };
        Ok(rule)
    }

    pub(super) fn reply(&mut self, id: SubmissionId, body: ReplyBody) {
        self.replies.push(Reply {
            submission: id,
            generation: self.generation(),
            body,
        });
    }

    /// The one path for device loss, wherever it is met: publishes what had completed, faults
    /// the oldest submission still in flight and reports the loss. Work that may have reached
    /// the queue stays owned until teardown, and recovery is available.
    pub(super) fn lose(&mut self, reason: String) {
        if self.loss.is_some() {
            return;
        }
        if let Err(e) = self.reap() {
            self.cx.observe(e);
        }
        self.mark_lost(reason);
    }

    pub(super) fn mark_lost(&mut self, reason: String) {
        self.mark_lost_by(reason, Instant::now() + present::BOUND);
    }

    fn mark_lost_by(&mut self, reason: String, until: Instant) {
        // A lost device keeps no compile thread: recovery opens another. The loss waits for
        // them no longer than the bound, and closure collects one that is not back by then.
        let _ = self.launch.end(until);
        self.record_loss(reason);
    }

    fn record_loss(&mut self, reason: String) {
        self.loss = Some(reason.clone());
        // A queued surface fault can reach the host after inspection lost the device.
        // Keep its native results and command index, with the generation's recovery.
        for (_, _, body) in &mut self.faults {
            if let ReplyBody::Fault {
                reason: pending, ..
            } = body
                && !pending.ends_with("fix: recover and rebuild")
            {
                let causes = pending
                    .split("; ")
                    .filter(|part| !part.starts_with("fix: "))
                    .collect::<Vec<_>>()
                    .join("; ");
                *pending = format!("{causes}; {reason}");
            }
        }
        if let Some(oldest) = self
            .flight
            .front()
            .filter(|f| !self.faults.iter().any(|(_, id, _)| *id == f.id))
        {
            let id = oldest.id;
            self.reply(
                id,
                ReplyBody::Fault {
                    command_index: None,
                    reason,
                },
            );
        }
        self.publish_faults(u64::MAX);
        #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
        self.flush_all_timings();
        self.reply(
            SubmissionId(0),
            ReplyBody::DeviceLost {
                generation: self.generation(),
            },
        );
    }

    /// Turns a failure into the refusal of the command that met it, taking the loss path
    /// first when the failure is device loss.
    pub(super) fn stopped(&mut self, index: u32, error: ffi::Error) -> Refusal {
        if let ffi::Error::Vulkan(e) = &error {
            self.cx.observe(*e);
        }
        let lost = error.lost();
        let reason = error.reason();
        if lost {
            self.lose(reason.clone());
        }
        Refusal {
            command_index: index,
            reason,
        }
    }

    pub(super) fn publish_faults(&mut self, through: u64) {
        while self
            .faults
            .front()
            .is_some_and(|(serial, _, _)| *serial <= through)
        {
            let (_, id, body) = self.faults.pop_front().unwrap();
            self.reply(id, body);
        }
    }
}

/// Retries a transient failure until `until`, keeping every owner between attempts, for a
/// caller with no one to retry for it: a destructor, or the end of a window.
fn retry_transient<T>(
    until: Instant,
    mut attempt: impl FnMut() -> Result<T, vk::Result>,
) -> Result<T, vk::Result> {
    loop {
        match attempt() {
            Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY) => {
                let remaining = until.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(vk::Result::TIMEOUT);
                }
                std::thread::sleep(remaining.min(Duration::from_millis(1)));
            }
            result => return result,
        }
    }
}

impl<M: Mode> Drop for GraphicsQueue<M> {
    fn drop(&mut self) {
        // No compile thread outlives what it can touch: closure joins each before anything
        // is released, within the one deadline, or the generation is given up whole.
        #[cfg(any(target_os = "android", feature = "frame-pacing", test))]
        let until = M::PACED
            .then(|| self.mode.pacing().drop_deadline)
            .flatten()
            .unwrap_or_else(|| Instant::now() + present::BOUND);
        #[cfg(not(any(target_os = "android", feature = "frame-pacing", test)))]
        let until = Instant::now() + present::BOUND;
        let error = match retry_transient(until, || self.close_generation(until, Close::Drop)) {
            Ok(()) => {
                self.cx
                    .destroy_cached_commands::<M>(&mut self.command_pools);
                return;
            }
            Err(e) => e,
        };
        #[cfg(all(test, feature = "surface-tests"))]
        if self.cx.trace.borrow().seed == trace::Seed::ForgetSurface {
            return;
        }
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(b) = &mut self.cx.trace.borrow_mut().boundary {
            b.abandoned = true;
        }
        // The context owns the instance and its loaded entry points. Retain that
        // loader mapping together with the device until process exit.
        std::mem::forget((
            self.cx.clone(),
            self.command_pools.clone(),
            std::mem::take(&mut self.surfaces),
            std::mem::take(&mut self.flight),
            std::mem::take(&mut self.retired),
            std::mem::take(&mut self.objects),
            std::mem::take(&mut self.shaders),
            std::mem::take(&mut self.passes),
            std::mem::take(&mut self.belt),
            self.launch.abandon(),
        ));
        // Even a closed diagnostic pipe must leave the driver's owners intact.
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "Vulkan generation {} abandoned until process exit after {error:?}: device, queue, in-flight work, resource pools, chains, synchronization objects, compile threads and window owners",
            self.generation()
        );
    }
}

#[cfg(any(target_os = "android", feature = "frame-pacing", test))]
impl PacedVulkanDevice {
    /// The retiring generation's last replies. Closure's bounded evidence completes the
    /// finished work, which publishes its readbacks and the faults queued behind it; a
    /// fault whose work closure could not show finished is published after them.
    ///
    /// The closure and the device's drop share one deadline, the first given. A transient
    /// failure is retried within it. A closure that succeeds releases the generation, so
    /// the drop has nothing to wait for; one that fails leaves every owner to the drop,
    /// which gives them up once that deadline has passed.
    pub(super) fn end_presentations(&mut self, until: Instant) -> Vec<Reply> {
        let until = *self.mode.drop_deadline.get_or_insert(until);
        #[cfg(all(test, feature = "surface-tests"))]
        if self.cx.trace.borrow().seed == trace::Seed::FreshDropDeadline {
            self.mode.drop_deadline = None;
        }
        let closed = retry_transient(until, || {
            let attempt = self.closure_evidence(until, Close::Recover);
            #[cfg(all(test, feature = "surface-tests"))]
            if self.cx.trace.borrow().seed == trace::Seed::OneClosureAttempt {
                return attempt.map_err(|_| vk::Result::TIMEOUT);
            }
            attempt
        });
        self.publish_faults(u64::MAX);
        self.flush_all_timings();
        if let Ok(rule) = closed {
            #[cfg(all(test, feature = "surface-tests"))]
            if self.cx.trace.borrow().seed == trace::Seed::KeepClosedChains {
                return std::mem::take(&mut self.replies);
            }
            self.release_generation(rule);
        }
        std::mem::take(&mut self.replies)
    }

    pub(super) fn drop_by(mut self, deadline: Instant) {
        self.mode.drop_deadline = Some(deadline);
    }
}
