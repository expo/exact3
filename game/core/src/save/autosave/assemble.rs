use super::super::{lz, COMPACT, CONTENT, MAGIC, PACKED, VERSION};
use super::format::{
    load_and_validate_root, read_span_from_delta, ResourceRef, RootImage, SpanRef,
};
use super::{validate_prefix, AutosaveError};
use crate::chance::CHANCE_ID;
use crate::data::{Data, Reader, Writer};
use exact_game_durable::Store as DurableStore;
use std::collections::BTreeMap;

fn assemble_column_spans(
    spans: &[SpanRef],
    blobs: &BTreeMap<u64, Vec<u8>>,
) -> Result<Vec<u8>, AutosaveError> {
    let mut merged_runs: Vec<(u32, u32)> = Vec::new();
    let mut row_bytes = Vec::new();
    for s in spans {
        let blob = blobs
            .get(&s.blob_attempt)
            .ok_or(AutosaveError::Corrupt("missing delta blob during assemble"))?;
        let raw = read_span_from_delta(blob, s.offset, s.len, s.span_hash)?;
        let mut r = Reader::new(&raw);
        let run_count = r.count()?;
        for _ in 0..run_count {
            let start = r.u32()?;
            let len = r.u32()?;
            match merged_runs.last_mut() {
                Some((prev_start, prev_len)) if *prev_start + *prev_len == start => {
                    *prev_len += len;
                }
                _ => merged_runs.push((start, len)),
            }
        }
        row_bytes.extend_from_slice(r.rest());
    }
    let mut out = Writer::new();
    out.len(merged_runs.len());
    for (start, len) in merged_runs {
        out.u32(start);
        out.u32(len);
    }
    out.raw(&row_bytes);
    Ok(out.into_bytes())
}

/// Assembles the highest-generation valid committed root under `prefix` into
/// portable `EXACT3GS` v5 bytes identical to [`crate::Sim::save`] (LLP 1183.019 A4).
pub fn assemble_autosave<S: DurableStore>(
    store: &S,
    prefix: &str,
) -> Result<Vec<u8>, AutosaveError> {
    validate_prefix(prefix)?;
    let mut valid: Vec<(RootImage, BTreeMap<u64, Vec<u8>>)> = Vec::new();
    for slot in [0u8, 1u8] {
        match load_and_validate_root(store, prefix, slot) {
            Ok(Some(pair)) => valid.push(pair),
            Ok(None) | Err(AutosaveError::Corrupt(_) | AutosaveError::Decode(_)) => {}
            Err(err) => return Err(err),
        }
    }
    valid.sort_by_key(|(r, _)| r.generation);
    let (root, blobs) = valid.pop().ok_or(AutosaveError::NoCommittedRoot)?;

    // 1. Allocator: ONE uncompressed section: u32 len + generations + alive (save.rs:595).
    let gen_bytes = assemble_column_spans(&root.generations, &blobs)?;
    let alive_bytes = assemble_column_spans(&root.alive, &blobs)?;
    let mut alloc_writer = Writer::new();
    alloc_writer.u32(root.allocator_len);
    alloc_writer.raw(&gen_bytes);
    alloc_writer.raw(&alive_bytes);
    let allocator_bytes = alloc_writer.into_bytes();

    // 2. Saved columns: reassemble raw runs+rows, then apply shared lz::compress.
    let mut col_sections: Vec<(u8, Vec<u8>)> = Vec::with_capacity(root.columns.len());
    for col in &root.columns {
        let raw = assemble_column_spans(&col.spans, &blobs)?;
        if let Some(packed) = lz::compress(&raw) {
            col_sections.push((COMPACT, packed));
        } else {
            col_sections.push((PACKED, raw));
        }
    }

    // 3. Resources: Content stays CONTENT, Absent is [0u8], Present uses delta bytes + lz::compress.
    let mut res_sections: Vec<(u8, Vec<u8>)> = Vec::with_capacity(root.resources.len());
    for res in &root.resources {
        match &res.kind {
            ResourceRef::Content { .. } => res_sections.push((CONTENT, Vec::new())),
            ResourceRef::Absent { .. } => {
                let raw = vec![0u8];
                res_sections.push((PACKED, raw));
            }
            ResourceRef::Present {
                blob_attempt,
                offset,
                len,
                span_hash,
                ..
            } => {
                let blob = blobs
                    .get(blob_attempt)
                    .ok_or(AutosaveError::Corrupt("missing resource delta blob"))?;
                let raw = read_span_from_delta(blob, *offset, *len, *span_hash)?;
                if let Some(packed) = lz::compress(&raw) {
                    res_sections.push((COMPACT, packed));
                } else {
                    res_sections.push((PACKED, raw));
                }
            }
        }
    }

    // 4. Emit EXACT3GS v5 stream identically to Sim::save().
    let mut w = Writer::new();
    w.raw(MAGIC);
    w.u32(VERSION);
    root.identity.encode(&mut w);
    w.u32(root.hz);
    w.u64(CHANCE_ID);
    root.args_shape.encode(&mut w);

    w.len(root.columns.len());
    for (col, (storage, _)) in root.columns.iter().zip(&col_sections) {
        w.u64(col.id);
        w.u8(*storage);
        col.shape.encode(&mut w);
    }
    w.len(root.resources.len());
    for (res, (storage, _)) in root.resources.iter().zip(&res_sections) {
        w.u64(res.id);
        match &res.kind {
            ResourceRef::Content { digest } => {
                w.u8(CONTENT);
                w.u64(*digest);
            }
            ResourceRef::Absent { shape } | ResourceRef::Present { shape, .. } => {
                w.u8(*storage);
                shape.encode(&mut w);
            }
        }
    }
    w.u64(root.tick);
    w.u64(root.seed);
    w.bytes(&root.args);
    if root.has_content_args {
        w.bytes(&root.content_args);
    }
    w.bytes(&allocator_bytes);
    for (_, bytes) in &col_sections {
        w.bytes(bytes);
    }
    for (_, bytes) in &res_sections {
        w.bytes(bytes);
    }
    w.bytes(&root.input);
    w.bytes(&root.messages);
    w.bytes(&root.cues);
    w.u64(root.outbox_digest);
    w.len(root.capabilities.len());
    for (name, bytes) in &root.capabilities {
        w.str(name);
        w.bytes(bytes);
    }
    Ok(w.into_bytes())
}
