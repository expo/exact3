//! Compute pass, storage-binding, mip-view, and buffer-readback validation (LLP 1187.002).
use crate::validate::{Live, TableView, Validator, require, text};
use crate::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(crate) const MAX_WORKGROUPS_PER_DIM: u32 = 65_535;

pub(crate) fn is_storage_format(format: Format) -> bool {
    matches!(
        format,
        Format::Rgba16Float | Format::R32Float | Format::R32Uint | Format::Rgba8Unorm
    )
}

pub(crate) fn is_compute_only_binding(kind: BindingKind) -> bool {
    matches!(
        kind,
        BindingKind::StorageReadWrite
            | BindingKind::StorageTextureWriteRgba16Float
            | BindingKind::StorageTextureWriteR32Float
            | BindingKind::StorageTextureWriteRgba8Unorm
    )
}

pub(crate) fn storage_texture_format(kind: BindingKind) -> Option<Format> {
    match kind {
        BindingKind::StorageTextureWriteRgba16Float => Some(Format::Rgba16Float),
        BindingKind::StorageTextureWriteR32Float => Some(Format::R32Float),
        BindingKind::StorageTextureWriteRgba8Unorm => Some(Format::Rgba8Unorm),
        _ => None,
    }
}

pub(crate) fn validate_storage_texture_desc(d: &TextureDesc) -> Result<(), String> {
    if d.usage.contains(TextureUsage::STORAGE_BINDING) {
        require(
            d.samples == SampleCount::One
                && d.layers == 0
                && !d.usage.contains(TextureUsage::TRANSIENT)
                && is_storage_format(d.format),
            "storage texture descriptor; fix: use single-sample non-array non-transient Rgba16Float, R32Float, R32Uint or Rgba8Unorm",
        )?;
    }
    Ok(())
}

pub(crate) fn validate_binding_layout_entry(e: &BindingLayout) -> Result<(), String> {
    if is_compute_only_binding(e.kind) {
        require(
            e.visibility == Stages::Compute,
            "compute binding stage; fix: declare StorageReadWrite and StorageTextureWrite* in Stages::Compute",
        )?;
    }
    Ok(())
}

pub(crate) fn validate_compute_binding(
    table: &TableView<'_>,
    resource: &BindingResource,
    kind: BindingKind,
) -> Result<(), String> {
    match (resource, kind) {
        (BindingResource::Buffer(b, o, s), BindingKind::StorageReadWrite) => {
            require(
                *s >= 4 && *o % 4 == 0,
                "storage buffer binding; fix: supply size >= 4 and 4-byte aligned offset",
            )?;
            table.buffer(b, BufferUsage::STORAGE, *o, *s)?;
        }
        (BindingResource::Texture(v), k) if storage_texture_format(k).is_some() => {
            let want = storage_texture_format(k).unwrap();
            let (t, _base_mip, mip_count) = table.view_mip(v)?;
            let d = table.texture(&t)?;
            require(
                d.usage.contains(TextureUsage::STORAGE_BINDING)
                    && d.format == want
                    && d.samples == SampleCount::One
                    && d.layers == 0
                    && mip_count == 1,
                "storage texture binding; fix: bind a 1-mip view of a single-sample STORAGE_BINDING texture matching the declared format",
            )?;
        }
        (
            BindingResource::Texture(v),
            BindingKind::TextureUnfilterable | BindingKind::TextureUint,
        ) => {
            let (t, _, _) = table.view_mip(v)?;
            let d = table.texture(&t)?;
            require(
                d.usage.contains(TextureUsage::TEXTURE_BINDING) && d.layers == 0,
                "texture binding usage; fix: declare TEXTURE_BINDING on a plain texture",
            )?;
            if kind == BindingKind::TextureUint {
                require(
                    d.format == Format::R32Uint,
                    "uint texture format; fix: bind an R32Uint texture for TextureUint",
                )?;
            } else {
                require(
                    d.format != Format::R32Uint && d.format != Format::Depth32Float,
                    "unfilterable float texture format; fix: bind a float or normalized texture for TextureUnfilterable",
                )?;
            }
        }
        _ => return Err("binding type; fix: match the declared kind".into()),
    }
    Ok(())
}

