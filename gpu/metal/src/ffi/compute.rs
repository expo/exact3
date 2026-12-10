//! Compute pipeline, mip-view, buffer-readback, and compute encoder FFI helpers (LLP 1232.002 D3).
#![allow(unsafe_code)]
use super::*;

pub(crate) fn max_threads_per_threadgroup(device: &ProtocolObject<dyn MTLDevice>) -> [u32; 3] {
    let size = device.maxThreadsPerThreadgroup();
    [size.width as u32, size.height as u32, size.depth as u32]
}

pub(crate) fn mip_view(
    texture: &ProtocolObject<dyn MTLTexture>,
    base_mip: u32,
    mip_count: u32,
) -> Option<Obj<dyn MTLTexture>> {
    let levels = objc2_foundation::NSRange::new(base_mip as usize, mip_count as usize);
    let slices = objc2_foundation::NSRange::new(0, texture.arrayLength());
    // SAFETY: shared validation guarantees base_mip + mip_count <= texture.mipmapLevelCount()
    // and slices spans the texture's full array length.
    unsafe {
        texture.newTextureViewWithPixelFormat_textureType_levels_slices(
            texture.pixelFormat(),
            texture.textureType(),
            levels,
            slices,
        )
    }
}

pub(crate) fn read_bytes(
    buffer: &ProtocolObject<dyn MTLBuffer>,
    len: usize,
) -> Result<Vec<u8>, &'static str> {
    assert!(len <= buffer.length());
    let base = contents(buffer)?.as_ptr();
    // SAFETY: GPU completion covers all `len` bytes written into this retained shared buffer.
    Ok(unsafe { std::slice::from_raw_parts(base, len).to_vec() })
}

pub(crate) fn compute_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    function: &ProtocolObject<dyn MTLFunction>,
) -> Result<Obj<dyn MTLComputePipelineState>, String> {
    device
        .newComputePipelineStateWithFunction_error(function)
        .map_err(|e| error_text(Some(&e)))
}

pub(crate) fn attach_compute_timestamps(
    desc: &MTLComputePassDescriptor,
    buffer: &ProtocolObject<dyn MTLCounterSampleBuffer>,
    start_index: usize,
    end_index: usize,
) {
    let attachments = desc.sampleBufferAttachments();
    // SAFETY: slot 0 is always valid on `MTLComputePassSampleBufferAttachmentDescriptorArray`;
    // callers bound `start_index` and `end_index` to `< buffer.sampleCount()`.
    unsafe {
        let a = attachments.objectAtIndexedSubscript(0);
        a.setSampleBuffer(Some(buffer));
        a.setStartOfEncoderSampleIndex(start_index);
        a.setEndOfEncoderSampleIndex(end_index);
    }
}

pub(crate) fn compute_bind(
    enc: &ProtocolObject<dyn MTLComputeCommandEncoder>,
    slot: u8,
    b: &Bound,
) {
    let s = slot as usize;
    // SAFETY: verified compute stage map bounds each typed slot; binding creation retains each resource.
    unsafe {
        match b {
            Bound::Buffer(buf, off, _) => enc.setBuffer_offset_atIndex(Some(buf), *off, s),
            Bound::Texture(tex) => enc.setTexture_atIndex(Some(tex), s),
            Bound::Sampler(samp) => enc.setSamplerState_atIndex(Some(samp), s),
        }
    }
}

pub(crate) fn compute_sizes(
    enc: &ProtocolObject<dyn MTLComputeCommandEncoder>,
    slot: u8,
    words: &[u32],
) {
    let bytes = std::mem::size_of_val(words);
    assert!(bytes > 0 && bytes <= 4096);
    let ptr = NonNull::from(&words[0]).cast();
    // SAFETY: manifest verification reserves this slot; Metal copies the live slice immediately.
    unsafe { enc.setBytes_length_atIndex(ptr, bytes, slot as usize) };
}

pub(crate) fn dispatch(
    enc: &ProtocolObject<dyn MTLComputeCommandEncoder>,
    groups: [u32; 3],
    workgroup_size: [u32; 3],
) {
    enc.dispatchThreadgroups_threadsPerThreadgroup(
        MTLSize {
            width: groups[0] as usize,
            height: groups[1] as usize,
            depth: groups[2] as usize,
        },
        MTLSize {
            width: workgroup_size[0] as usize,
            height: workgroup_size[1] as usize,
            depth: workgroup_size[2] as usize,
        },
    );
}

pub(crate) fn load_clamp_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    metallib: &[u8],
    function_name: &str,
) -> Result<Obj<dyn MTLComputePipelineState>, String> {
    let data = dispatch2::DispatchData::from_bytes(metallib);
    let library = device
        .newLibraryWithData_error(&data)
        .map_err(|e| format!("Metal indirect clamp library: {}", error_text(Some(&e))))?;
    let name = shader_name(function_name)?;
    let function = library
        .newFunctionWithName(&name)
        .ok_or("missing indirect clamp function in Metal library")?;
    compute_pipeline(device, &function)
}

pub(crate) fn private_buffer(
    device: &ProtocolObject<dyn MTLDevice>,
    bytes: usize,
) -> Result<Obj<dyn MTLBuffer>, String> {
    if bytes > device.maxBufferLength() {
        return Err("indirect scratch exceeds Metal buffer limit".into());
    }
    device
        .newBufferWithLength_options(bytes, MTLResourceOptions::StorageModePrivate)
        .ok_or_else(|| "Metal indirect scratch allocation failed".into())
}

pub(crate) fn compute_set_buffer(
    enc: &ProtocolObject<dyn MTLComputeCommandEncoder>,
    slot: usize,
    buffer: &ProtocolObject<dyn MTLBuffer>,
    offset: usize,
) {
    // SAFETY: slot and offset are validated against the prebaked clamp kernel ABI.
    unsafe { enc.setBuffer_offset_atIndex(Some(buffer), offset, slot) };
}

pub(crate) fn compute_set_bytes<T: Copy>(
    enc: &ProtocolObject<dyn MTLComputeCommandEncoder>,
    slot: usize,
    value: &T,
) {
    let bytes = std::mem::size_of::<T>();
    assert!(bytes > 0 && bytes <= 4096);
    let ptr = NonNull::from(value).cast();
    // SAFETY: Metal copies `bytes` immediately from the live `value` reference.
    unsafe { enc.setBytes_length_atIndex(ptr, bytes, slot) };
}

pub(crate) fn dispatch_indirect(
    enc: &ProtocolObject<dyn MTLComputeCommandEncoder>,
    buffer: &ProtocolObject<dyn MTLBuffer>,
    offset: usize,
    workgroup_size: [u32; 3],
) {
    let tg = MTLSize {
        width: workgroup_size[0] as usize,
        height: workgroup_size[1] as usize,
        depth: workgroup_size[2] as usize,
    };
    // SAFETY: shared validation verifies `buffer` has INDIRECT usage and 12 bytes at 4-byte aligned `offset`.
    unsafe {
        enc.dispatchThreadgroupsWithIndirectBuffer_indirectBufferOffset_threadsPerThreadgroup(
            buffer, offset, tg,
        )
    };
}
