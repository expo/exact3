//! One native generation owns every window and every outstanding submission.
use super::*;

impl VulkanDevice {
    pub fn recover_device(&mut self) -> Result<(), String> {
        if self.loss.is_none() {
            return Err("device is live; fix: submit the next frame".into());
        }
        let generation = self
            .generation()
            .checked_add(1)
            .ok_or("Vulkan generation exhausted; fix: open a new device")?;
        self.close_generation(Instant::now() + present::BOUND)
            .map_err(|e| {
                format!(
                    "Vulkan generation {} could not finish ({e:?}); fix: retry recover_device",
                    self.generation()
                )
            })?;
        let mut next = self.replacement()?;
        next.table.reset(generation);
        for (&id, s) in &self.surfaces {
            let surface = s
                .recovered(&next.cx, &mut next.rotate_kit, &mut next.counters)
                .map_err(|e| {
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

    /// Ends the lost generation and opens the replacement at `asked` with no surfaces attached.
    pub(crate) fn recover_unattached(&mut self, asked: u32) -> Result<Self, String> {
        self.close_generation(Instant::now() + present::BOUND)
            .map_err(|e| {
                format!(
                    "Vulkan generation {} could not finish ({e:?}); fix: retry recover",
                    self.generation()
                )
            })?;
        let mut next = self.replacement()?;
        next.table.reset(asked);
        next.replies = std::mem::take(&mut self.replies);
        Ok(next)
    }

    // Establish evidence for the entire generation before releasing any chain. A failed
    // recovery retains its window descriptions so that the same recovery can be retried.
    fn close_generation(&mut self, until: Instant) -> Result<(), vk::Result> {
        // Even a generation with no flight or touched chain can own a host call: a compile
        // thread still inside the driver, which nothing is released under.
        if !self.launch.end(until) {
            return Err(vk::Result::TIMEOUT);
        }
        self.cx.finish_idle_wait(until)?;
        let used = !self.flight.is_empty()
            || !self.retired.is_empty()
            || self.surfaces.values().any(present::Surface::touched);
        let rule = if self.cx.native_loss.get() {
            present::Release::Loss
        } else if used {
            let finish = self.cx.idle_until(until).and_then(|()| {
                self.surfaces
                    .values_mut()
                    .try_for_each(|s| s.finish(&self.cx, until))
            });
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
        let mut retired = Vec::new();
        for s in self.surfaces.values_mut() {
            retired.extend(s.release(rule));
        }
        self.emit_retired_timings(retired);
        self.rotate_kit = None;
        self.flight.clear();
        self.retired.clear();
        Ok(())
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
        self.loss = Some(reason.clone());
        // A lost device keeps no compile thread: recovery opens another. The loss waits for
        // them no longer than the bound, and closure collects one that is not back by then.
        self.launch.end(Instant::now() + present::BOUND);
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
        self.retire_all_timings();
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

impl Drop for VulkanDevice {
    fn drop(&mut self) {
        // No compile thread outlives what it can touch: closure joins each before anything
        // is released, within the one deadline, or the generation is given up whole.
        let until = Instant::now() + present::BOUND;
        let error = loop {
            match self.close_generation(until) {
                Ok(()) => return,
                Err(
                    vk::Result::ERROR_OUT_OF_HOST_MEMORY | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY,
                ) => {
                    // There is no caller to retry a destructor. Keep every owner and retry
                    // transient failures against the original deadline.
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break vk::Result::TIMEOUT;
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(1)));
                }
                Err(e) => break e,
            }
        };
        #[cfg(all(test, feature = "surface-tests"))]
        if self.cx.trace.borrow().seed == trace::Seed::ForgetSurface {
            return;
        }
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(b) = &mut self.cx.trace.borrow_mut().boundary {
            b.abandoned = true;
        }
        // Stop frame-thread pacing links first: that detaches pure core pacing state without
        // touching native Vulkan surfaces, chains, or window owners kept until process exit.
        for s in self.surfaces.values_mut() {
            s.stop_pacing();
        }
        // The context owns the instance and its loaded entry points. Retain that
        // loader mapping together with the device until process exit.
        std::mem::forget((
            self.cx.clone(),
            std::mem::take(&mut self.surfaces),
            std::mem::take(&mut self.flight),
            std::mem::take(&mut self.retired),
            std::mem::take(&mut self.objects),
            std::mem::take(&mut self.shaders),
            std::mem::take(&mut self.passes),
            std::mem::take(&mut self.belt),
            std::mem::take(&mut self.rotate_kit),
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
