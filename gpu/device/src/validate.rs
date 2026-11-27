use crate::*;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, PartialEq, Eq)]
enum Live {
    Buffer(BufferDesc),
    Texture(TextureDesc, u32),
    View(Handle<Texture>),
    Sampler,
    Shader,
    Layout(Vec<BindingLayout>),
    Group(Handle<BindGroupLayout>, Vec<Binding>),
    PipelineLayout(Vec<Handle<BindGroupLayout>>),
    Pipeline(PipelineDesc),
}
/// Retained metadata, owned by a device generation. Ended generations have no live handles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceTable {
    pub generation: u32,
    pub capabilities: Capabilities,
    adapter: Option<AdapterIdentity>,
    surfaces: BTreeSet<SurfaceId>,
    live: BTreeMap<(u32, u32), Live>,
    retired: BTreeSet<(u32, u32)>,
}
impl ResourceTable {
    pub fn new(generation: u32, capabilities: Capabilities) -> Self {
        Self {
            generation,
            capabilities,
            adapter: None,
            surfaces: BTreeSet::new(),
            live: BTreeMap::new(),
            retired: BTreeSet::new(),
        }
    }
    /// Discards live and retired handles without detaching surfaces.
    pub fn reset(&mut self, generation: u32) {
        self.generation = generation;
        self.live.clear();
        self.retired.clear();
    }
    /// Supplies the producer adapter identity required by completed-image presentation.
    pub fn with_adapter(mut self, adapter: AdapterIdentity) -> Self {
        self.adapter = Some(adapter);
        self
    }
    /// Records a host attachment; the host drives this from Lifecycle actions.
    pub fn attach(&mut self, surface: SurfaceId) {
        self.surfaces.insert(surface);
    }
    /// Removes a host attachment; subsequent presentation names the missing surface.
    pub fn detach(&mut self, surface: SurfaceId) {
        self.surfaces.remove(&surface);
    }
    /// Commits only the validated frame's changes. Apply before validating the next frame.
    pub fn commit(&mut self, changes: ResourceChanges) {
        assert_eq!(
            self.generation, changes.generation,
            "commit in the validated generation"
        );
        for (key, value) in changes.entries {
            if let Some(value) = value {
                self.live.insert(key, value);
            } else {
                self.live.remove(&key);
                self.retired.insert(key);
            }
        }
    }
}
/// A frame's metadata changes; dropping it commits nothing. Retained entries are borrowed.
#[derive(Debug)]
pub struct ResourceChanges {
    generation: u32,
    entries: BTreeMap<(u32, u32), Option<Live>>,
    #[cfg(debug_assertions)]
    visited: std::cell::Cell<u64>,
}
impl ResourceChanges {
    /// Development-only count of metadata entries read or copied, excluding tree key comparisons.
    #[cfg(debug_assertions)]
    pub fn entries_visited(&self) -> u64 {
        self.visited.get()
    }
}
struct TableView<'a> {
    base: &'a ResourceTable,
    changes: ResourceChanges,
    #[cfg(test)]
    skip_bounds: bool,
}
impl std::ops::Deref for TableView<'_> {
    type Target = ResourceTable;
    fn deref(&self) -> &ResourceTable {
        self.base
    }
}
impl TableView<'_> {
    /// A layer's bound; the seeded validator skips it as it skips buffer bounds.
    fn layer(&self, yes: bool, reason: &str) -> Result<(), String> {
        #[cfg(test)]
        if self.skip_bounds {
            return Ok(());
        }
        require(yes, reason)
    }
    fn visit(&self) {
        #[cfg(debug_assertions)]
        self.changes.visited.set(self.changes.visited.get() + 1);
    }
    fn get<K>(&self, kind: Kind, h: &Handle<K>) -> Result<&Live, String> {
        if h.generation != self.generation {
            return Err(format!(
                "stale generation {} for {kind:?}; fix: rebuild in generation {}",
                h.generation, self.generation
            ));
        }
        self.visit();
        let key = (kind as u32, h.index);
        self.changes
            .entries
            .get(&key)
            .map(|v| v.as_ref())
            .unwrap_or_else(|| self.base.live.get(&key))
            .ok_or_else(|| {
                format!(
                    "unknown {kind:?} handle {}; fix: create it before use",
                    h.index
                )
            })
    }
    fn add<K>(&mut self, kind: Kind, h: &Handle<K>, value: Live) -> Result<(), String> {
        if h.generation != self.generation {
            return Err(format!(
                "stale generation {}; fix: rebuild in generation {}",
                h.generation, self.generation
            ));
        }
        let key = (kind as u32, h.index);
        self.visit();
        if self.changes.entries.contains_key(&key)
            || self.live.contains_key(&key)
            || self.retired.contains(&key)
        {
            return Err("duplicate or retired handle; fix: allocate a fresh index".into());
        }
        self.changes.entries.insert(key, Some(value));
        Ok(())
    }
    fn texture(&self, h: &Handle<Texture>) -> Result<&TextureDesc, String> {
        match self.get(Kind::Texture, h)? {
            Live::Texture(d, _) => Ok(d),
            _ => unreachable!(),
        }
    }
    fn view(&self, h: &Handle<TextureView>) -> Result<Handle<Texture>, String> {
        match self.get(Kind::TextureView, h)? {
            Live::View(t) => {
                self.texture(t)?;
                Ok(*t)
            }
            _ => unreachable!(),
        }
    }
    fn buffer(
        &self,
        h: &Handle<Buffer>,
        usage: BufferUsage,
        offset: u64,
        size: u64,
    ) -> Result<(), String> {
        #[cfg(test)]
        if self.skip_bounds {
            return Ok(());
        }
        match self.get(Kind::Buffer, h)? {
            Live::Buffer(d)
                if d.usage.contains(usage)
                    && offset.checked_add(size).is_some_and(|end| end <= d.size) =>
            {
                Ok(())
            }
            _ => Err(
                "buffer usage or bounds; fix: declare usage and keep the range inside the buffer"
                    .into(),
            ),
        }
    }
}
/// Resolves a byte arena slice without overflow; invalid ranges name their repair.
pub fn arena(frame: &Frame, range: ByteRange) -> Result<&[u8], String> {
    let start = range.offset as usize;
    let end = start
        .checked_add(range.length as usize)
        .ok_or("byte range overflow; fix: shorten the range")?;
    frame
        .bytes
        .get(start..end)
        .ok_or_else(|| "byte range outside arena; fix: append bytes before naming them".into())
}
fn text(frame: &Frame, range: ByteRange) -> Result<&str, String> {
    std::str::from_utf8(arena(frame, range)?)
        .map_err(|_| "invalid UTF-8; fix: supply WGSL text".into())
}
fn require(yes: bool, reason: &str) -> Result<(), String> {
    if yes { Ok(()) } else { Err(reason.into()) }
}
/// Identifies resource creations for staging; other commands have no new object.
pub fn create_key(c: &Command) -> Option<(Kind, u32)> {
    use Command::*;
    Some(match c {
        CreateBuffer(h, _) => (Kind::Buffer, h.index),
        CreateTexture(h, _) | CreateMipTexture(h, _, _) => (Kind::Texture, h.index),
        CreateTextureView(h, _) => (Kind::TextureView, h.index),
        CreateSampler(h, _) => (Kind::Sampler, h.index),
        CreateShaderModule(h, _, _) => (Kind::ShaderModule, h.index),
        #[cfg(not(target_arch = "wasm32"))]
        CreateBakedShaderModule(h, _, _) => (Kind::ShaderModule, h.index),
        CreateBindGroupLayout(h, _) => (Kind::BindGroupLayout, h.index),
        CreateBindGroup(h, _, _) => (Kind::BindGroup, h.index),
        CreatePipelineLayout(h, _) => (Kind::PipelineLayout, h.index),
        CreateRenderPipeline(h, _) => (Kind::RenderPipeline, h.index),
        _ => return None,
    })
}
/// Pure and transactional: returns only this frame's changes, or its first indexed refusal.
/// A rejected frame changes no resources. Pass reads include textures reached through bind groups.
pub fn validate(frame: &Frame, table: &ResourceTable) -> Result<ResourceChanges, Refusal> {
    validate_inner(
        frame,
        table,
        #[cfg(test)]
        false,
        #[cfg(test)]
        false,
    )
}
fn validate_inner(
    frame: &Frame,
    table: &ResourceTable,
    #[cfg(test)] clone_retained: bool,
    #[cfg(test)] skip_bounds: bool,
) -> Result<ResourceChanges, Refusal> {
    validate_with(
        frame,
        table,
        &mut Portable,
        #[cfg(test)]
        clone_retained,
        #[cfg(test)]
        skip_bounds,
    )
}

