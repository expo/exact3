use super::*;
pub(crate) struct Staged {
    submission: SubmissionId,
    frame: Frame,
    changes: ResourceChanges,
    scopes: Vec<(u32, ErrorFuture)>,
    refusal: Option<Refusal>,
}
fn resolve(
    scopes: &mut Vec<(u32, ErrorFuture)>,
    refusal: &mut Option<Refusal>,
    explain: impl Fn(u32, &wgpu::Error) -> Option<String>,
) -> bool {
    let mut cx = Context::from_waker(Waker::noop());
    scopes.retain_mut(|(index, future)| match future.as_mut().poll(&mut cx) {
        Poll::Pending => true,
        Poll::Ready(error) => {
            if let Some(e) = error
                && refusal.as_ref().is_none_or(|r| *index < r.command_index)
            {
                *refusal = Some(Refusal {
                    command_index: *index,
                    reason: explain(*index, &e).unwrap_or_else(|| {
                        format!("wgpu validation: {e}; fix: repair this command's descriptor")
                    }),
                });
            }
            false
        }
    });
    scopes.is_empty()
}
impl WgpuDevice {
    #[cfg(not(target_arch = "wasm32"))]
    fn has_window(&self, surface: &SurfaceId) -> bool {
        #[cfg(test)]
        if self.test_windows.contains(surface) {
            return true;
        }
        self.windows.contains_key(surface)
    }
    pub(crate) fn check_limits(&self, frame: &Frame, limits: &wgpu::Limits) -> Result<(), Refusal> {
        let mut textures = BTreeMap::new();
        for (index, c) in frame.commands.iter().enumerate() {
            let fits = match c {
                Command::CreateBuffer(_, d) => d.size <= limits.max_buffer_size,
                Command::ReadBuffer { size, .. } => *size <= limits.max_buffer_size,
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
                #[cfg(not(target_arch = "wasm32"))]
                Command::Present {
                    target:
                        PresentTarget::Surface {
                            surface,
                            texture: h,
                        },
                } => {
                    if self.has_window(surface) {
                        let d = textures
                            .get(&h.index)
                            .copied()
                            .or_else(|| self.resources.textures.get(&h.index).map(|(_, d)| d))
                            .expect("validated texture");
                        if !d.usage.contains(TextureUsage::TEXTURE_BINDING) {
                            return Err(Refusal {
                                command_index: index as u32,
                                reason: "window present texture lacks TEXTURE_BINDING; fix: declare TEXTURE_BINDING on textures presented to a window".into(),
                            });
                        }
                    }
                    true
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
    /// Submits a native frame. Only a failed WGSL compilation asks for its
    /// source label and the number of generated lines before the authored text.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn submit_with_shader_origin(
        &mut self,
        submission: SubmissionId,
        frame: &Frame,
        origin: &ShaderOrigin<'_>,
    ) {
        self.start(submission, frame, origin);
    }

    pub(crate) fn start(
        &mut self,
        submission: SubmissionId,
        frame: &Frame,
        #[cfg(not(target_arch = "wasm32"))] origin: &ShaderOrigin<'_>,
    ) {
        if self.staged.is_some() {
            self.waiting.push_back((submission, frame.clone()));
            return;
        }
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
        #[cfg(not(target_arch = "wasm32"))]
        let mut pending_pipelines: Vec<(usize, Handle<RenderPipeline>, &PipelineDesc)> = Vec::new();
        for (index, command) in frame.commands.iter().enumerate() {
            #[cfg(not(target_arch = "wasm32"))]
            if let Command::CreateRenderPipeline(h, d) = command {
                pending_pipelines.push((index, *h, d));
                continue;
            }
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
        #[cfg(not(target_arch = "wasm32"))]
        if !pending_pipelines.is_empty() {
            #[cfg(debug_assertions)]
            let serial = self.seed_serial_pipelines;
            #[cfg(not(debug_assertions))]
            let serial = false;
            if pending_pipelines.len() == 1 || serial {
                for (index, _, _) in pending_pipelines {
                    let oom = self.raw.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                    let internal = self.raw.push_error_scope(wgpu::ErrorFilter::Internal);
                    let validation = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
                    self.command(frame, index);
                    for scope in [validation, internal, oom] {
                        scopes.push((index as u32, Box::pin(scope.pop()) as ErrorFuture));
                    }
                }
            } else {
                // Shader modules and pipeline layouts created earlier in the frame are resident.
                // wgpu 31 keys error scopes per `std::thread::ThreadId` inside `wgpu_core::ErrorSink`
                // (`std` feature required; verified in `gpu/wgpu/Cargo.toml`), so each worker pushes
                // and pops its own thread-local error scope stack and refusals carry exact indices.
                let workers = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .clamp(2, 6)
                    .min(pending_pipelines.len());
                let chunk_size = pending_pipelines.len().div_ceil(workers);
                let built: Vec<(u32, u32, wgpu::RenderPipeline, [Option<wgpu::Error>; 3])> =
                    std::thread::scope(|scope| {
                        let raw = &self.raw;
                        let layouts = &self.resources.pipeline_layouts;
                        let shaders = &self.resources.shaders;
                        let zero_bias = self.zero_bias();
                        let mut handles = Vec::with_capacity(workers);
                        for chunk in pending_pipelines.chunks(chunk_size) {
                            handles.push(scope.spawn(move || {
                                chunk
                                    .iter()
                                    .map(|&(cmd_idx, h, d)| {
                                        let oom =
                                            raw.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                                        let internal =
                                            raw.push_error_scope(wgpu::ErrorFilter::Internal);
                                        let validation =
                                            raw.push_error_scope(wgpu::ErrorFilter::Validation);
                                        let pipeline = crate::execute::build_render_pipeline(
                                            raw, layouts, shaders, zero_bias, frame, d,
                                        );
                                        let errors = [
                                            poll_native_error(validation.pop()),
                                            poll_native_error(internal.pop()),
                                            poll_native_error(oom.pop()),
                                        ];
                                        (cmd_idx as u32, h.index, pipeline, errors)
                                    })
                                    .collect::<Vec<_>>()
                            }));
                        }
                        handles
                            .into_iter()
                            .flat_map(|t| t.join().expect("pipeline compile worker"))
                            .collect()
                    });
                for (cmd_idx, handle_idx, pipeline, errors) in built {
                    self.resources.pipelines.insert(handle_idx, pipeline);
                    for err in errors.into_iter().flatten() {
                        scopes.push((
                            cmd_idx,
                            Box::pin(std::future::ready(Some(err))) as ErrorFuture,
                        ));
                    }
                }
                #[cfg(debug_assertions)]
                {
                    self.parallel_pipeline_batches += 1;
                }
            }
        }
        let mut refusal = None;
        #[cfg(not(target_arch = "wasm32"))]
        let explain = |index, error: &wgpu::Error| match error {
            wgpu::Error::Validation { .. } => self.shader_error(frame, index, origin),
            _ => None,
        };
        #[cfg(target_arch = "wasm32")]
        let explain = |_, _: &wgpu::Error| None;
        let ready = resolve(&mut scopes, &mut refusal, explain);
        #[cfg(not(target_arch = "wasm32"))]
        assert!(ready, "native error scope did not resolve inside submit");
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
    fn submit_pass_encoder(&mut self, start: u32, encoder: wgpu::CommandEncoder) {
        let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
        self.queue.submit([encoder.finish()]);
        self.errors
            .push((self.current, start, Box::pin(scope.pop())));
        #[cfg(debug_assertions)]
        {
            self.pass_submits += 1;
        }
    }
    fn open_pass_encoder(
        &self,
        encoder: &mut Option<(u32, wgpu::CommandEncoder)>,
        start: u32,
    ) -> (u32, wgpu::CommandEncoder) {
        encoder.take().unwrap_or_else(|| {
            (
                start,
                self.raw
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default()),
            )
        })
    }
    fn park_pass_encoder(
        &mut self,
        encoder: &mut Option<(u32, wgpu::CommandEncoder)>,
        batch_start: u32,
        enc: wgpu::CommandEncoder,
    ) {
        #[cfg(debug_assertions)]
        let flush_each = self.seed_unbatched_passes;
        #[cfg(not(debug_assertions))]
        let flush_each = false;
        if flush_each {
            self.submit_pass_encoder(batch_start, enc);
        } else {
            *encoder = Some((batch_start, enc));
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
        let mut picture = None;
        let mut encoder: Option<(u32, wgpu::CommandEncoder)> = None;
        let timers_requested = self.table.capabilities.has(Capability::TimestampQueries);
        #[cfg(debug_assertions)]
        let drop_timers = self.seed_drop_timestamps;
        #[cfg(not(debug_assertions))]
        let drop_timers = false;
        let mut timestamps = if timers_requested && !drop_timers {
            let pass_count = frame
                .commands
                .iter()
                .filter(|c| {
                    matches!(
                        c,
                        Command::BeginRenderPass(_) | Command::BeginComputePass(_)
                    )
                })
                .count()
                .min(crate::execute::MAX_TIMESTAMP_PASSES);
            if pass_count > 0 {
                let oom = self.raw.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                let val = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
                let ts = crate::execute::FrameTimestamps::new(&self.raw, pass_count as u32);
                self.errors.push((self.current, 0, Box::pin(val.pop())));
                self.errors.push((self.current, 0, Box::pin(oom.pop())));
                Some(ts)
            } else {
                None
            }
        } else {
            None
        };
        let mut i = 0;
        while i < frame.commands.len() {
            if create_key(&frame.commands[i]).is_some() {
                i += 1;
                continue;
            }
            let start = i;
            if let Command::BeginRenderPass(pass) = &frame.commands[i] {
                let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
                let end = i
                    + 1
                    + frame.commands[i + 1..]
                        .iter()
                        .position(|c| matches!(c, Command::EndRenderPass))
                        .expect("validated pass end");
                let (batch_start, mut enc) = self.open_pass_encoder(&mut encoder, start as u32);
                let slot = timestamps.as_mut().and_then(|ts| ts.alloc(pass.pass));
                let ts_ref = slot.and_then(|s| timestamps.as_ref().map(|ts| (&ts.set, s)));
                self.render(
                    &mut enc,
                    pass,
                    &frame.commands[i + 1..end],
                    ts_ref,
                    timestamps.is_some(),
                );
                self.errors
                    .push((self.current, start as u32, Box::pin(scope.pop())));
                self.park_pass_encoder(&mut encoder, batch_start, enc);
                i = end;
            } else if let Command::BeginComputePass(pass) = &frame.commands[i] {
                let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
                let end = i
                    + 1
                    + frame.commands[i + 1..]
                        .iter()
                        .position(|c| matches!(c, Command::EndComputePass))
                        .expect("validated compute pass end");
                let (batch_start, mut enc) = self.open_pass_encoder(&mut encoder, start as u32);
                let slot = timestamps.as_mut().and_then(|ts| ts.alloc(pass.pass));
                let ts_ref = slot.and_then(|s| timestamps.as_ref().map(|ts| (&ts.set, s)));
                self.compute(&mut enc, &frame.commands[i + 1..end], ts_ref);
                if timers_requested && timestamps.is_none() {
                    self.reply(ReplyBody::PassTime {
                        pass: pass.pass,
                        nanos: None,
                    });
                }
                self.errors
                    .push((self.current, start as u32, Box::pin(scope.pop())));
                self.park_pass_encoder(&mut encoder, batch_start, enc);
                i = end;
            } else if matches!(frame.commands[i], Command::Destroy(_, _)) {
                // Resources::remove drops wgpu handles without calling Buffer::destroy or
                // Texture::destroy; recorded passes retain references until submit. If remove
                // ever destroys backing buffers or textures directly, flush encoder first.
                let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
                self.command(frame, i);
                self.errors
                    .push((self.current, start as u32, Box::pin(scope.pop())));
            } else if matches!(frame.commands[i], Command::WriteBuffer { .. }) {
                if let Some((batch_start, enc)) = encoder.take() {
                    self.submit_pass_encoder(batch_start, enc);
                }
                let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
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
                self.errors
                    .push((self.current, start as u32, Box::pin(scope.pop())));
                i = end - 1;
            } else {
                if let Some((batch_start, enc)) = encoder.take() {
                    self.submit_pass_encoder(batch_start, enc);
                }
                let scope = self.raw.push_error_scope(wgpu::ErrorFilter::Validation);
                picture = self.command(frame, i).or(picture);
                self.errors
                    .push((self.current, start as u32, Box::pin(scope.pop())));
            }
            i += 1;
        }
        if let Some(ts) = timestamps.filter(|ts| !ts.is_empty()) {
            let (batch_start, mut enc) =
                self.open_pass_encoder(&mut encoder, frame.commands.len().saturating_sub(1) as u32);
            ts.encode_resolve(&mut enc);
            self.submit_pass_encoder(batch_start, enc);
            self.map_timestamps(ts);
        } else if let Some((batch_start, enc)) = encoder.take() {
            self.submit_pass_encoder(batch_start, enc);
        }
        self.table.commit(changes);
        self.reply(ReplyBody::Committed);
        if let Some(answer) = picture {
            self.reply(ReplyBody::Presentation(answer));
        }
    }
    pub(crate) fn advance(&mut self) {
        #[cfg(test)]
        if self.defer_scopes {
            return;
        }
        if let Some(mut pending) = self.staged.take() {
            if !resolve(&mut pending.scopes, &mut pending.refusal, |_, _| None) {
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
            self.start(
                id,
                &frame,
                #[cfg(not(target_arch = "wasm32"))]
                &|_| None,
            );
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
fn poll_native_error(
    future: impl std::future::Future<Output = Option<wgpu::Error>>,
) -> Option<wgpu::Error> {
    let mut future = std::pin::pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut cx) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("native error scope did not resolve inside submit"),
    }
}
