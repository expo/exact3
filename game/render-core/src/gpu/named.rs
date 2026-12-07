//! Named attachments and the groups that sample them.

use super::*;

impl Made {
    pub(super) fn input(
        &self,
        view: u32,
        pipeline: u32,
        #[cfg(debug_assertions)] count: &Cell<u64>,
    ) -> Option<&Inputs> {
        let rows = self.inputs.as_deref()?;
        #[cfg(debug_assertions)]
        let before = rows.comparisons();
        let groups = rows.get(view);
        #[cfg(debug_assertions)]
        count.set(count.get() + rows.comparisons() - before);
        groups.and_then(|groups| groups.get(pipeline))
    }
}

impl Gpu {
    /// The view of the texture a schedule names, made when there is none of that
    /// name, size and format. A group that held the one before goes with it.
    #[inline(never)]
    pub fn named(
        &mut self,
        w: &mut Writer,
        view_id: u32,
        name: &'static str,
        size: [u32; 2],
        format: Format,
        needs_depth: bool,
    ) -> (Handle<TextureView>, Option<Handle<TextureView>>) {
        let colour = format != Format::Depth32Float;
        let needs_attachment = needs_depth && colour;
        let prior = self
            .named_target(view_id, name)
            .filter(|old| old.size == size && old.format == format);
        let (view, mut attachment) = if let Some(old) = prior {
            (old.view, old.attachment)
        } else {
            if colour {
                self.add_size(size, true);
            }
            let (texture, view) = self.make_texture(
                w,
                size,
                format,
                TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
            );
            let owners = &mut self.named.get_or_insert_with(Default::default).views;
            if !owners.contains_key(view_id) {
                owners.set(view_id, OrderedMap::new());
            }
            let old = owners.get_mut(view_id).unwrap().insert(
                name,
                Named {
                    texture,
                    view,
                    size,
                    format,
                    attachment: None,
                },
            );
            if let Some(old) = old {
                self.retire_named(w, view_id, old);
            }
            #[cfg(debug_assertions)]
            {
                self.named_made += 1;
            }
            (view, None)
        };
        if needs_attachment && attachment.is_none() {
            let made = if self.fault(RenderFault::SharedDepth) {
                self.depth(w, size);
                self.attachments
                    .get(size)
                    .and_then(|size| size.depth)
                    .expect("the shared depth exists")
            } else {
                self.make_texture(
                    w,
                    size,
                    Format::Depth32Float,
                    TextureUsage::RENDER_ATTACHMENT,
                )
            };
            attachment = Some(made);
            self.named
                .as_deref_mut()
                .unwrap()
                .views
                .get_mut(view_id)
                .unwrap()
                .get_mut(&name)
                .unwrap()
                .attachment = attachment;
        }
        let depth = if colour {
            attachment.filter(|_| needs_depth).map(|(_, view)| view)
        } else {
            Some(view)
        };
        (view, depth)
    }

    fn named_target(&self, owner: u32, name: &'static str) -> Option<&Named> {
        let owners = &self.named.as_deref()?.views;
        #[cfg(debug_assertions)]
        let before = owners.comparisons();
        let target = owners.get(owner).and_then(|targets| targets.get(&name));
        #[cfg(debug_assertions)]
        self.named_visited
            .set(self.named_visited.get() + owners.comparisons() - before);
        target
    }

    /// The texture a schedule named, if a pass has drawn into one of that name.
    pub fn texture(&self, view: u32, name: &'static str) -> Option<Handle<Texture>> {
        self.named_target(view, name).map(|target| target.texture)
    }

    /// The texture view a schedule named, if a pass has drawn into one of that name.
    pub fn texture_view(&self, view: u32, name: &'static str) -> Option<Handle<TextureView>> {
        self.named_target(view, name).map(|target| target.view)
    }