/// Validates native wire choices and calls the executor's preflight after each shared check.
/// The callback receives frame-local state and must keep any changes staged until submission.
#[cfg(not(target_arch = "wasm32"))]
pub fn validate_native(
    frame: &Frame,
    table: &ResourceTable,
    check: impl FnMut(&Command, ValidationView<'_, '_>) -> Result<(), String>,
) -> Result<ResourceChanges, Refusal> {
    validate_with(
        frame,
        table,
        &mut Native(check),
        #[cfg(test)]
        false,
        #[cfg(test)]
        false,
    )
}

trait Validation {
    const NATIVE: bool;
    fn check(&mut self, command: &Command, view: ValidationView<'_, '_>) -> Result<(), String>;
}
struct Portable;
impl Validation for Portable {
    const NATIVE: bool = false;
    fn check(&mut self, _: &Command, _: ValidationView<'_, '_>) -> Result<(), String> {
        Ok(())
    }
}
#[cfg(not(target_arch = "wasm32"))]
struct Native<F>(F);
#[cfg(not(target_arch = "wasm32"))]
impl<F: FnMut(&Command, ValidationView<'_, '_>) -> Result<(), String>> Validation for Native<F> {
    const NATIVE: bool = true;
    fn check(&mut self, command: &Command, view: ValidationView<'_, '_>) -> Result<(), String> {
        (self.0)(command, view)
    }
}