pub(crate) fn is_compute_pass_command(c: &Command) -> bool {
    matches!(
        c,
        Command::SetComputePipeline(..)
            | Command::SetComputeBindGroup(..)
            | Command::DispatchWorkgroups(..)
            | Command::DispatchWorkgroupsIndirect(..)
            | Command::EndComputePass
    )
}

impl<'a> Validator<'a> {
    pub(crate) fn check_compute_ordering(&self, c: &Command) -> Result<(), String> {
        let in_compute = is_compute_pass_command(c);
        require(
            in_compute == self.compute_pass.is_some(),
            "compute pass ordering; fix: place compute pass commands between BeginComputePass and EndComputePass",
        )
    }

    pub(crate) fn compute_command(&mut self, c: &'a Command) -> Result<(), String> {
        use Command::*;
        match c {
            CreateTextureViewMip {
                handle,
                texture,
                base_mip,
                mip_count,
            } => {
                let (_, levels) = self.table.texture_levels(texture)?;
                require(
                    *mip_count > 0
                        && base_mip
                            .checked_add(*mip_count)
                            .is_some_and(|end| end <= levels),
                    "texture mip view range; fix: keep base_mip + mip_count within texture mip levels with mip_count >= 1",
                )?;
                self.table.add(
                    Kind::TextureView,
                    handle,
                    Live::View(*texture, *base_mip, *mip_count, true),
                )?;
            }
            CreateComputePipeline(h, d) => {
                self.table.get(Kind::PipelineLayout, &d.layout)?;
                self.table.get(Kind::ShaderModule, &d.shader)?;
                text(self.frame, d.entry)?;
                self.table.add(
                    Kind::ComputePipeline,
                    h,
                    Live::ComputePipeline(Arc::new(d.clone())),
                )?;
            }
            BeginComputePass(desc) => {
                let mut reads = BTreeSet::new();
                let mut writes = BTreeSet::new();
                for v in &desc.reads {
                    let (tex, base, count) = self.table.view_mip(v)?;
                    let td = self.table.texture(&tex)?;
                    require(
                        td.usage.contains(TextureUsage::TEXTURE_BINDING),
                        "compute pass read usage; fix: declare TEXTURE_BINDING on pass reads",
                    )?;
                    for mip in base..base + count {
                        reads.insert((tex, mip));
                    }
                }
                for v in &desc.writes {
                    let (tex, base, count) = self.table.view_mip(v)?;
                    let td = self.table.texture(&tex)?;
                    require(
                        td.usage.contains(TextureUsage::STORAGE_BINDING) && count == 1,
                        "compute pass write usage; fix: declare 1-mip STORAGE_BINDING views on pass writes",
                    )?;
                    require(
                        writes.insert((tex, base)),
                        "duplicate compute pass write; fix: list each written (texture, mip) once",
                    )?;
                    require(
                        !reads.contains(&(tex, base)),
                        "compute pass read/write hazard; fix: keep read and written (texture, mip) subresources disjoint",
                    )?;
                }
                self.compute_pass = Some(desc);
                self.compute_reads = reads;
                self.compute_writes = writes;
                self.compute_pipeline = None;
                self.compute_groups.clear();
            }
            SetComputePipeline(h) => {
                let Live::ComputePipeline(d) = self.table.get(Kind::ComputePipeline, h)? else {
                    unreachable!()
                };
                self.compute_pipeline = Some(Arc::clone(d));
            }
            SetComputeBindGroup(slot, h) => {
                let Live::Group(layout, entries) = self.table.get(Kind::BindGroup, h)? else {
                    unreachable!()
                };
                let Live::Layout(kinds, _) = self.table.get(Kind::BindGroupLayout, layout)? else {
                    unreachable!()
                };
                for e in entries {
                    if let BindingResource::Texture(v) = &e.resource {
                        let (tex, base, count) = self.table.view_mip(v)?;
                        let kind = kinds[&e.binding];
                        if storage_texture_format(kind).is_some() {
                            require(
                                self.compute_writes.contains(&(tex, base)),
                                "undeclared compute write texture; fix: list storage texture view in ComputePassDesc.writes",
                            )?;
                        } else {
                            for mip in base..base + count {
                                require(
                                    self.compute_reads.contains(&(tex, mip)),
                                    "undeclared compute read texture; fix: list sampled texture view in ComputePassDesc.reads",
                                )?;
                            }
                        }
                    }
                }
                self.compute_groups.insert(*slot, *h);
            }
            DispatchWorkgroups(x, y, z) => {
                self.validate_compute_dispatch(None)?;
                require(
                    *x > 0
                        && *y > 0
                        && *z > 0
                        && *x <= MAX_WORKGROUPS_PER_DIM
                        && *y <= MAX_WORKGROUPS_PER_DIM
                        && *z <= MAX_WORKGROUPS_PER_DIM,
                    "dispatch workgroups; fix: supply non-zero workgroup counts within 1..=65535",
                )?;
            }
            DispatchWorkgroupsIndirect(buf, offset) => {
                self.validate_compute_dispatch(Some(*buf))?;
                require(
                    *offset % 4 == 0,
                    "indirect dispatch alignment; fix: align offset to 4 bytes",
                )?;
                self.table.buffer(buf, BufferUsage::INDIRECT, *offset, 12)?;
            }
            EndComputePass => {
                self.compute_pass = None;
                self.compute_reads.clear();
                self.compute_writes.clear();
                self.compute_pipeline = None;
                self.compute_groups.clear();
            }
            ReadBuffer {
                buffer,
                offset,
                size,
                into: _,
            } => {
                require(
                    *size > 0 && *offset % 4 == 0 && *size % 4 == 0,
                    "buffer readback alignment; fix: supply positive 4-byte aligned offset and size",
                )?;
                self.table
                    .buffer(buffer, BufferUsage::COPY_SRC, *offset, *size)?;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn validate_compute_dispatch(
        &self,
        indirect_buffer: Option<Handle<Buffer>>,
    ) -> Result<(), String> {
        let Some(p) = self.compute_pipeline.as_ref() else {
            return Err(
                "dispatch with no compute pipeline; fix: SetComputePipeline before dispatching"
                    .into(),
            );
        };
        let Live::PipelineLayout(expected) = self.table.get(Kind::PipelineLayout, &p.layout)?
        else {
            unreachable!()
        };
        for (slot, want_layout) in expected.iter().enumerate() {
            let Some(group) = self.compute_groups.get(&(slot as u32)) else {
                return Err(format!(
                    "unbound compute bind group {slot}; fix: SetComputeBindGroup before dispatching"
                ));
            };
            let Live::Group(got_layout, _) = self.table.get(Kind::BindGroup, group)? else {
                unreachable!()
            };
            require(
                got_layout == want_layout,
                "compute bind group layout mismatch; fix: bind a group matching the compute pipeline layout",
            )?;
        }
        // Check that no live RW storage buffer is duplicated or aliased with any
        // read-only storage, uniform, or indirect dispatch buffer in one dispatch.
        let mut rw_buffers: BTreeMap<Handle<Buffer>, ()> = BTreeMap::new();
        let mut ro_buffers: BTreeMap<Handle<Buffer>, ()> = BTreeMap::new();
        if let Some(buf) = indirect_buffer {
            ro_buffers.insert(buf, ());
        }
        for slot in 0..expected.len() {
            let group = self.compute_groups[&(slot as u32)];
            let Live::Group(layout, entries) = self.table.get(Kind::BindGroup, &group)? else {
                unreachable!()
            };
            let Live::Layout(kinds, _) = self.table.get(Kind::BindGroupLayout, layout)? else {
                unreachable!()
            };
            for e in entries {
                if let BindingResource::Buffer(b, _, _) = &e.resource {
                    match kinds[&e.binding] {
                        BindingKind::StorageReadWrite => {
                            require(
                                rw_buffers.insert(*b, ()).is_none(),
                                "aliased read-write storage buffer; fix: bind each StorageReadWrite buffer at most once",
                            )?;
                        }
                        BindingKind::StorageRead | BindingKind::Uniform => {
                            ro_buffers.insert(*b, ());
                        }
                        _ => {}
                    }
                }
            }
        }
        for b in rw_buffers.keys() {
            require(
                !ro_buffers.contains_key(b),
                "aliased storage buffer; fix: do not bind a StorageReadWrite buffer as read-only, uniform, or indirect in the same dispatch",
            )?;
        }
        Ok(())
    }
}
