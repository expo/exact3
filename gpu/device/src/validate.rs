mod commands;
mod table;
pub(crate) use table::{Live, TableView};
pub use table::{ResourceChanges, ResourceTable};

use crate::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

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
        pass_extent: None,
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
    pub(crate) pass_extent: Option<Size>,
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
    pub fn attachment_size(&self, view: &Handle<TextureView>) -> Result<Size, String> {
        let (tex, base_mip, _) = self.0.table.view_mip(view)?;
        let d = self.texture(&tex)?;
        Ok(Size {
            width: (d.size.width >> base_mip).max(1),
            height: (d.size.height >> base_mip).max(1),
        })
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
    pub fn compute_group(&self, slot: u32) -> Result<&'a [Binding], String> {
        match self
            .0
            .table
            .get(Kind::BindGroup, &self.0.compute_groups[&slot])?
        {
            Live::Group(_, entries) => Ok(entries),
            _ => unreachable!(),
        }
    }
    pub fn view_mip(
        &self,
        view: &Handle<TextureView>,
    ) -> Result<(Handle<Texture>, u32, u32), String> {
        self.0.table.view_mip(view)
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
            CreateTexture(h, d) => self.create_texture::<V>(h, d, 1)?,
            CreateMipTexture(h, d, levels) => self.create_texture::<V>(h, d, *levels)?,
            CreateTextureView(h, t) => {
                let (_, levels) = self.table.texture_levels(t)?;
                self.table
                    .add(Kind::TextureView, h, Live::View(*t, 0, levels, false))?;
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
            CreateBindGroup(h, layout, entries) => self.create_bind_group(h, layout, entries)?,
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
            CreateRenderPipeline(h, d) => self.create_render_pipeline::<V>(h, d)?,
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
            WriteTexture(h, region, bytes, pitch, layer) => {
                self.write_texture(h, region, *bytes, *pitch, *layer, 0)?;
            }
            WriteTextureMip(h, region, bytes, pitch, layer, mip) => {
                self.write_texture(h, region, *bytes, *pitch, *layer, *mip)?;
            }
            BeginRenderPass(p) => self.begin_render_pass::<V>(p)?,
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
                if let Some(size) = self.pass_extent {
                    require(
                        r.x.checked_add(r.width).is_some_and(|e| e <= size.width)
                            && r.y.checked_add(r.height).is_some_and(|e| e <= size.height),
                        "scissor exceeds attachment bounds; fix: clip scissor to attachment mip extent",
                    )?;
                }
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
                self.pass_extent = None;
                self.pass_reads.clear();
            }
            CopyTexture {
                source,
                region: r,
                target,
                x,
                y,
            } => self.copy_texture(source, r, target, *x, *y)?,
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
            Present { target } => self.present(target)?,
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
