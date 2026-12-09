//! Queue submission, completion polling, and bounded queue-idle waits.
use super::*;

impl Context {
    pub fn end(&self, encoder: &Encoder) -> Result<()> {
        #[cfg(test)]
        self.inject(Point::End)?;
        native!(self, EndBuffer);
        // SAFETY: The encoder is recording outside rendering on this device.
        unsafe { self.raw.end_command_buffer(encoder.cmd) }
    }

    /// Submits the ended encoder. `ERROR_DEVICE_LOST` leaves its work possibly queued; any
    /// other error leaves it unsubmitted.
    pub fn submit(
        &self,
        encoder: &Encoder,
        serial: u64,
        batch: &crate::present::Presentation,
    ) -> std::result::Result<(), SubmitError> {
        let command = [encoder.cmd];
        let slot = self.fences[fence_slot(serial)];
        let count = batch.pictures.len();
        let mut s_waits = [vk::Semaphore::null(); 2];
        let mut s_sigs = [vk::Semaphore::null(); 3];
        let s_stages = [vk::PipelineStageFlags::TRANSFER; 2];
        let s_wvals = [0u64; 2];
        let mut s_svals = [0u64; 3];
        let (mut h_waits, mut h_stages, mut h_sigs, mut h_wvals, mut h_svals) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let has_tl = self.semaphore != vk::Semaphore::null();
        let (waits, stages, signals, wait_values, values) = if count <= 2 {
            for (i, p) in batch.pictures.values().enumerate() {
                s_waits[i] = p.wait;
                s_sigs[i] = p.signal;
            }
            let n = if has_tl {
                s_sigs[count] = self.semaphore;
                s_svals[count] = serial;
                count + 1
            } else {
                count
            };
            (
                &s_waits[..count],
                &s_stages[..count],
                &s_sigs[..n],
                &s_wvals[..count],
                &s_svals[..n],
            )
        } else {
            h_waits.extend(batch.pictures.values().map(|p| p.wait));
            h_stages.resize(count, vk::PipelineStageFlags::TRANSFER);
            h_sigs.extend(batch.pictures.values().map(|p| p.signal));
            h_wvals.resize(count, 0);
            h_svals.resize(count, 0);
            if has_tl {
                h_sigs.push(self.semaphore);
                h_svals.push(serial);
            }
            (
                h_waits.as_slice(),
                h_stages.as_slice(),
                h_sigs.as_slice(),
                h_wvals.as_slice(),
                h_svals.as_slice(),
            )
        };
        // SAFETY: The encoder belongs to this queue. Every wait has an acquisition and every
        // binary signal belongs to its acquired image. Only a retired fence slot is reset.
        unsafe {
            let info = vk::SubmitInfo::default()
                .command_buffers(&command)
                .wait_semaphores(waits)
                .wait_dst_stage_mask(stages)
                .signal_semaphores(signals);
            if !has_tl {
                self.inject(Point::ResetFence)
                    .map_err(SubmitError::Before)?;
                {
                    native!(self, ResetFences);
                    self.raw
                        .reset_fences(&[slot])
                        .map_err(SubmitError::Before)?;
                }
                self.inject(Point::Submit).map_err(SubmitError::Queue)?;
                native!(self, Submit);
                self.raw.queue_submit(self.queue, &[info], slot)
            } else {
                let mut timeline = vk::TimelineSemaphoreSubmitInfo::default()
                    .wait_semaphore_values(wait_values)
                    .signal_semaphore_values(values);
                self.inject(Point::Submit).map_err(SubmitError::Queue)?;
                native!(self, Submit);
                self.raw.queue_submit(
                    self.queue,
                    &[info.push_next(&mut timeline)],
                    vk::Fence::null(),
                )
            }
        }
        .map_err(SubmitError::Queue)?;
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(b) = self.trace.borrow_mut().boundary.as_mut() {
            let sigs = signals
                .iter()
                .copied()
                .filter(|s| *s != self.semaphore)
                .collect();
            b.events.push(crate::surface_boundary::Event::Submit(
                serial,
                waits.to_vec(),
                sigs,
            ));
        }
        #[cfg(all(test, feature = "surface-tests"))]
        if let Some(w) = &self.wsi {
            w.submitted.set(serial);
        }
        Ok(())
    }

