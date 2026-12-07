use crate::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Live {
    Buffer(BufferDesc),
    Texture(TextureDesc, u32),
    View(Handle<Texture>, u32, u32),
    Sampler,
    Shader,
    /// The kinds by binding number, and the entries as declared.
    Layout(BTreeMap<u32, BindingKind>, Vec<BindingLayout>),
    Group(Handle<BindGroupLayout>, Vec<Binding>),
    PipelineLayout(Vec<Handle<BindGroupLayout>>),
    Pipeline(Arc<PipelineDesc>),
    ComputePipeline(Arc<ComputePipelineDesc>),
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
    #[cfg(debug_assertions)]
    kept: std::cell::Cell<u64>,
}
impl ResourceChanges {
    /// Development-only count of the metadata entries the frame's checks read or copied,
    /// excluding tree key comparisons. A draw or a bind that a run answers counts the
    /// entries its answer read.
    #[cfg(debug_assertions)]
    pub fn entries_visited(&self) -> u64 {
        self.visited.get()
    }
    /// Development-only: of those, the entries a run's answer stood for, read once.
    #[cfg(debug_assertions)]
    pub fn entries_kept(&self) -> u64 {
        self.kept.get()
    }
}
/// The same commit and, in development, the same count of entries visited.
impl PartialEq for ResourceChanges {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(debug_assertions)]
        if self.visited != other.visited {
            return false;
        }
        self.generation == other.generation && self.entries == other.entries
    }
}
pub(crate) struct TableView<'a> {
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
    /// The entries visited so far, where they are counted.
    fn visited(&self) -> u64 {
        #[cfg(debug_assertions)]
        return self.changes.visited.get();
        #[cfg(not(debug_assertions))]
        0
    }
    /// Counts the entries a run's answer read, which nothing reads again.
    fn keep(&self, _entries: u64) {
        #[cfg(debug_assertions)]
        {
            self.changes
                .visited
                .set(self.changes.visited.get() + _entries);
            self.changes.kept.set(self.changes.kept.get() + _entries);
        }
    }
    pub(crate) fn get<K>(&self, kind: Kind, h: &Handle<K>) -> Result<&Live, String> {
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
    pub(crate) fn add<K>(&mut self, kind: Kind, h: &Handle<K>, value: Live) -> Result<(), String> {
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
    pub(crate) fn texture(&self, h: &Handle<Texture>) -> Result<&TextureDesc, String> {
        match self.get(Kind::Texture, h)? {
            Live::Texture(d, _) => Ok(d),
            _ => unreachable!(),
        }
    }
    pub(crate) fn texture_levels(
        &self,
        h: &Handle<Texture>,
    ) -> Result<(&TextureDesc, u32), String> {
        match self.get(Kind::Texture, h)? {
            Live::Texture(d, levels) => Ok((d, *levels)),
            _ => unreachable!(),
        }
    }
    pub(crate) fn view(&self, h: &Handle<TextureView>) -> Result<Handle<Texture>, String> {
        self.view_mip(h).map(|(t, _, _)| t)
    }
    pub(crate) fn view_mip(
        &self,
        h: &Handle<TextureView>,
    ) -> Result<(Handle<Texture>, u32, u32), String> {
        match self.get(Kind::TextureView, h)? {
            Live::View(t, base, count) => {
                self.texture(t)?;
                Ok((*t, *base, *count))
            }
            _ => unreachable!(),
        }
    }
    pub(crate) fn buffer(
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
pub(crate) fn text(frame: &Frame, range: ByteRange) -> Result<&str, String> {
    std::str::from_utf8(arena(frame, range)?)
        .map_err(|_| "invalid UTF-8; fix: supply WGSL text".into())
}
pub(crate) fn require(yes: bool, reason: &str) -> Result<(), String> {
    if yes { Ok(()) } else { Err(reason.into()) }
}
/// Identifies resource creations for staging; other commands have no new object.
pub fn create_key(c: &Command) -> Option<(Kind, u32)> {
    use Command::*;
    Some(match c {
        CreateBuffer(h, _) => (Kind::Buffer, h.index),
        CreateTexture(h, _) | CreateMipTexture(h, _, _) => (Kind::Texture, h.index),
        CreateTextureView(h, _) | CreateTextureViewMip { handle: h, .. } => {
            (Kind::TextureView, h.index)
        }
        CreateSampler(h, _) | CreateAnisotropicSampler(h, _, _) => (Kind::Sampler, h.index),
        CreateShaderModule(h, _, _) => (Kind::ShaderModule, h.index),
        #[cfg(not(target_arch = "wasm32"))]
        CreateBakedShaderModule(h, _, _) => (Kind::ShaderModule, h.index),
        CreateBindGroupLayout(h, _) => (Kind::BindGroupLayout, h.index),
        CreateBindGroup(h, _, _) => (Kind::BindGroup, h.index),
        CreatePipelineLayout(h, _) => (Kind::PipelineLayout, h.index),
        CreateRenderPipeline(h, _) => (Kind::RenderPipeline, h.index),
        CreateComputePipeline(h, _) => (Kind::ComputePipeline, h.index),
        _ => return None,
    })
}
pub(crate) fn check_sampler(d: &SamplerDesc, anisotropy: u8) -> Result<(), String> {
    require(
        (1..=16).contains(&anisotropy),
        "sampler anisotropy; fix: use 1..=16",
    )?;
    require(
        anisotropy == 1
            || (d.min == Filter::Linear && d.mag == Filter::Linear && d.mipmap == Filter::Linear),
        "anisotropic filter; fix: use linear min, mag, and mipmap filters",
    )
}
/// Pure and transactional: returns only this frame's changes, or its first indexed refusal.
/// A rejected frame changes no resources. Pass reads include textures reached through bind groups.
pub fn validate(frame: &Frame, table: &ResourceTable) -> Result<ResourceChanges, Refusal> {
    let answer = validate_inner(
        frame,
        table,
        #[cfg(test)]
        false,
        #[cfg(test)]
        false,
    );
    #[cfg(test)]
    kept::held_to_the_whole_check(frame, table, &answer);
    answer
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
        Seeds {
            clone_retained,
            skip_bounds,
            stale: None,
        },
    )
}
/// What a seeded validator does wrong.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
struct Seeds {
    clone_retained: bool,
    skip_bounds: bool,
    /// Keeps what a run answered across this change.
    stale: Option<Changed>,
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
        Seeds::default(),
    )
}

/// `validate_native` with every draw and every bind checked whole, as if no run had answered
/// one. An executor's tests hold each frame's answer to it; a product has no use for it.
#[cfg(not(target_arch = "wasm32"))]
pub fn validate_native_whole(
    frame: &Frame,
    table: &ResourceTable,
    check: impl FnMut(&Command, ValidationView<'_, '_>) -> Result<(), String>,
) -> Result<ResourceChanges, Refusal> {
    validate_with(
        frame,
        table,
        &mut Whole(Native(check)),
        #[cfg(test)]
        Seeds::default(),
    )
}

/// `validate` with every draw and every bind checked whole, as if no run had answered one.
/// Tests hold each frame's answer to it; a product has no use for it.
#[cfg(any(test, not(target_arch = "wasm32")))]
pub fn validate_whole(frame: &Frame, table: &ResourceTable) -> Result<ResourceChanges, Refusal> {
    validate_with(
        frame,
        table,
        &mut Whole(Portable),
        #[cfg(test)]
        Seeds::default(),
    )
}

trait Validation {
    const NATIVE: bool;
    /// Whether a run of draws is answered once (`Validator::run`).
    const RUNS: bool = true;
    fn check(&mut self, command: &Command, view: ValidationView<'_, '_>) -> Result<(), String>;
}
/// The same checks with nothing kept from one draw or bind to the next.
#[cfg(any(test, not(target_arch = "wasm32")))]
struct Whole<V>(V);
#[cfg(any(test, not(target_arch = "wasm32")))]
impl<V: Validation> Validation for Whole<V> {
    const NATIVE: bool = V::NATIVE;
    const RUNS: bool = false;
    fn check(&mut self, command: &Command, view: ValidationView<'_, '_>) -> Result<(), String> {
        self.0.check(command, view)
    }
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
    #[cfg(test)] seeds: Seeds,
) -> Result<ResourceChanges, Refusal> {
    let view = TableView {
        base: table,
        changes: ResourceChanges {
            generation: table.generation,
            entries: BTreeMap::new(),
            #[cfg(debug_assertions)]
            visited: std::cell::Cell::new(0),
            #[cfg(debug_assertions)]
            kept: std::cell::Cell::new(0),
        },
        #[cfg(test)]
        skip_bounds: seeds.skip_bounds,
    };
    #[cfg(test)]
    if seeds.clone_retained {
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
        pass_reads: BTreeSet::new(),
        pipeline: None,
        groups: BTreeMap::new(),
        vertices: BTreeSet::new(),
        indexed: None,
        constant: false,
        run: [None; 2],
        compute_pass: None,
        compute_reads: BTreeSet::new(),
        compute_writes: BTreeSet::new(),
        compute_pipeline: None,
        compute_groups: BTreeMap::new(),
        #[cfg(test)]
        stale: seeds.stale,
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
    if v.compute_pass.is_some() {
        return Err(Refusal {
            command_index: frame.commands.len() as u32,
            reason: "unclosed compute pass; fix: append EndComputePass".into(),
        });
    }
    Ok(v.table.changes)
}
pub(crate) struct Validator<'a> {
    pub(crate) table: TableView<'a>,
    pub(crate) frame: &'a Frame,
    pass: Option<&'a PassDesc>,
    pass_reads: BTreeSet<Handle<Texture>>,
    pipeline: Option<(Handle<RenderPipeline>, Arc<PipelineDesc>)>,
    groups: BTreeMap<u32, Handle<BindGroup>>,
    vertices: BTreeSet<u32>,
    indexed: Option<IndexFormat>,
    /// Whether this pass has set its blend constant; a pass begins with none.
    constant: bool,
    run: [Option<u64>; 2],
    pub(crate) compute_pass: Option<&'a ComputePassDesc>,
    pub(crate) compute_reads: BTreeSet<(Handle<Texture>, u32)>,
    pub(crate) compute_writes: BTreeSet<(Handle<Texture>, u32)>,
    pub(crate) compute_pipeline: Option<Arc<ComputePipelineDesc>>,
    pub(crate) compute_groups: BTreeMap<u32, Handle<BindGroup>>,
    #[cfg(test)]
    stale: Option<Changed>,
}
/// What a command changed of the state `draw` reads.
#[derive(Clone, Copy, PartialEq)]
enum Changed {
    Pass,
    Pipeline,
    Group,
    Index,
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
            Live::Layout(_, declared) => Ok(declared),
            _ => unreachable!(),
        }
    }
    pub fn group(&self, slot: u32) -> Result<&'a [Binding], String> {
        match self.0.table.get(Kind::BindGroup, &self.0.groups[&slot])? {
            Live::Group(_, entries) => Ok(entries),
            _ => unreachable!(),
        }
    }
    #[inline]
    pub fn drawing(&self) -> (&'a PassDesc, &'a PipelineDesc) {
        (
            self.0.pass.expect("shared draw check"),
            &self.0.pipeline.as_ref().expect("shared draw check").1,
        )
    }
}

