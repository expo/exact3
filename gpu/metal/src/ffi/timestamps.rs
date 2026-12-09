//! Timestamp counter sampling FFI helpers.
#![allow(unsafe_code)]
use super::*;

pub(crate) fn timestamp_counter_set(
    device: &ProtocolObject<dyn MTLDevice>,
) -> Option<Obj<dyn MTLCounterSet>> {
    if !device.supportsCounterSampling(MTLCounterSamplingPoint::AtStageBoundary) {
        return None;
    }
    // SAFETY: `MTLCommonCounterSetTimestamp` is a process-lifetime SDK constant.
    let target = unsafe { MTLCommonCounterSetTimestamp };
    let sets = device.counterSets()?;
    sets.into_iter()
        .find(|set| set.name().isEqualToString(target))
}

pub(crate) fn sample_timestamps(device: &ProtocolObject<dyn MTLDevice>) -> (u64, u64) {
    let (mut cpu, mut gpu) = (0u64, 0u64);
    // SAFETY: both pointers reference initialized local `MTLTimestamp` storage for the call.
    unsafe {
        device.sampleTimestamps_gpuTimestamp(NonNull::from(&mut cpu), NonNull::from(&mut gpu));
    }
    (cpu, gpu)
}

pub(crate) fn counter_sample_buffer(
    device: &ProtocolObject<dyn MTLDevice>,
    set: &ProtocolObject<dyn MTLCounterSet>,
    samples: usize,
) -> Result<Obj<dyn MTLCounterSampleBuffer>, String> {
    let desc = MTLCounterSampleBufferDescriptor::new();
    desc.setCounterSet(Some(set));
    desc.setStorageMode(MTLStorageMode::Shared);
    // SAFETY: `samples` is a positive even count bounded by `MAX_TIMESTAMP_PASSES * 2`.
    unsafe { desc.setSampleCount(samples) };
    device
        .newCounterSampleBufferWithDescriptor_error(&desc)
        .map_err(|e| format!("Metal counter sample buffer: {}", error_text(Some(&e))))
}

pub(crate) fn attach_pass_timestamps(
    desc: &MTLRenderPassDescriptor,
    buffer: &ProtocolObject<dyn MTLCounterSampleBuffer>,
    start_index: usize,
    end_index: usize,
) {
    let attachments = desc.sampleBufferAttachments();
    // SAFETY: slot 0 is always valid on `MTLRenderPassSampleBufferAttachmentDescriptorArray`;
    // callers bound `start_index` and `end_index` to `< buffer.sampleCount()`.
    unsafe {
        let a = attachments.objectAtIndexedSubscript(0);
        a.setSampleBuffer(Some(buffer));
        a.setStartOfVertexSampleIndex(start_index);
        a.setEndOfVertexSampleIndex(MTLCounterDontSample);
        a.setStartOfFragmentSampleIndex(MTLCounterDontSample);
        a.setEndOfFragmentSampleIndex(end_index);
    }
}

pub(crate) fn resolve_timestamps(
    buffer: &ProtocolObject<dyn MTLCounterSampleBuffer>,
    sample_count: usize,
) -> Option<Vec<u64>> {
    if sample_count == 0 || sample_count > buffer.sampleCount() {
        return None;
    }
    let range = objc2_foundation::NSRange::new(0, sample_count);
    // SAFETY: `range` is bounded by `buffer.sampleCount()` and resolved only after GPU completion.
    let data = unsafe { buffer.resolveCounterRange(range) }?;
    let bytes = data.to_vec();
    if bytes.len() != sample_count * 8 {
        return None;
    }
    Some(
        bytes
            .chunks_exact(8)
            .map(|c| u64::from_ne_bytes(c.try_into().expect("8 bytes")))
            .collect(),
    )
}