    /// Makes the input group of a producer's pipeline, when it has none or a
    /// texture it held was made again.
    ///
    /// # Panics
    /// When a texture it samples is not of the kind the pipeline declared.
    #[inline(never)]
    pub fn inputs<const MULTI: bool>(
        &mut self,
        w: &mut Writer,
        view: u32,
        i: usize,
        p: u32,
        slot: &Slot,
    ) {
        let pipeline = &slot.registered.pipelines[p as usize];
        let name = slot.registered.name;
        let resolve = |texture: &'static str, kind: Sampled| {
            self.named_target(view, texture)
                .filter(|named| (named.format == Format::Depth32Float) == (kind == Sampled::Depth))
                .map(|named| named.view)
                .unwrap_or_else(|| {
                    crate::refusal::gpu_missing_sample(
                        name,
                        texture,
                        crate::refusal::sampled_name(kind),
                    )
                })
        };
        if self.fault(RenderFault::PostInputsAllocateBeforeCompare) {
            let seeded: Vec<_> = pipeline
                .samples
                .iter()
                .map(|&(_, texture, kind)| resolve(texture, kind))
                .collect();
            std::hint::black_box(seeded);
        }
        let old = self.made[i].input(
            view,
            p,
            #[cfg(debug_assertions)]
            &self.sampling_lookup_comparisons,
        );
        if old.is_some_and(|(_, held)| {
            held.len() == pipeline.samples.len()
                && pipeline
                    .samples
                    .iter()
                    .zip(held)
                    .all(|(&(_, texture, kind), held)| resolve(texture, kind) == *held)
        }) {
            return;
        }
        let views: Vec<_> = pipeline
            .samples
            .iter()
            .map(|&(_, texture, kind)| resolve(texture, kind))
            .collect();
        if let Some((old, _)) = old {
            w.destroy(Kind::BindGroup, *old);
        }
        let group = self.handle();
        let layout = self.made[i].pipelines[p as usize]
            .inputs
            .expect("a sampling pipeline");
        let mut entries = Vec::with_capacity(views.len());
        for (&(binding, _, _), &view) in pipeline.samples.iter().zip(&views) {
            entries.push(Binding {
                binding,
                resource: BindingResource::Texture(view),
            });
        }
        if MULTI {
            if let Some(binding) =
                crate::StepPipelines::get(slot.producer.step_pipelines(), p).filter_binding
            {
                entries.push(Binding {
                    binding,
                    resource: BindingResource::Sampler(
                        self.made[i]
                            .input_sampler
                            .expect("registered input sampler"),
                    ),
                });
            }
        }
        w.push(Command::CreateBindGroup(group, layout, entries));
        let rows = self.made[i].inputs.get_or_insert_with(Default::default);
        if rows.get(view).is_none() {
            rows.set(view, KeyMap::new());
        }
        rows.get_mut(view).unwrap().insert(p, (group, views));
    }

    pub fn release_named(&mut self, w: &mut Writer, view: u32) {
        #[cfg(debug_assertions)]
        if let Some(owners) = self
            .named
            .as_ref()
            .filter(|_| self.fault(RenderFault::PostSweepEveryFrame))
        {
            for target in owners.views.values().flat_map(|targets| targets.values()) {
                std::hint::black_box(target);
                self.named_visited.set(self.named_visited.get() + 1);
            }
        }
        if let Some(mut targets) = self
            .named
            .as_deref_mut()
            .and_then(|owners| owners.views.remove(view))
        {
            for (_, old) in targets.drain() {
                #[cfg(debug_assertions)]
                self.named_visited.set(self.named_visited.get() + 1);
                self.retire_named(w, view, old);
            }
        }
    }

    pub fn enable_named_retirement(&mut self) {
        if let Some(named) = self.named.as_deref_mut() {
            named.release = Some(Self::release_named);
        }
    }

    pub fn detach_named(&mut self, w: &mut Writer, view: u32) {
        if let Some(release) = self.named.as_deref().and_then(|named| named.release) {
            release(self, w, view);
        }
    }

    #[cfg(debug_assertions)]
    pub fn named_counts(&self) -> (u64, u64, u64) {
        (
            self.named_made,
            self.named_released,
            self.named_visited.get(),
        )
    }

    fn retire_named(&mut self, w: &mut Writer, owner: u32, old: Named) {
        #[cfg(debug_assertions)]
        {
            self.named_released += 1;
        }
        for rows in self
            .made
            .iter_mut()
            .filter_map(|made| made.inputs.as_deref_mut())
        {
            if let Some(groups) = rows.get_mut(owner) {
                groups.retain(|_, (group, views)| {
                    let held = views.contains(&old.view)
                        || old
                            .attachment
                            .is_some_and(|(_, depth)| views.contains(&depth));
                    if held {
                        w.destroy(Kind::BindGroup, *group);
                    }
                    !held
                });
                if groups.is_empty() {
                    rows.erase(owner);
                }
            }
        }
        w.destroy(Kind::TextureView, old.view);
        w.destroy(Kind::Texture, old.texture);
        if let Some((texture, depth)) = old
            .attachment
            .filter(|_| !self.fault(RenderFault::SharedDepth))
        {
            w.destroy(Kind::TextureView, depth);
            w.destroy(Kind::Texture, texture);
        }
        if old.format != Format::Depth32Float {
            self.release_size(w, old.size, Some(owner));
        }
    }
}

#[cfg(debug_assertions)]
impl crate::Renderer {
    #[doc(hidden)]
    pub fn seed_named_target_lookup(&mut self, fault: exact_game_core::data::IndexFault) {
        self.gpu
            .named
            .as_deref_mut()
            .expect("named targets have been made")
            .views
            .set_fault(fault);
    }

    #[doc(hidden)]
    pub fn seed_sampling_group_lookup(&mut self, fault: exact_game_core::data::IndexFault) {
        for rows in self
            .gpu
            .made
            .iter_mut()
            .filter_map(|made| made.inputs.as_deref_mut())
        {
            rows.set_fault(fault);
        }
    }
}