impl<'a> Validator<'a> {
    fn command<V: Validation>(&mut self, c: &'a Command) -> Result<(), String> {
        use Command::*;
        let in_pass = matches!(
            c,
            SetPipeline(..)
                | SetBindGroup(..)
                | SetVertexBuffer(..)
                | SetIndexBuffer(..)
                | SetViewport(..)
                | SetScissor(..)
                | SetBlendConstant(..)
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
        self.check_compute_ordering(c)?;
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
                    d.size.width > 0 && d.size.height > 0 && d.usage.0 != 0 && d.usage.0 & !63 == 0,
                    "invalid texture descriptor; fix: supply size and supported usages",
                )?;
                crate::validate_compute::validate_storage_texture_desc(d)?;
                #[cfg(not(target_arch = "wasm32"))]
                self.samples::<V>(d.samples)?;
                if let Some(cap) = d.format.required_capability() {
                    let (bw, bh) = d.format.block_size();
                    require(
                        self.table.capabilities.has(cap),
                        "ungranted compressed texture capability; fix: request the texture compression capability",
                    )?;
                    require(
                        d.samples == SampleCount::One
                            && !d.usage.contains(TextureUsage::RENDER_ATTACHMENT)
                            && !d.usage.contains(TextureUsage::STORAGE_BINDING)
                            && !d.usage.contains(TextureUsage::TRANSIENT)
                            && d.size.width.is_multiple_of(bw)
                            && d.size.height.is_multiple_of(bh),
                        "compressed texture descriptor; fix: use block-aligned single-sample sampled dimensions",
                    )?;
                }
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
                let (_, levels) = self.table.texture_levels(t)?;
                self.table
                    .add(Kind::TextureView, h, Live::View(*t, 0, levels))?;
            }
            CreateSampler(h, _) => {
                self.table.add(Kind::Sampler, h, Live::Sampler)?;
            }
            CreateAnisotropicSampler(h, d, anisotropy) => {
                check_sampler(d, *anisotropy)?;
                self.table.add(Kind::Sampler, h, Live::Sampler)?;
            }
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
                let mut layout = BTreeMap::new();
                for e in entries {
                    crate::validate_compute::validate_binding_layout_entry(e)?;
                    require(
                        layout.insert(e.binding, e.kind).is_none(),
                        "duplicate binding; fix: use distinct binding numbers",
                    )?;
                }
                self.table.add(
                    Kind::BindGroupLayout,
                    h,
                    Live::Layout(layout, entries.clone()),
                )?;
            }
            CreateBindGroup(h, layout, entries) => {
                let Live::Layout(expected, _) = self.table.get(Kind::BindGroupLayout, layout)?
                else {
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
                    let kind = expected
                        .get(&e.binding)
                        .ok_or("unknown binding; fix: match the layout")?;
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
                        _ => crate::validate_compute::validate_compute_binding(
                            &self.table,
                            &e.resource,
                            *kind,
                        )?,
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
                    d.targets.iter().all(|t| {
                        t.format != Format::Depth32Float
                            && !t.format.is_compressed()
                            && t.write_mask & !15 == 0
                    }),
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
                let desc = Live::Pipeline(Arc::new(d.clone()));
                self.table.add(Kind::RenderPipeline, h, desc)?;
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
                let mip_w = (d.size.width >> mip).max(1);
                let mip_h = (d.size.height >> mip).max(1);
                require(
                    region.width > 0
                        && region.height > 0
                        && region
                            .x
                            .checked_add(region.width)
                            .is_some_and(|e| e <= mip_w)
                        && region
                            .y
                            .checked_add(region.height)
                            .is_some_and(|e| e <= mip_h),
                    "texture write bounds; fix: keep region inside texture",
                )?;
                let (bw, bh) = d.format.block_size();
                if bw > 1 {
                    require(
                        region.x.is_multiple_of(bw)
                            && region.y.is_multiple_of(bh)
                            && (region.width.is_multiple_of(bw)
                                || region.x + region.width == mip_w)
                            && (region.height.is_multiple_of(bh)
                                || region.y + region.height == mip_h),
                        "compressed texture write alignment; fix: align region origin and interior extent to block size",
                    )?;
                }
                let row = d.format.row_bytes(region.width);
                let rows = u64::from(d.format.block_rows(region.height));
                require(
                    *pitch as u64 >= row && data.len() as u64 >= (*pitch as u64) * (rows - 1) + row,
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
                let mut reads = BTreeSet::new();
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
                    reads.insert(*h);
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
                self.pass = Some(p);
                self.pass_reads = reads;
                self.constant = false;
                self.pipeline = None;
                self.groups.clear();
                self.vertices.clear();
                self.indexed = None;
                self.forget(Changed::Pass);
            }
            SetPipeline(h) => {
                if V::RUNS && self.pipeline.as_ref().is_some_and(|(bound, _)| bound == h) {
                    self.table.keep(1);
                } else {
                    let Live::Pipeline(d) = self.table.get(Kind::RenderPipeline, h)? else {
                        unreachable!()
                    };
                    self.pipeline = Some((*h, d.clone()));
                    self.forget(Changed::Pipeline);
                }
            }
            SetBindGroup(slot, h) => {
                if V::RUNS && self.groups.get(slot) == Some(h) {
                    self.table.keep(1);
                } else {
                    self.table.get(Kind::BindGroup, h)?;
                    self.groups.insert(*slot, *h);
                    self.forget(Changed::Group);
                }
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
                if self.indexed.replace(*f) != Some(*f) {
                    self.forget(Changed::Index);
                }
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
            SetBlendConstant(k) => {
                require(
                    [k.red, k.green, k.blue, k.alpha]
                        .iter()
                        .all(|c| (0.0..=1.0).contains(&c.value())),
                    "invalid blend constant; fix: supply finite channels from 0 to 1",
                )?;
                self.constant = true;
            }
            Draw(a, b) | DrawIndexed(a, _, b) => {
                self.drawable::<V>(matches!(c, DrawIndexed(..)))?;
                require(
                    a.start <= a.end && b.start <= b.end,
                    "draw range reversed; fix: order each span",
                )?;
            }
            DrawIndirect(h, o) | DrawIndexedIndirect(h, o) => {
                let indexed = matches!(c, DrawIndexedIndirect(..));
                self.drawable::<V>(indexed)?;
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
            EndRenderPass => {
                self.pass = None;
                self.pass_reads.clear();
            }
            CopyTexture {
                source,
                region: r,
                target,
                x,
                y,
            } => {
                let (s, t) = (self.table.texture(source)?, self.table.texture(target)?);
                let plain = |d: &TextureDesc, usage| {
                    d.usage.contains(usage)
                        && !d.usage.contains(TextureUsage::TRANSIENT)
                        && d.samples == SampleCount::One
                        && d.layers == 0
                };
                require(
                    plain(s, TextureUsage::COPY_SRC) && plain(t, TextureUsage::COPY_DST),
                    "copy usage; fix: copy from a COPY_SRC to a COPY_DST single sample texture, neither an array nor transient",
                )?;
                require(
                    s.format == t.format && source.index != target.index,
                    "copy textures; fix: copy between two textures of one format",
                )?;
                let fits = |x: u32, y: u32, size: &Size| {
                    x.checked_add(r.width).is_some_and(|v| v <= size.width)
                        && y.checked_add(r.height).is_some_and(|v| v <= size.height)
                };
                require(
                    r.width > 0 && r.height > 0 && fits(r.x, r.y, &s.size) && fits(*x, *y, &t.size),
                    "copy region; fix: copy a nonempty region inside both textures",
                )?;
                // WebGPU copies a depth texture only whole.
                let whole = |x: u32, y: u32, size: &Size| {
                    x == 0 && y == 0 && r.width == size.width && r.height == size.height
                };
                require(
                    s.format != Format::Depth32Float
                        || (whole(r.x, r.y, &s.size) && whole(*x, *y, &t.size)),
                    "depth copy region; fix: copy the whole of a depth texture",
                )?;
                let (bw, bh) = s.format.block_size();
                if bw > 1 {
                    require(
                        r.x.is_multiple_of(bw)
                            && r.y.is_multiple_of(bh)
                            && x.is_multiple_of(bw)
                            && y.is_multiple_of(bh)
                            && r.width.is_multiple_of(bw)
                            && r.height.is_multiple_of(bh),
                        "compressed copy alignment; fix: align copy origins and extent to block size",
                    )?;
                }
            }
            ReadTexture {
                texture: h,
                into: _,
            } => {
                let d = self.table.texture(h)?;
                require(
                    d.usage.contains(TextureUsage::COPY_SRC)
                        && d.samples == SampleCount::One
                        && d.layers == 0
                        && !d.format.is_compressed(),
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
                    !matches!(
                        d.format,
                        Format::Depth32Float
                            | Format::R32Uint
                            | Format::R32Float
                            | Format::Rg16Float
                    ) && !d.format.is_compressed()
                        && d.samples == SampleCount::One
                        && d.layers == 0,
                    "present format; fix: present a single sample uncompressed color texture that is no array",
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
            CreateTextureViewMip { .. }
            | CreateComputePipeline(..)
            | BeginComputePass(..)
            | SetComputePipeline(..)
            | SetComputeBindGroup(..)
            | DispatchWorkgroups(..)
            | DispatchWorkgroupsIndirect(..)
            | EndComputePass
            | ReadBuffer { .. } => self.compute_command(c)?,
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
    /// Forgets what the bound state answered, at a command that changes what `draw` reads.
    fn forget(&mut self, _change: Changed) {
        #[cfg(test)]
        if self.stale == Some(_change) {
            return;
        }
        self.run = [None; 2];
    }
    /// A draw's answer from the bound state: the run's, or `draw`'s, which the run then keeps.
    fn drawable<V: Validation>(&mut self, indexed: bool) -> Result<(), String> {
        let kind = usize::from(indexed);
        if let Some(entries) = self.run[kind] {
            self.table.keep(entries);
            return Ok(());
        }
        let before = self.table.visited();
        self.draw(indexed)?;
        if V::RUNS {
            self.run[kind] = Some(self.table.visited() - before);
        }
        Ok(())
    }
    fn draw(&self, indexed: bool) -> Result<(), String> {
        let (_, d) = self
            .pipeline
            .as_ref()
            .ok_or("draw with no pipeline; fix: SetPipeline before drawing")?;
        require(
            !indexed || self.indexed.is_some(),
            "draw with no index buffer; fix: SetIndexBuffer",
        )?;
        require(
            self.constant
                || !d
                    .targets
                    .iter()
                    .any(|t| t.blend.as_ref().is_some_and(BlendState::reads_constant)),
            "blend constant unset; fix: SetBlendConstant in this pass before a draw whose blend reads it",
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
        let pass = self.pass.ok_or("draw outside pass; fix: begin pass")?;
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
                            self.pass_reads.contains(&t),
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
#[path = "kept_tests.rs"]
mod kept;
#[cfg(test)]
#[path = "run_tests.rs"]
mod runs;
#[cfg(test)]
#[path = "validation_tests.rs"]
mod tests;