fn validate_with<V: Validation>(
    frame: &Frame,
    table: &ResourceTable,
    extension: &mut V,
    #[cfg(test)] clone_retained: bool,
    #[cfg(test)] skip_bounds: bool,
) -> Result<ResourceChanges, Refusal> {
    let view = TableView {
        base: table,
        changes: ResourceChanges {
            generation: table.generation,
            entries: BTreeMap::new(),
            #[cfg(debug_assertions)]
            visited: std::cell::Cell::new(0),
        },
        #[cfg(test)]
        skip_bounds,
    };
    #[cfg(test)]
    if clone_retained {
        // The seeded implementation copies each retained entry through the validation path.
        let copied = table.clone();
        #[cfg(debug_assertions)]
        view.changes
            .visited
            .set((copied.live.len() + copied.retired.len()) as u64);
        std::hint::black_box(copied);
    }
    let mut v = Validator {
        table: view,
        frame,
        pass: None,
        pipeline: None,
        groups: BTreeMap::new(),
        vertices: BTreeSet::new(),
        indexed: None,
    };
    for (i, c) in frame.commands.iter().enumerate() {
        let result = v.command::<V>(c);
        let result = if V::NATIVE {
            result.and_then(|()| extension.check(c, ValidationView(&v)))
        } else {
            result
        };
        if let Err(mut reason) = result {
            if reason.starts_with("unknown ") {
                for later in &frame.commands[i + 1..] {
                    if let Some((kind, index)) = create_key(later) {
                        let prefix = format!("unknown {kind:?} handle {index};");
                        if reason.starts_with(&prefix) {
                            reason = format!("use before creation: {reason}");
                            break;
                        }
                    }
                }
            }
            return Err(Refusal {
                command_index: i as u32,
                reason,
            });
        }
    }
    if v.pass.is_some() {
        return Err(Refusal {
            command_index: frame.commands.len() as u32,
            reason: "unclosed pass; fix: append EndRenderPass".into(),
        });
    }
    Ok(v.table.changes)
}
struct Validator<'a> {
    table: TableView<'a>,
    frame: &'a Frame,
    pass: Option<PassDesc>,
    pipeline: Option<PipelineDesc>,
    groups: BTreeMap<u32, Handle<BindGroup>>,
    vertices: BTreeSet<u32>,
    indexed: Option<IndexFormat>,
}
pub struct ValidationView<'a, 'frame>(
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))] &'a Validator<'frame>,
);
#[cfg(not(target_arch = "wasm32"))]
impl<'a> ValidationView<'a, '_> {
    pub fn texture(&self, h: &Handle<Texture>) -> Result<&'a TextureDesc, String> {
        self.0.table.texture(h)
    }
    pub fn attachment(&self, view: &Handle<TextureView>) -> Result<&'a TextureDesc, String> {
        self.texture(&self.0.table.view(view)?)
    }
    pub fn layout(
        &self,
        h: &Handle<PipelineLayout>,
    ) -> Result<&'a [Handle<BindGroupLayout>], String> {
        match self.0.table.get(Kind::PipelineLayout, h)? {
            Live::PipelineLayout(groups) => Ok(groups),
            _ => unreachable!(),
        }
    }
    pub fn bindings(&self, h: &Handle<BindGroupLayout>) -> Result<&'a [BindingLayout], String> {
        match self.0.table.get(Kind::BindGroupLayout, h)? {
            Live::Layout(layout) => Ok(layout),
            _ => unreachable!(),
        }
    }
    pub fn group(&self, slot: u32) -> Result<&'a [Binding], String> {
        match self.0.table.get(Kind::BindGroup, &self.0.groups[&slot])? {
            Live::Group(_, entries) => Ok(entries),
            _ => unreachable!(),
        }
    }
    pub fn drawing(&self) -> (&'a PassDesc, &'a PipelineDesc) {
        (
            self.0.pass.as_ref().expect("shared draw check"),
            self.0.pipeline.as_ref().expect("shared draw check"),
        )
    }
}

