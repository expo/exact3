use super::*;
pub(crate) struct Staged {
    submission: SubmissionId,
    frame: Frame,
    changes: ResourceChanges,
    scopes: Vec<(u32, ErrorFuture)>,
    refusal: Option<Refusal>,
}
fn resolve(scopes: &mut Vec<(u32, ErrorFuture)>, refusal: &mut Option<Refusal>) -> bool {
    let mut cx = Context::from_waker(Waker::noop());
    scopes.retain_mut(|(index, future)| match future.as_mut().poll(&mut cx) {
        Poll::Pending => true,
        Poll::Ready(error) => {
            if let Some(e) = error
                && refusal.as_ref().is_none_or(|r| *index < r.command_index)
            {
                *refusal = Some(Refusal {
                    command_index: *index,
                    reason: format!("wgpu validation: {e}; fix: repair this command's descriptor"),
                });
            }
            false
        }
    });
    scopes.is_empty()
}
impl WgpuDevice {
    pub(crate) fn check_limits(&self, frame: &Frame, limits: &wgpu::Limits) -> Result<(), Refusal> {
        let mut textures = BTreeMap::new();
        for (index, c) in frame.commands.iter().enumerate() {
            let fits = match c {
                Command::CreateBuffer(_, d) => d.size <= limits.max_buffer_size,
                Command::CreateTexture(h, d) | Command::CreateMipTexture(h, d, _) => {
                    textures.insert(h.index, d);
                    let limit = limits.max_texture_array_layers;
                    if d.layers > limit {
                        return Err(Refusal {
                            command_index: index as u32,
                            reason: format!(
                                "texture array layers exceed the device's {limit}; fix: ask for at most {limit} layers"
                            ),
                        });
                    }
                    #[cfg(test)]
                    if self.limit_create_by_readback
                        && (u64::from(d.size.width) * u64::from(d.format.bytes_per_pixel()))
                            .div_ceil(256)
                            * 256
                            * u64::from(d.size.height)
                            > limits.max_buffer_size
                    {
                        return Err(Refusal {
                            command_index: index as u32,
                            reason: "seeded readback limit on creation; fix: check readback only"
                                .into(),
                        });
                    }
                    d.size.width <= limits.max_texture_dimension_2d
                        && d.size.height <= limits.max_texture_dimension_2d
                }
                Command::ReadTexture { texture, .. } => {
                    let d = textures
                        .get(&texture.index)
                        .copied()
                        .or_else(|| self.resources.textures.get(&texture.index).map(|(_, d)| d))
                        .expect("validated texture");
                    (u64::from(d.size.width) * u64::from(d.format.bytes_per_pixel()))
                        .div_ceil(256)
                        .checked_mul(256)
                        .and_then(|pitch| pitch.checked_mul(u64::from(d.size.height)))
                        .is_some_and(|bytes| bytes <= limits.max_buffer_size)
                }
                #[cfg(target_arch = "wasm32")]
                Command::Present {
                    target:
                        PresentTarget::Surface {
                            surface,
                            texture: h,
                        },
                } => {
                    let d = textures
                        .get(&h.index)
                        .copied()
                        .or_else(|| self.resources.textures.get(&h.index).map(|(_, d)| d))
                        .expect("validated texture");
                    self.surfaces
                        .get(surface)
                        .is_some_and(|(_, size)| *size == d.size)
                        && d.format == Format::Rgba8Unorm
                        && d.usage.contains(TextureUsage::COPY_SRC)
                }
                _ => true,
            };
            if !fits {
                let reason = if cfg!(target_arch = "wasm32") {
                    "resource exceeds device limit or canvas copy contract; fix: reduce dimensions or use canvas-sized RGBA8 COPY_SRC"
                } else {
                    "resource exceeds device limit; fix: reduce dimensions or readback buffer size"
                };
                return Err(Refusal {
                    command_index: index as u32,
                    reason: reason.into(),
                });
            }
        }
        Ok(())
    }
    pub(crate) fn start(&mut self, submission: SubmissionId, frame: &Frame) {
        self.current = submission;
        if self.lost {
            self.reply(ReplyBody::Refused(Refusal {
                command_index: 0,
                reason: "device lost; fix: recover and rebuild resources".into(),
            }));
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let checked = match self.shader_sources.as_ref() {
            Some(sources) => {
                validate_native(frame, &self.table, |command, _| {
                    if let Command::CreateBakedShaderModule(_, key, _) = command
                        && !sources.contains_key(key)
                    {
                        return Err("unknown baked shader key; fix: register_shaders before creating module".into());
                    }
                    Ok(())
                })
            }
            None => validate(frame, &self.table),
        };
        #[cfg(target_arch = "wasm32")]
        let checked = validate(frame, &self.table);
        let changes = match checked.and_then(|changes| {
            self.check_limits(frame, &self.raw.limits())
                .map(|()| changes)
        }) {
            Ok(changes) => changes,
            Err(e) => {
                self.reply(ReplyBody::Refused(e));
                return;
            }
        };
        let mut scopes = vec![];
        for (index, command) in frame.commands.iter().enumerate() {
            if create_key(command).is_some() {
                let oom = self.raw.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                let internal = self.raw.push_error_scope(wgpu::ErrorFilter::Internal);
                let validation = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
                self.command(frame, index);
                for scope in [validation, internal, oom] {
                    scopes.push((index as u32, Box::pin(scope.pop()) as ErrorFuture));
                }
            }
        }
        let mut refusal = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Native error scopes resolve before submit returns; browser promises require a turn.
            for (_, future) in &mut scopes {
                wait_native(future);
            }
        }
        let ready = resolve(&mut scopes, &mut refusal);
        #[cfg(test)]
        let ready = ready && !self.defer_scopes;
        if ready {
            self.finish(frame, changes, refusal);
        } else {
            self.staged = Some(Staged {
                submission,
                frame: frame.clone(),
                changes,
                scopes,
                refusal,
            });
        }
    }
    fn finish(&mut self, frame: &Frame, changes: ResourceChanges, refusal: Option<Refusal>) {
        if let Some(refusal) = refusal {
            #[cfg(test)]
            if self.leak_refused {
                self.table.commit(changes);
                self.reply(ReplyBody::Refused(refusal));
                return;
            }
            for command in &frame.commands {
                if let Some((kind, index)) = create_key(command) {
                    self.resources.remove(kind, index);
                }
            }
            self.reply(ReplyBody::Refused(refusal));
            return;
        }
        for command in &frame.commands {
            if let Command::CreateRenderPipeline(h, _) = command {
                self.reply(ReplyBody::PipelineReady(*h));
            }
        }
        let mut i = 0;
        while i < frame.commands.len() {
            if create_key(&frame.commands[i]).is_some() {
                i += 1;
                continue;
            }
            let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
            let start = i;
            if let Command::BeginRenderPass(pass) = &frame.commands[i] {
                let end = i
                    + 1
                    + frame.commands[i + 1..]
                        .iter()
                        .position(|c| matches!(c, Command::EndRenderPass))
                        .expect("validated pass end");
                self.render(pass, &frame.commands[i + 1..end]);
                i = end;
            } else if matches!(frame.commands[i], Command::WriteBuffer { .. }) {
                let mut end = i;
                while let Some(c) = frame.commands.get(end) {
                    if let Command::WriteBuffer {
                        buffer,
                        offset,
                        bytes,
                    } = c
                    {
                        let data = arena(frame, *bytes).expect("validated range");
                        let dst = &self.resources.buffers[&buffer.index];
                        self.uploads
                            .write(&self.queue, buffer.index, dst, *offset, data);
                        #[cfg(debug_assertions)]
                        if self.uploads.stats.unpacked {
                            self.uploads
                                .flush(&self.raw, &self.queue, &self.resources.buffers);
                        }
                    } else if create_key(c).is_none() {
                        break;
                    }
                    end += 1;
                }
                self.uploads
                    .flush(&self.raw, &self.queue, &self.resources.buffers);
                i = end - 1;
            } else {
                self.command(frame, i);
            }
            self.errors
                .push((self.current, start as u32, Box::pin(scope.pop())));
            i += 1;
        }
        self.table.commit(changes);
        self.reply(ReplyBody::Committed);
    }
    pub(crate) fn advance(&mut self) {
        #[cfg(test)]
        if self.defer_scopes {
            return;
        }
        if let Some(mut pending) = self.staged.take() {
            if !resolve(&mut pending.scopes, &mut pending.refusal) {
                self.staged = Some(pending);
                return;
            }
            self.current = pending.submission;
            self.finish(&pending.frame, pending.changes, pending.refusal);
        }
        while self.staged.is_none() {
            #[cfg(debug_assertions)]
            if self.reverse_queue {
                self.waiting.make_contiguous().reverse();
                self.reverse_queue = false;
            }
            let Some((id, frame)) = self.waiting.pop_front() else {
                break;
            };
            self.start(id, &frame);
        }
    }
    pub(crate) fn cancel_pending(&mut self) {
        let pending = self
            .staged
            .take()
            .map(|p| p.submission)
            .into_iter()
            .chain(self.waiting.drain(..).map(|(s, _)| s))
            .collect::<Vec<_>>();
        self.errors.clear();
        self.uploads = UploadBelt::new();
        for id in pending {
            self.current = id;
            self.reply(ReplyBody::Refused(Refusal {
                command_index: 0,
                reason: "device lost before commit; fix: recover and resubmit".into(),
            }));
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn wait_native(future: &mut ErrorFuture) {
    // Native pop_error_scope is immediately ready. Preserve its result for the shared resolver.
    let mut cx = Context::from_waker(Waker::noop());
    let result = match future.as_mut().poll(&mut cx) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("native error scope did not resolve inside submit"),
    };
    *future = Box::pin(std::future::ready(result));
}
