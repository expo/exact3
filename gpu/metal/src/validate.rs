use super::*;

pub(super) type BindingSizes = BTreeMap<(u32, u32), u64>;

pub(super) struct Checks<'a, F> {
    frame: &'a Frame,
    existing: &'a Map,
    reflection: F,
    modules: BTreeMap<u32, ShaderKey>,
    pub minimums: BTreeMap<u32, BindingSizes>,
    pipeline: Option<u32>,
    extent: Option<Size>,
    vertices: BTreeMap<u32, u64>,
    indexed: Option<(IndexFormat, u64)>,
    #[cfg(test)]
    skip_bounds: bool,
}

fn require(yes: bool, reason: &str) -> Result<(), String> {
    if yes { Ok(()) } else { Err(reason.into()) }
}
fn is_transient(desc: &TextureDesc) -> bool {
    desc.usage.contains(TextureUsage::TRANSIENT)
}

pub(super) fn texture_descriptor(d: &TextureDesc, levels: u32) -> Result<(), String> {
    require(
        !is_transient(d)
            || (d.usage == (TextureUsage::RENDER_ATTACHMENT | TextureUsage::TRANSIENT)
                && levels == 1
                && d.layers == 0),
        "transient texture descriptor; fix: use only RENDER_ATTACHMENT and TRANSIENT, with one mip and no array",
    )
}

