//! Slice-bounded `Command::DrawIndexedIndirect` clamping pass and scratch buffer pool
//! (LLP 1187 D2, LLP 1236 O1).
use super::*;

pub(super) const INDIRECT_ARGS_BYTES: usize = 20;
const SCRATCH_GRANULARITY: usize = 4096;
const POOL_SLOTS: usize = 3;

const CLAMP_METALLIB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/clamp_indirect.metallib"));
const CLAMP_FUNCTION: &str = "exact_clamp_indexed_indirect";

#[repr(C)]
#[derive(Clone, Copy)]
struct ClampParams {
    dst_index: u32,
    max_indices: u32,
}

/// Prepared indirect argument buffer slice for one render pass.
pub(super) struct PassIndirect<'a> {
    pub buffer: &'a ProtocolObject<dyn MTLBuffer>,
    pub base_offset: usize,
    pub count: usize,
}

/// Lazy clamp pipeline + 3-slot scratch buffer pool on `MetalDevice`.
/// Frames with zero `DrawIndexedIndirect` commands touch none of this (P9).
#[derive(Default)]
pub(super) struct IndirectClamp {
    pipeline: Option<Obj<dyn MTLComputePipelineState>>,
    free: Vec<Obj<dyn MTLBuffer>>,
}

impl IndirectClamp {
    pub fn pipeline(
        &mut self,
        raw: &ProtocolObject<dyn MTLDevice>,
        count: &mut MetalCounters,
    ) -> Result<&Obj<dyn MTLComputePipelineState>, String> {
        if self.pipeline.is_none() {
            let state = ffi::load_clamp_pipeline(raw, CLAMP_METALLIB, CLAMP_FUNCTION)?;
            count.libraries_loaded(1);
            count.pipelines_created(1);
            self.pipeline = Some(state);
        }
        Ok(self.pipeline.as_ref().unwrap())
    }

    pub fn acquire(
        &mut self,
        raw: &ProtocolObject<dyn MTLDevice>,
        min_bytes: usize,
        count: &mut MetalCounters,
    ) -> Result<Obj<dyn MTLBuffer>, String> {
        let needed = min_bytes
            .max(SCRATCH_GRANULARITY)
            .next_multiple_of(SCRATCH_GRANULARITY);
        if let Some(pos) = self.free.iter().position(|b| b.length() >= needed) {
            return Ok(self.free.swap_remove(pos));
        }
        let buf = ffi::private_buffer(raw, needed)?;
        count.allocations(1);
        Ok(buf)
    }

    pub fn recycle(&mut self, buffers: Vec<Obj<dyn MTLBuffer>>) {
        for buf in buffers {
            if self.free.len() < POOL_SLOTS {
                self.free.push(buf);
            } else if let Some((pos, smallest)) =
                self.free.iter().enumerate().min_by_key(|(_, b)| b.length())
                && buf.length() > smallest.length()
            {
                self.free[pos] = buf;
            }
        }
    }

    pub fn clear(&mut self) {
        self.free.clear();
    }

    #[cfg(debug_assertions)]
    pub fn idle_bytes(&self) -> u64 {
        self.free.iter().map(|b| crate::memory::size(&**b)).sum()
    }
}

/// Counts `DrawIndexedIndirect` commands in a render pass slice.
fn count_indexed_indirect(commands: &[Command]) -> usize {
    commands
        .iter()
        .filter(|c| matches!(c, Command::DrawIndexedIndirect(..)))
        .count()
}

fn index_bytes(format: IndexFormat) -> u64 {
    match format {
        IndexFormat::Uint16 => 2,
        IndexFormat::Uint32 => 4,
    }
}

/// Scans `commands` of an upcoming render pass for `DrawIndexedIndirect`.
///
/// Fast path (P9): returns `Ok(None)` immediately when the pass has zero indexed
/// indirect draws — loading no metallib, allocating no scratch buffer, and opening
/// no compute encoder.
///
/// Otherwise opens ONE untimed compute encoder, clamps each indirect draw's
/// `firstIndex + indexCount` against the currently bound `SetIndexBuffer` slice,
/// writes validated 20-byte `MTLDrawIndexedPrimitivesIndirectArguments` records
/// into a pooled `StorageModePrivate` scratch buffer held by `transfers`, and
/// returns the buffer index + byte offset range for `render::render`.
pub(super) fn prepare_pass(
    device: &mut MetalDevice,
    transfers: &mut Transfers,
    scope: &ffi::EncoderScope<'_>,
    commands: &[Command],
    staged: &Map,
) -> Result<Option<(usize, usize, usize)>, String> {
    let draw_count = count_indexed_indirect(commands);
    if draw_count == 0 {
        return Ok(None);
    }
    #[cfg(debug_assertions)]
    if device.seed_bypass_indirect_clamp {
        return Ok(None);
    }
    let bytes = draw_count
        .checked_mul(INDIRECT_ARGS_BYTES)
        .ok_or("Metal indirect scratch size overflow")?;
    // Acquire or reuse a scratch buffer in this submission.
    let (buf_index, base_offset) = if let Some(last) = transfers.indirect_scratch.last()
        && let Some(end) = transfers.indirect_cursor.checked_add(bytes)
        && end <= last.length()
    {
        let base = transfers.indirect_cursor;
        transfers.indirect_cursor = end;
        (transfers.indirect_scratch.len() - 1, base)
    } else {
        let buf = device
            .indirect
            .acquire(&device.raw, bytes, &mut device.count)?;
        let idx = transfers.indirect_scratch.len();
        transfers.indirect_scratch.push(buf);
        transfers.indirect_cursor = bytes;
        (idx, 0)
    };
    let pipeline = device
        .indirect
        .pipeline(&device.raw, &mut device.count)?
        .clone();
    let r = Resources {
        live: &device.resources,
        staged,
    };
    let dst = &*transfers.indirect_scratch[buf_index];
    let raw_enc = scope
        .cmd
        .computeCommandEncoder()
        .ok_or("Metal indirect clamp compute encoder allocation failed")?;
    let enc = scope.open(raw_enc);
    device.count.encoders_opened(1);
    enc.setComputePipelineState(&pipeline);
    ffi::compute_set_buffer(&enc, 1, dst, base_offset);

    let mut max_indices: u32 = 0;
    let mut k: u32 = 0;
    for c in commands {
        match c {
            Command::SetIndexBuffer(_, format, _, size) => {
                max_indices = (*size / index_bytes(*format)).min(u32::MAX as u64) as u32;
            }
            Command::DrawIndexedIndirect(h, o) => {
                let src = r.buffer(h.index);
                ffi::compute_set_buffer(&enc, 0, src, *o as usize);
                let params = ClampParams {
                    dst_index: k,
                    max_indices,
                };
                ffi::compute_set_bytes(&enc, 2, &params);
                ffi::dispatch(&enc, [1, 1, 1], [1, 1, 1]);
                k += 1;
            }
            _ => {}
        }
    }
    debug_assert_eq!(k as usize, draw_count);
    enc.end();
    Ok(Some((buf_index, base_offset, draw_count)))
}