impl Validator<'_> {
    fn command<V: Validation>(&mut self, c: &Command) -> Result<(), String> {
        use Command::*;
        let in_pass = matches!(
            c,
            SetPipeline(..)
                | SetBindGroup(..)
                | SetVertexBuffer(..)
                | SetIndexBuffer(..)
                | SetViewport(..)
                | SetScissor(..)
                | Draw(..)
                | DrawIndexed(..)
                | DrawIndirect(..)
                | DrawIndexedIndirect(..)
                | EndRenderPass
        );
        require(
            in_pass == self.pass.is_some(),
            "pass ordering; fix: place pass commands between BeginRenderPass and EndRenderPass",
        )?;
        match c {
            CreateBuffer(h, d) => {
                require(
                    d.size > 0 && d.usage.0 != 0 && d.usage.0 & !127 == 0,
                    "invalid buffer descriptor; fix: supply size and supported usages",
                )?;
                self.table.add(Kind::Buffer, h, Live::Buffer(d.clone()))?;
            }
            CreateTexture(h, d) | CreateMipTexture(h, d, _) => {
                let levels = match c {
                    CreateMipTexture(_, _, levels) => *levels,
                    _ => 1,
                };
                require(
                    d.size.width > 0 && d.size.height > 0 && d.usage.0 != 0 && d.usage.0 & !31 == 0,
                    "invalid texture descriptor; fix: supply size and supported usages",
                )?;
                #[cfg(not(target_arch = "wasm32"))]
                self.samples::<V>(d.samples)?;
                if d.layers > 0 {
                    require(
                        d.samples == SampleCount::One
                            && d.format != Format::Depth32Float
                            && !d.usage.contains(TextureUsage::RENDER_ATTACHMENT)
                            && !d.usage.contains(TextureUsage::TRANSIENT),
                        "array texture; fix: make an array a sampled single-sample colour texture",
                    )?;
                }
                if d.usage.contains(TextureUsage::TRANSIENT) {
                    require(
                        self.table
                            .capabilities
                            .contains(Capabilities::TRANSIENT_ATTACHMENTS),
                        "ungranted TransientAttachments; fix: request the capability",
                    )?;
                }
                require(
                    levels > 0
                        && levels <= u32::BITS - d.size.width.max(d.size.height).leading_zeros()
                        && (levels == 1 || d.samples == SampleCount::One),
                    "texture mip count; fix: supply one level through the full single-sample mip chain",
                )?;
                self.table
                    .add(Kind::Texture, h, Live::Texture(d.clone(), levels))?;
            }
            CreateTextureView(h, t) => {
                self.table.texture(t)?;
                self.table.add(Kind::TextureView, h, Live::View(*t))?;
            }
            CreateSampler(h, _) => self.table.add(Kind::Sampler, h, Live::Sampler)?,
            CreateShaderModule(h, source, requires) => {
                require(
                    self.table.capabilities.contains(*requires),
                    "ungranted shader capability; fix: request required capabilities",
                )?;
                text(self.frame, *source)?;
                self.table.add(Kind::ShaderModule, h, Live::Shader)?;
            }
            #[cfg(not(target_arch = "wasm32"))]
            CreateBakedShaderModule(h, _, requires) => {
                require(V::NATIVE, "baked shader module requires a native executor")?;
                require(
                    self.table.capabilities.contains(*requires),
                    "ungranted shader capability; fix: request required capabilities",
                )?;
                self.table.add(Kind::ShaderModule, h, Live::Shader)?;
            }
            CreateBindGroupLayout(h, entries) => {
                let keys: BTreeSet<_> = entries.iter().map(|e| e.binding).collect();
                require(
                    keys.len() == entries.len(),
                    "duplicate binding; fix: use distinct binding numbers",
                )?;
                self.table
                    .add(Kind::BindGroupLayout, h, Live::Layout(entries.clone()))?;
            }
            CreateBindGroup(h, layout, entries) => {
                let Live::Layout(expected) = self.table.get(Kind::BindGroupLayout, layout)? else {
                    unreachable!()
                };
                require(
                    expected.len() == entries.len(),
                    "binding count; fix: supply each declared binding",
                )?;
                let mut seen = BTreeSet::new();
                for e in entries {
                    require(
                        seen.insert(e.binding),
                        "duplicate binding; fix: supply each binding once",
                    )?;
                    let kind = &expected
                        .iter()
                        .find(|x| x.binding == e.binding)
                        .ok_or("unknown binding; fix: match the layout")?
                        .kind;
                    match (&e.resource, kind) {
                        (
                            BindingResource::Buffer(b, o, s),
                            BindingKind::Uniform | BindingKind::StorageRead,
                        ) => {
                            require(*s > 0, "empty binding; fix: supply a positive buffer size")?;
                            self.table.buffer(
                                b,
                                if *kind == BindingKind::Uniform {
                                    BufferUsage::UNIFORM
                                } else {
                                    BufferUsage::STORAGE
                                },
                                *o,
                                *s,
                            )?;
                        }
                        (
                            BindingResource::Texture(v),
                            BindingKind::Texture
                            | BindingKind::DepthTexture
                            | BindingKind::TextureArray,
                        ) => {
                            let t = self.table.view(v)?;
                            let d = self.table.texture(&t)?;
                            require(
                                d.usage.contains(TextureUsage::TEXTURE_BINDING),
                                "texture binding usage; fix: declare TEXTURE_BINDING",
                            )?;
                            self.table.layer(
                                (d.layers > 0) == (*kind == BindingKind::TextureArray),
                                "texture dimension; fix: bind an array view where the layout declares TextureArray and a plain view elsewhere",
                            )?;
                        }
                        (
                            BindingResource::Sampler(s),
                            BindingKind::Sampler | BindingKind::ComparisonSampler,
                        ) => {
                            self.table.get(Kind::Sampler, s)?;
                        }
                        _ => return Err("binding type; fix: match the declared kind".into()),
                    }
                }
                self.table
                    .add(Kind::BindGroup, h, Live::Group(*layout, entries.clone()))?;
            }
            CreatePipelineLayout(h, groups) => {
                for g in groups {
                    self.table.get(Kind::BindGroupLayout, g)?;
                }
                self.table.add(
                    Kind::PipelineLayout,
                    h,
                    Live::PipelineLayout(groups.clone()),
                )?;
            }
            CreateRenderPipeline(h, d) => {
                #[cfg(not(target_arch = "wasm32"))]
                self.samples::<V>(d.samples)?;
                self.table.get(Kind::PipelineLayout, &d.layout)?;
                self.table.get(Kind::ShaderModule, &d.shader)?;
                text(self.frame, d.vertex_entry)?;
                if let Some(entry) = d.fragment_entry {
                    text(self.frame, entry)?;
                }
                require(
                    d.fragment_entry.is_some() || (d.targets.is_empty() && d.depth.is_some()),
                    "fragment stage absent; fix: supply a fragment entry or a depth-only pipeline",
                )?;
                require(
                    d.strip_index.is_none()
                        || matches!(d.topology, Topology::LineStrip | Topology::TriangleStrip),
                    "strip index on list topology; fix: omit strip_index or use a strip topology",
                )?;
                require(
                    d.targets
                        .iter()
                        .all(|t| t.format != Format::Depth32Float && t.write_mask & !15 == 0),
                    "invalid color format or mask; fix: use a listed color format",
                )?;
                if let Some(depth) = &d.depth {
                    require(
                        depth.bias_slope.value().is_finite(),
                        "nonfinite depth bias; fix: supply a finite slope bias",
                    )?;
                    require(
                        depth.format == Format::Depth32Float
                            && depth.stencil == StencilState::default(),
                        "invalid depth/stencil format; fix: use Depth32Float with stencil disabled",
                    )?;
                }
                self.table
                    .add(Kind::RenderPipeline, h, Live::Pipeline(d.clone()))?;
            }
            Destroy(kind, h) => {
                self.table.get(*kind, h)?;
                let key = (*kind as u32, h.index);
                self.table.changes.entries.insert(key, None);
            }
            WriteBuffer {
                buffer: h,
                offset,
                bytes,
            } => {
                let data = arena(self.frame, *bytes)?;
                require(
                    offset % 4 == 0 && data.len() % 4 == 0,
                    "buffer write alignment; fix: align offset and length to four bytes",
                )?;
                self.table
                    .buffer(h, BufferUsage::COPY_DST, *offset, data.len() as u64)?;
            }
            WriteTexture(h, region, bytes, pitch, layer)
            | WriteTextureMip(h, region, bytes, pitch, layer, _) => {
                let mip = match c {
                    WriteTextureMip(_, _, _, _, _, mip) => *mip,
                    _ => 0,
                };
                let data = arena(self.frame, *bytes)?;
                let d = self.table.texture(h)?;
                let levels = match self.table.get(Kind::Texture, h)? {
                    Live::Texture(_, levels) => *levels,
                    _ => unreachable!(),
                };
                require(
                    mip < levels,
                    "texture mip level; fix: write an allocated level",
                )?;
                self.table.layer(
                    *layer < d.layers.max(1),
                    "texture write layer; fix: write a layer below the texture's count",
                )?;
                require(
                    d.usage.contains(TextureUsage::COPY_DST)
                        && d.samples == SampleCount::One
                        && d.format != Format::Depth32Float,
                    "texture write usage; fix: use a single sample color COPY_DST texture",
                )?;
                require(
                    region.width > 0
                        && region.height > 0
                        && region
                            .x
                            .checked_add(region.width)
                            .is_some_and(|e| e <= (d.size.width >> mip).max(1))
                        && region
                            .y
                            .checked_add(region.height)
                            .is_some_and(|e| e <= (d.size.height >> mip).max(1)),
                    "texture write bounds; fix: keep region inside texture",
                )?;
                let row = region.width as u64 * d.format.bytes_per_pixel() as u64;
                require(
                    *pitch as u64 >= row
                        && data.len() as u64 >= (*pitch as u64) * (region.height as u64 - 1) + row,
                    "texture byte layout; fix: supply complete rows",
                )?;
            }
            BeginRenderPass(p) => {
                let mut writes = BTreeSet::new();
                let mut extent = None;
                for (v, depth) in p
                    .colors
                    .iter()
                    .map(|a| (&a.view, false))
                    .chain(p.depth.iter().map(|a| (&a.view, true)))
                {
                    let h = self.table.view(v)?;
                    let d = self.table.texture(&h)?;
                    require(
                        writes.insert(h.index),
                        "duplicate attachment; fix: attach a texture once",
                    )?;
                    require(
                        d.usage.contains(TextureUsage::RENDER_ATTACHMENT)
                            && (d.format == Format::Depth32Float) == depth,
                        "attachment format or usage; fix: use the declared color/depth attachment format",
                    )?;
                    let shape = (d.size, d.samples);
                    if let Some(e) = extent {
                        require(
                            e == shape,
                            "attachment sizes; fix: match dimensions and samples",
                        )?;
                    }
                    extent = Some(shape);
                }
                for a in &p.colors {
                    if let Some(resolve) = a.resolve {
                        let target = self.table.view(&resolve)?;
                        let to = self.table.texture(&target)?;
                        let source = self.table.view(&a.view)?;
                        let from = self.table.texture(&source)?;
                        #[cfg(not(target_arch = "wasm32"))]
                        let two = V::NATIVE
                            && self
                                .table
                                .capabilities
                                .contains(Capabilities::SAMPLE_COUNT_TWO);
                        #[cfg(target_arch = "wasm32")]
                        let two = false;
                        let multisampled = from.samples == SampleCount::Four;
                        #[cfg(not(target_arch = "wasm32"))]
                        let multisampled =
                            multisampled || (two && from.samples == SampleCount::Two);
                        require(
                            multisampled
                                && to.samples == SampleCount::One
                                && from.size == to.size
                                && from.format == to.format
                                && to.usage.contains(TextureUsage::RENDER_ATTACHMENT),
                            if two {
                                "resolve format, size or samples; fix: resolve two or four samples into a matching single-sample attachment"
                            } else {
                                "resolve format, size or samples; fix: resolve four samples into a matching single-sample attachment"
                            },
                        )?;
                        require(
                            writes.insert(target.index),
                            "duplicate resolve attachment; fix: resolve to a distinct texture",
                        )?;
                    }
                }
                for h in &p.reads {
                    let d = self.table.texture(h)?;
                    require(
                        d.usage.contains(TextureUsage::TEXTURE_BINDING),
                        "sampled texture usage; fix: declare TEXTURE_BINDING",
                    )?;
                    require(
                        !writes.contains(&h.index),
                        "pass samples what it writes; fix: use separate input and attachment textures",
                    )?;
                }
                for a in &p.colors {
                    if let ColorLoad::Clear(values) = a.load {
                        require(
                            values.iter().all(|x| x.value().is_finite()),
                            "nonfinite clear; fix: supply finite colors",
                        )?;
                    }
                }
                if let Some(DepthAttachment {
                    load: DepthLoad::Clear(v),
                    ..
                }) = &p.depth
                {
                    require(
                        (0.0..=1.0).contains(&v.value()),
                        "invalid depth clear; fix: clear reversed depth to zero",
                    )?;
                }
                self.pass = Some(p.clone());
                self.pipeline = None;
                self.groups.clear();
                self.vertices.clear();
                self.indexed = None;
            }
            SetPipeline(h) => {
                let Live::Pipeline(d) = self.table.get(Kind::RenderPipeline, h)? else {
                    unreachable!()
                };
                self.pipeline = Some(d.clone());
            }
            SetBindGroup(slot, h) => {
                self.table.get(Kind::BindGroup, h)?;
                self.groups.insert(*slot, *h);
            }
            SetVertexBuffer(slot, h, o, s) => {
                self.table.buffer(h, BufferUsage::VERTEX, *o, *s)?;
                require(
                    *s > 0 && o % 4 == 0,
                    "vertex buffer range; fix: supply aligned nonempty range",
                )?;
                self.vertices.insert(*slot);
            }
            SetIndexBuffer(h, f, o, s) => {
                self.table.buffer(h, BufferUsage::INDEX, *o, *s)?;
                let align = if *f == IndexFormat::Uint16 { 2 } else { 4 };
                require(
                    *s > 0 && o % align == 0 && s % align == 0,
                    "index alignment; fix: align to index format",
                )?;
                self.indexed = Some(*f);
            }
            SetViewport(v) => {
                require(
                    [v.x, v.y, v.width, v.height, v.min_depth, v.max_depth]
                        .iter()
                        .all(|x| x.value().is_finite())
                        && v.width.value() > 0.
                        && v.height.value() > 0.
                        && (0.0..=1.0).contains(&v.min_depth.value())
                        && (v.min_depth.value()..=1.0).contains(&v.max_depth.value()),
                    "invalid viewport; fix: supply finite positive bounds and ordered depth",
                )?;
            }
            SetScissor(r) => {
                require(
                    r.width > 0 && r.height > 0,
                    "empty scissor; fix: supply nonempty rectangle",
                )?;
            }
            Draw(a, b) | DrawIndexed(a, _, b) => {
                self.draw(matches!(c, DrawIndexed(..)))?;
                require(
                    a.start <= a.end && b.start <= b.end,
                    "draw range reversed; fix: order each span",
                )?;
            }
            DrawIndirect(h, o) | DrawIndexedIndirect(h, o) => {
                let indexed = matches!(c, DrawIndexedIndirect(..));
                self.draw(indexed)?;
                self.table
                    .buffer(h, BufferUsage::INDIRECT, *o, if indexed { 20 } else { 16 })?;
                require(
                    o % 4 == 0,
                    "indirect alignment; fix: align arguments to four bytes",
                )?;
                require(
                    self.table
                        .capabilities
                        .contains(Capabilities::INDIRECT_FIRST_INSTANCE),
                    "ungranted IndirectFirstInstance; fix: request capability for unchecked indirect arguments",
                )?;
            }
            EndRenderPass => self.pass = None,
            ReadTexture {
                texture: h,
                into: _,
            } => {
                let d = self.table.texture(h)?;
                require(
                    d.usage.contains(TextureUsage::COPY_SRC)
                        && d.samples == SampleCount::One
                        && d.layers == 0,
                    "readback usage; fix: use a single sample COPY_SRC texture that is no array",
                )?;
            }
            Present { target } => {
                let h = match target {
                    PresentTarget::Surface { texture: h, .. } | PresentTarget::SharedTexture(h) => {
                        h
                    }
                    PresentTarget::CompletedImage(i) => &i.texture,
                };
                let d = self.table.texture(h)?;
                require(
                    d.format != Format::Depth32Float
                        && d.samples == SampleCount::One
                        && d.layers == 0,
                    "present format; fix: present a single sample color texture that is no array",
                )?;
                match target {
                    PresentTarget::Surface { surface, .. } => {
                        require(
                            self.table.surfaces.contains(surface),
                            &format!(
                                "surface {} is not attached; fix: attach surface {} before presenting",
                                surface.0, surface.0
                            ),
                        )?;
                        require(
                            d.usage.contains(TextureUsage::RENDER_ATTACHMENT),
                            "surface usage; fix: declare RENDER_ATTACHMENT",
                        )?;
                    }
                    PresentTarget::SharedTexture(_) => require(
                        d.usage.contains(TextureUsage::TEXTURE_BINDING),
                        "shared texture usage; fix: declare TEXTURE_BINDING",
                    )?,
                    PresentTarget::CompletedImage(i) => require(
                        self.table.adapter.as_ref() == Some(&i.adapter)
                            && i.generation == self.table.generation
                            && i.format == d.format
                            && i.size == d.size
                            && i.producer_completion > 0
                            && i.consumer_release >= i.producer_completion,
                        "completed image contract; fix: match adapter/generation/format/size and ordered completion/release tokens",
                    )?,
                }
            }
        }
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn samples<V: Validation>(&self, samples: SampleCount) -> Result<(), String> {
        if samples == SampleCount::Two {
            require(
                V::NATIVE
                    && self
                        .table
                        .capabilities
                        .contains(Capabilities::SAMPLE_COUNT_TWO),
                "ungranted SampleCountTwo; fix: request the capability or use one or four samples",
            )?;
        }
        Ok(())
    }
    fn draw(&self, indexed: bool) -> Result<(), String> {
        let d = self
            .pipeline
            .as_ref()
            .ok_or("draw with no pipeline; fix: SetPipeline before drawing")?;
        require(
            !indexed || self.indexed.is_some(),
            "draw with no index buffer; fix: SetIndexBuffer",
        )?;
        if indexed && matches!(d.topology, Topology::LineStrip | Topology::TriangleStrip) {
            require(
                d.strip_index.is_some() && d.strip_index == self.indexed,
                "strip index missing or mismatched; fix: declare the bound index format in strip_index",
            )?;
        }
        require(
            indexed || d.strip_index.is_none(),
            "strip index on nonindexed draw; fix: omit strip_index or use DrawIndexed",
        )?;
        for slot in 0..d.vertices.len() {
            require(
                self.vertices.contains(&(slot as u32)),
                "draw with missing vertex buffer; fix: bind every vertex layout",
            )?;
        }
        let Live::PipelineLayout(layouts) = self.table.get(Kind::PipelineLayout, &d.layout)? else {
            unreachable!()
        };
        let pass = self
            .pass
            .as_ref()
            .ok_or("draw outside pass; fix: begin pass")?;
        for (slot, expected) in layouts.iter().enumerate() {
            let group = self
                .groups
                .get(&(slot as u32))
                .ok_or("missing bind group; fix: bind every pipeline group")?;
            let Live::Group(layout, entries) = self.table.get(Kind::BindGroup, group)? else {
                unreachable!()
            };
            require(
                layout == expected,
                "bind group layout mismatch; fix: use pipeline's layout",
            )?;
            for entry in entries {
                match &entry.resource {
                    BindingResource::Buffer(h, o, s) => {
                        self.table.buffer(h, BufferUsage(0), *o, *s)?
                    }
                    BindingResource::Sampler(h) => {
                        self.table.get(Kind::Sampler, h)?;
                    }
                    BindingResource::Texture(v) => {
                        let t = self.table.view(v)?;
                        require(
                            pass.reads.contains(&t),
                            "undeclared sampled texture; fix: add texture to pass reads",
                        )?;
                    }
                }
            }
        }
        require(
            pass.colors.len() == d.targets.len(),
            "pipeline target count; fix: match attachments",
        )?;
        for (a, t) in pass.colors.iter().zip(&d.targets) {
            let h = self.table.view(&a.view)?;
            let texture = self.table.texture(&h)?;
            require(
                texture.format == t.format && texture.samples == d.samples,
                "pipeline attachment mismatch; fix: match formats and samples",
            )?;
        }
        require(
            pass.depth.is_some() == d.depth.is_some(),
            "pipeline depth mismatch; fix: match depth attachment",
        )?;
        Ok(())
    }
}
#[cfg(test)]
#[path = "validation_tests.rs"]
mod tests;