impl<'a, F: Fn(ShaderKey) -> Option<&'a ShaderReflection>> Checks<'a, F> {
    pub fn new(frame: &'a Frame, existing: &'a Map, reflection: F) -> Self {
        Self {
            frame,
            existing,
            reflection,
            modules: BTreeMap::new(),
            minimums: BTreeMap::new(),
            pipeline: None,
            extent: None,
            vertices: BTreeMap::new(),
            indexed: None,
            #[cfg(test)]
            skip_bounds: false,
        }
    }

    pub fn command(&mut self, c: &Command, view: ValidationView<'_, '_>) -> Result<(), String> {
        use Command::*;
        match c {
            CreateBakedShaderModule(h, key, _) => {
                require(
                    (self.reflection)(*key).is_some(),
                    "unknown baked shader key; fix: register_shaders before creating module",
                )?;
                self.modules.insert(h.index, *key);
            }
            CreateRenderPipeline(h, d) => {
                let key = self.modules.get(&d.shader.index).copied().or_else(|| {
                    match self
                        .existing
                        .get(&(Kind::ShaderModule as u32, d.shader.index))
                    {
                        Some(Object::Shader(key)) => Some(*key),
                        _ => None,
                    }
                });
                if let Some(key) = key {
                    let refl = (self.reflection)(key).expect("registered shader");
                    let text = |r| -> Result<&str, String> {
                        std::str::from_utf8(arena(self.frame, r)?)
                            .map_err(|_| "invalid UTF-8; fix: supply WGSL text".into())
                    };
                    let vertex = text(d.vertex_entry)?;
                    let fragment = d.fragment_entry.map(text).transpose()?;
                    let minimums = Self::reflect_pipeline(view, d, refl, vertex, fragment)?;
                    if !minimums.is_empty() {
                        self.minimums.insert(h.index, minimums);
                    }
                }
            }
            BeginRenderPass(p) => {
                self.pipeline = None;
                self.vertices.clear();
                self.indexed = None;
                self.extent = None;
                for a in &p.colors {
                    let d = view.attachment(&a.view)?;
                    self.extent = Some(d.size);
                    require(
                        !is_transient(d)
                            || (matches!(a.load, ColorLoad::Clear(_)) && a.store == Store::Discard),
                        "transient color attachment; fix: clear and discard it",
                    )?;
                    if let Some(resolve) = a.resolve {
                        require(
                            !is_transient(view.attachment(&resolve)?),
                            "transient resolve target; fix: resolve into a non-transient attachment",
                        )?;
                    }
                }
                if let Some(a) = &p.depth {
                    let d = view.attachment(&a.view)?;
                    self.extent = Some(d.size);
                    require(
                        !is_transient(d)
                            || (matches!(a.load, DepthLoad::Clear(_)) && a.store == Store::Discard),
                        "transient depth attachment; fix: clear and discard it",
                    )?;
                }
            }
            SetPipeline(h) => self.pipeline = Some(h.index),
            SetVertexBuffer(slot, _, _, size) => {
                self.vertices.insert(*slot, *size);
            }
            SetIndexBuffer(_, format, _, size) => {
                self.indexed = Some((*format, *size));
            }
            SetScissor(r) => {
                if let Some(size) = self.extent {
                    require(
                        r.x.checked_add(r.width).is_some_and(|v| v <= size.width)
                            && r.y.checked_add(r.height).is_some_and(|v| v <= size.height),
                        "scissor exceeds attachment bounds; fix: clip it to the render target",
                    )?;
                }
            }
            Draw(a, b) | DrawIndexed(a, _, b) => {
                let (pass, pipeline) = view.drawing();
                self.draw(&view, pass, pipeline)?;
                if a.start < a.end && b.start < b.end {
                    self.draw_bounds(pipeline, matches!(c, DrawIndexed(..)), a.end, b.end)?;
                }
            }
            DrawIndirect(..) | DrawIndexedIndirect(..) => {
                let (pass, pipeline) = view.drawing();
                self.draw(&view, pass, pipeline)?;
            }
            Present { target } => {
                let texture = match target {
                    PresentTarget::Surface { texture, .. }
                    | PresentTarget::SharedTexture(texture) => texture,
                    PresentTarget::CompletedImage(image) => &image.texture,
                };
                require(
                    !is_transient(view.texture(texture)?),
                    "transient present texture; fix: present a non-transient attachment",
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    fn draw(
        &self,
        view: &ValidationView<'_, '_>,
        pass: &PassDesc,
        pipeline: &PipelineDesc,
    ) -> Result<(), String> {
        if let (Some(attachment), Some(depth)) = (&pass.depth, &pipeline.depth) {
            let texture = view.attachment(&attachment.view)?;
            require(
                texture.format == depth.format && texture.samples == pipeline.samples,
                "pipeline depth attachment mismatch; fix: match depth format and samples",
            )?;
        }
        let id = self.pipeline.expect("shared draw check");
        let minimums = self.minimums.get(&id).or_else(|| {
            match self.existing.get(&(Kind::RenderPipeline as u32, id)) {
                Some(Object::Pipeline(pipeline)) => Some(&pipeline.minimums),
                _ => None,
            }
        });
        if let Some(minimums) = minimums {
            let mut previous = None;
            let mut entries = &[][..];
            for (&(group, binding), &minimum) in minimums {
                if previous != Some(group) {
                    entries = view.group(group)?;
                    previous = Some(group);
                }
                require(entries.iter().any(|entry| entry.binding == binding &&
                    matches!(entry.resource, BindingResource::Buffer(_, _, size) if size >= minimum)),
                    "shader binding too small; fix: bind the reflected minimum byte size")?;
            }
        }
        Ok(())
    }

    fn reflect_pipeline(
        view: ValidationView<'_, '_>,
        desc: &PipelineDesc,
        reflection: &ShaderReflection,
        vertex: &str,
        fragment: Option<&str>,
    ) -> Result<BindingSizes, String> {
        let entry = |name: &str, stage| {
            reflection
                .entries
                .iter()
                .find(|e| e.name == name && (e.stage == stage || e.stage == Stages::VertexFragment))
        };
        let vertex = entry(vertex, Stages::Vertex)
            .ok_or("baked shader vertex entry; fix: choose a reflected vertex entry")?;
        let fragment = fragment
            .map(|name| {
                entry(name, Stages::Fragment)
                    .ok_or("baked shader fragment entry; fix: choose a reflected fragment entry")
            })
            .transpose()?;
        let groups = view.layout(&desc.layout)?;
        let mut minimums = BindingSizes::new();
        for binding in vertex
            .bindings
            .iter()
            .chain(fragment.into_iter().flat_map(|e| &e.bindings))
        {
            if binding.min_binding_size > 0 {
                let size = minimums
                    .entry((binding.group, binding.binding))
                    .or_default();
                *size = (*size).max(binding.min_binding_size);
            }
            let reason =
                "baked shader binding; fix: match reflected group, binding, kind and visibility";
            let group = groups.get(binding.group as usize).ok_or(reason)?;
            let layout = view.bindings(group)?;
            require(
                layout.iter().any(|e| {
                    e.binding == binding.binding
                        && e.kind == binding.kind
                        && (e.visibility == binding.visibility
                            || e.visibility == Stages::VertexFragment)
                }),
                reason,
            )?;
        }
        for location in &vertex.vertex_inputs {
            require(
                desc.vertices
                    .iter()
                    .flat_map(|v| &v.attributes)
                    .any(|a| a.location == *location),
                "baked shader vertex input; fix: declare every reflected vertex location",
            )?;
        }
        Ok(minimums)
    }

    fn draw_bounds(
        &self,
        pipeline: &PipelineDesc,
        indexed: bool,
        end: u32,
        instances: u32,
    ) -> Result<(), String> {
        #[cfg(test)]
        if self.skip_bounds {
            return Ok(());
        }
        if indexed {
            let (format, size) = self.indexed.expect("checked by draw");
            require(
                u64::from(end)
                    .checked_mul(index_bytes(format))
                    .is_some_and(|bytes| bytes <= size),
                "draw index buffer bounds; fix: keep indices inside the bound slice",
            )?;
        }
        for (slot, layout) in pipeline.vertices.iter().enumerate() {
            let (end, reason) = match layout.step {
                VertexStep::Vertex if indexed => continue,
                VertexStep::Vertex => (
                    end,
                    "draw vertex buffer bounds; fix: keep vertices inside the bound slice",
                ),
                VertexStep::Instance => (
                    instances,
                    "draw instance buffer bounds; fix: keep instances inside the bound slice",
                ),
            };
            let bytes = layout
                .attributes
                .iter()
                .try_fold(0, |end, a| {
                    a.offset
                        .checked_add(vertex_bytes(a.format))
                        .map(|next| end.max(next))
                })
                .and_then(|attributes| {
                    u64::from(end - 1)
                        .checked_mul(layout.stride)?
                        .checked_add(attributes)
                });
            let size = self.vertices[&(slot as u32)];
            require(bytes.is_some_and(|bytes| bytes <= size), reason)?;
        }
        Ok(())
    }
}

fn vertex_bytes(format: VertexFormat) -> u64 {
    match format {
        VertexFormat::Float32 | VertexFormat::Uint32 | VertexFormat::Unorm8x4 => 4,
        VertexFormat::Float32x2 => 8,
        VertexFormat::Float32x3 => 12,
        VertexFormat::Float32x4 => 16,
    }
}

fn index_bytes(format: IndexFormat) -> u64 {
    match format {
        IndexFormat::Uint16 => 2,
        IndexFormat::Uint32 => 4,
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "validation_tests.rs"]
mod tests;