    pub fn completed(&self, serial: u64) -> Result<bool> {
        self.inject(Point::Completed)?;
        #[cfg(any(test, feature = "surface-tests"))]
        if self.trace.borrow_mut().pending(serial, None) {
            return Ok(false);
        }
        // A successful wait establishes host visibility before the readback is copied.
        native!(self, Status);
        match self.wait_completion(serial, 0) {
            Ok(()) => Ok(true),
            Err(vk::Result::TIMEOUT) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn wait(&self, serial: u64) -> Result<()> {
        let timeout = crate::present::BOUND.as_nanos() as u64;
        self.inject(Point::Wait)?;
        #[cfg(test)]
        if self.trace.borrow_mut().pending(serial, Some(timeout)) {
            crate::trace::injected();
            return Err(vk::Result::TIMEOUT);
        }
        native!(self, Wait);
        self.wait_completion(serial, timeout)
    }

    fn wait_completion(&self, serial: u64, timeout: u64) -> Result<()> {
        // SAFETY: The serial is in flight on the queue, and completion is awaited on its own object.
        unsafe {
            if self.semaphore == vk::Semaphore::null() {
                self.raw
                    .wait_for_fences(&[self.fences[fence_slot(serial)]], true, timeout)
            } else {
                self.wait_timeline(serial, timeout)
            }
        }
    }

    fn wait_timeline(&self, serial: u64, timeout: u64) -> Result<()> {
        let info = vk::SemaphoreWaitInfo::default()
            .semaphores(std::slice::from_ref(&self.semaphore))
            .values(std::slice::from_ref(&serial));
        // SAFETY: The device's selected timeline signals this serial from its queue.
        unsafe {
            if let Some(ext) = &self.extensions.timeline {
                ext.wait_semaphores(&info, timeout)
            } else {
                self.raw.wait_semaphores(&info, timeout)
            }
        }
    }

    #[cfg(all(test, feature = "surface-tests"))]
    pub fn idle(&self) -> Result<()> {
        self.idle_until(std::time::Instant::now() + crate::present::BOUND)
    }

    pub fn idle_until(&self, until: std::time::Instant) -> Result<()> {
        let dealt = self.inject(Point::Idle);
        #[cfg(all(test, feature = "surface-tests"))]
        if dealt == Err(vk::Result::TIMEOUT)
            && self.boundary(|b| b.idle_return.is_some()) == Some(true)
        {
            // Start the real worker and withhold its return across this virtual deadline.
            return self.wait_queue(std::time::Instant::now());
        }
        dealt?;
        self.wait_queue(until)?;
        #[cfg(all(test, feature = "surface-tests"))]
        self.note_queue_idle();
        Ok(())
    }

    #[cfg(test)]
    pub fn queue_idle(&self) -> Result<()> {
        self.wait_queue(std::time::Instant::now() + crate::present::BOUND)
    }

    // A later device loss permits destruction only once the outstanding host call returns.
    pub fn finish_idle_wait(&self, until: std::time::Instant) -> Result<bool> {
        if self.idle_wait.borrow().is_some() {
            match self.wait_queue(until) {
                Ok(()) => {
                    #[cfg(all(test, feature = "surface-tests"))]
                    self.note_queue_idle();
                    Ok(true)
                }
                Err(e @ vk::Result::ERROR_DEVICE_LOST) => {
                    self.observe(e);
                    Ok(false)
                }
                Err(e) => Err(e),
            }
        } else {
            Ok(false)
        }
    }

    // Vulkan has no timeout on queue_wait_idle. A missed host deadline leaves the same
    // wait in flight. Only closure can use the queue again, by collecting that result.
    pub(super) fn wait_queue(&self, until: std::time::Instant) -> Result<()> {
        use std::sync::mpsc;
        let mut pending = self.idle_wait.borrow_mut();
        if pending.is_none() {
            let (send, receive) = mpsc::channel();
            let device = self.raw.clone();
            let loader = self.instance._entry.clone();
            let queue = self.queue;
            #[cfg(all(test, feature = "surface-tests"))]
            let late = self.boundary(|b| b.idle_return.take()).flatten();
            std::thread::Builder::new()
                .spawn(move || {
                    let _loader = loader;
                    // SAFETY: The session grants this wait exclusive queue access. A timed-out
                    // generation retains the device and its instance until the wait returns.
                    let result = unsafe { device.queue_wait_idle(queue) };
                    #[cfg(all(test, feature = "surface-tests"))]
                    if let Some((reached, release)) = late {
                        let _ = reached.send(());
                        let _ = release.recv();
                    }
                    let _ = send.send(result);
                })
                .map_err(|_| vk::Result::ERROR_OUT_OF_HOST_MEMORY)?;
            *pending = Some(receive);
        }
        match pending
            .as_ref()
            .unwrap()
            .recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
        {
            Ok(result) => {
                pending.take();
                result
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(vk::Result::TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(vk::Result::ERROR_UNKNOWN),
        }
    }
}

/// The fence of a serial, from the full 64-bit serial on every target.
pub(crate) fn fence_slot(serial: u64) -> usize {
    #[cfg(test)]
    if crate::model::truncated_fence_serials() {
        return serial as u32 as usize % 3;
    }
    (serial % 3) as usize
}
