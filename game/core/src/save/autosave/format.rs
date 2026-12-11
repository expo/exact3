use super::{
    delta_name, hash_bytes, root_name, AutosaveError, FORMAT_VER, MAGIC_DELTA, MAGIC_ROOT,
};
use crate::chance::CHANCE_ID;
use crate::data::{Data, DecodeError, Reader, Shape, Writer};
use crate::Identity;
use exact_game_durable::Store as DurableStore;
use std::collections::{BTreeMap, BTreeSet};

use super::super::lz;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SpanRef {
    pub(super) first_entity: u32,
    pub(super) count: u32,
    pub(super) blob_attempt: u64,
    pub(super) offset: u32,
    pub(super) len: u32,
    pub(super) span_hash: u64,
}

impl SpanRef {
    fn encode(&self, w: &mut Writer) {
        w.u32(self.first_entity);
        w.u32(self.count);
        w.u64(self.blob_attempt);
        w.u32(self.offset);
        w.u32(self.len);
        w.u64(self.span_hash);
    }

    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Self {
            first_entity: r.u32()?,
            count: r.u32()?,
            blob_attempt: r.u64()?,
            offset: r.u32()?,
            len: r.u32()?,
            span_hash: r.u64()?,
        })
    }

    pub(super) fn intersects(&self, start: u32, end: u32) -> bool {
        let s_end = self.first_entity.saturating_add(self.count);
        self.first_entity < end && start < s_end
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ColumnIndex {
    pub(super) id: u64,
    pub(super) shape: Shape,
    pub(super) spans: Vec<SpanRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ResourceRef {
    Content {
        digest: u64,
    },
    Absent {
        shape: Shape,
    },
    Present {
        shape: Shape,
        blob_attempt: u64,
        offset: u32,
        len: u32,
        span_hash: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ResourceIndex {
    pub(super) id: u64,
    pub(super) kind: ResourceRef,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RootImage {
    pub(super) generation: u64,
    pub(super) attempt: u64,
    pub(super) identity: Identity,
    pub(super) hz: u32,
    pub(super) args_shape: Shape,
    pub(super) tick: u64,
    pub(super) seed: u64,
    pub(super) page_rows: u32,
    pub(super) allocator_len: u32,
    pub(super) world_hash: u64,
    pub(super) generations: Vec<SpanRef>,
    pub(super) alive: Vec<SpanRef>,
    pub(super) columns: Vec<ColumnIndex>,
    pub(super) resources: Vec<ResourceIndex>,
    pub(super) args: Vec<u8>,
    pub(super) has_content_args: bool,
    pub(super) content_args: Vec<u8>,
    pub(super) input: Vec<u8>,
    pub(super) messages: Vec<u8>,
    pub(super) cues: Vec<u8>,
    pub(super) outbox_digest: u64,
    pub(super) capabilities: Vec<(String, Vec<u8>)>,
}

impl RootImage {
    pub(super) fn encode_blob(&self) -> Vec<u8> {
        let mut body = Writer::new();
        body.u64(self.generation);
        body.u64(self.attempt);
        self.identity.encode(&mut body);
        body.u32(self.hz);
        body.u64(CHANCE_ID);
        self.args_shape.encode(&mut body);
        body.u64(self.tick);
        body.u64(self.seed);
        body.u32(self.page_rows);
        body.u32(self.allocator_len);
        body.u64(self.world_hash);

        body.len(self.generations.len());
        for s in &self.generations {
            s.encode(&mut body);
        }
        body.len(self.alive.len());
        for s in &self.alive {
            s.encode(&mut body);
        }
        body.len(self.columns.len());
        for col in &self.columns {
            body.u64(col.id);
            col.shape.encode(&mut body);
            body.len(col.spans.len());
            for s in &col.spans {
                s.encode(&mut body);
            }
        }
        body.len(self.resources.len());
        for res in &self.resources {
            body.u64(res.id);
            match &res.kind {
                ResourceRef::Content { digest } => {
                    body.u8(0);
                    body.u64(*digest);
                }
                ResourceRef::Absent { shape } => {
                    body.u8(1);
                    shape.encode(&mut body);
                }
                ResourceRef::Present {
                    shape,
                    blob_attempt,
                    offset,
                    len,
                    span_hash,
                } => {
                    body.u8(2);
                    shape.encode(&mut body);
                    body.u64(*blob_attempt);
                    body.u32(*offset);
                    body.u32(*len);
                    body.u64(*span_hash);
                }
            }
        }
        body.bytes(&self.args);
        body.bool(self.has_content_args);
        if self.has_content_args {
            body.bytes(&self.content_args);
        }
        body.bytes(&self.input);
        body.bytes(&self.messages);
        body.bytes(&self.cues);
        body.u64(self.outbox_digest);
        body.len(self.capabilities.len());
        for (name, bytes) in &self.capabilities {
            body.str(name);
            body.bytes(bytes);
        }

        let body_bytes = body.into_bytes();
        let digest = hash_bytes(&body_bytes);
        let mut out = Writer::new();
        out.raw(MAGIC_ROOT);
        out.u32(FORMAT_VER);
        out.u64(digest);
        out.raw(&body_bytes);
        out.into_bytes()
    }

    pub(super) fn decode_blob(bytes: &[u8]) -> Result<Self, AutosaveError> {
        let mut r = Reader::new(bytes);
        if r.take(MAGIC_ROOT.len()).ok() != Some(MAGIC_ROOT) {
            return Err(AutosaveError::Corrupt("root magic mismatch"));
        }
        if r.u32()? != FORMAT_VER {
            return Err(AutosaveError::Corrupt("unsupported root format version"));
        }
        let expected_digest = r.u64()?;
        let body_bytes = r.rest();
        if hash_bytes(body_bytes) != expected_digest {
            return Err(AutosaveError::Corrupt("root digest mismatch"));
        }
        let mut br = Reader::new(body_bytes);
        let generation = br.u64()?;
        let attempt = br.u64()?;
        let identity = Identity::decode(&mut br)?;
        let hz = br.u32()?;
        let chance = br.u64()?;
        if chance != CHANCE_ID {
            return Err(AutosaveError::Corrupt("root chance id mismatch"));
        }
        let args_shape = Shape::decode(&mut br)?;
        let tick = br.u64()?;
        let seed = br.u64()?;
        let page_rows = br.u32()?;
        if page_rows != 64 && page_rows != 512 {
            return Err(AutosaveError::Corrupt("invalid page_rows in root"));
        }
        let allocator_len = br.u32()?;
        let world_hash = br.u64()?;

        let check_count = |r: &mut Reader, min_entry_bytes: usize| -> Result<usize, DecodeError> {
            let at = r.position();
            let count = r.count()?;
            if count > r.rest().len() / min_entry_bytes {
                return Err(DecodeError::Invalid {
                    at,
                    what: "count exceeds remaining input bytes",
                });
            }
            Ok(count)
        };

        let gen_count = check_count(&mut br, 32)?;
        let mut generations = Vec::with_capacity(gen_count);
        for _ in 0..gen_count {
            generations.push(SpanRef::decode(&mut br)?);
        }
        let alive_count = check_count(&mut br, 32)?;
        let mut alive = Vec::with_capacity(alive_count);
        for _ in 0..alive_count {
            alive.push(SpanRef::decode(&mut br)?);
        }
        let col_count = check_count(&mut br, 13)?;
        let mut columns = Vec::with_capacity(col_count);
        for _ in 0..col_count {
            let id = br.u64()?;
            let shape = Shape::decode(&mut br)?;
            let span_count = check_count(&mut br, 32)?;
            let mut spans = Vec::with_capacity(span_count);
            for _ in 0..span_count {
                spans.push(SpanRef::decode(&mut br)?);
            }
            columns.push(ColumnIndex { id, shape, spans });
        }
        let res_count = check_count(&mut br, 10)?;
        let mut resources = Vec::with_capacity(res_count);
        for _ in 0..res_count {
            let id = br.u64()?;
            let kind = match br.u8()? {
                0 => ResourceRef::Content { digest: br.u64()? },
                1 => ResourceRef::Absent {
                    shape: Shape::decode(&mut br)?,
                },
                2 => ResourceRef::Present {
                    shape: Shape::decode(&mut br)?,
                    blob_attempt: br.u64()?,
                    offset: br.u32()?,
                    len: br.u32()?,
                    span_hash: br.u64()?,
                },
                _ => return Err(AutosaveError::Corrupt("unknown resource ref tag")),
            };
            resources.push(ResourceIndex { id, kind });
        }
        let args = br.bytes()?.to_vec();
        let has_content_args = br.bool()?;
        let content_args = if has_content_args {
            br.bytes()?.to_vec()
        } else {
            args.clone()
        };
        let input = br.bytes()?.to_vec();
        let messages = br.bytes()?.to_vec();
        let cues = br.bytes()?.to_vec();
        let outbox_digest = br.u64()?;
        let cap_count = check_count(&mut br, 8)?;
        let mut capabilities = Vec::with_capacity(cap_count);
        for _ in 0..cap_count {
            let name = br.str()?.to_owned();
            let data = br.bytes()?.to_vec();
            capabilities.push((name, data));
        }
        br.finish()?;
        Ok(Self {
            generation,
            attempt,
            identity,
            hz,
            args_shape,
            tick,
            seed,
            page_rows,
            allocator_len,
            world_hash,
            generations,
            alive,
            columns,
            resources,
            args,
            has_content_args,
            content_args,
            input,
            messages,
            cues,
            outbox_digest,
            capabilities,
        })
    }

    pub(super) fn referenced_attempts(&self) -> BTreeSet<u64> {
        let mut out = BTreeSet::new();
        for s in self.generations.iter().chain(&self.alive) {
            out.insert(s.blob_attempt);
        }
        for col in &self.columns {
            for s in &col.spans {
                out.insert(s.blob_attempt);
            }
        }
        for res in &self.resources {
            if let ResourceRef::Present { blob_attempt, .. } = res.kind {
                out.insert(blob_attempt);
            }
        }
        out
    }

    pub(super) fn live_bytes_by_attempt(&self) -> BTreeMap<u64, u64> {
        let mut map = BTreeMap::new();
        let mut add = |attempt: u64, len: u32| {
            *map.entry(attempt).or_insert(0) += u64::from(len);
        };
        for s in self.generations.iter().chain(&self.alive) {
            add(s.blob_attempt, s.len);
        }
        for col in &self.columns {
            for s in &col.spans {
                add(s.blob_attempt, s.len);
            }
        }
        for res in &self.resources {
            if let ResourceRef::Present {
                blob_attempt, len, ..
            } = res.kind
            {
                add(blob_attempt, len);
            }
        }
        map
    }
}

pub(super) struct DeltaWriter {
    buf: Vec<u8>,
    pub(super) attempt: u64,
}

impl DeltaWriter {
    pub(super) fn new(attempt: u64) -> Self {
        let mut buf = Vec::with_capacity(1024);
        buf.extend_from_slice(MAGIC_DELTA);
        buf.extend_from_slice(&FORMAT_VER.to_le_bytes());
        buf.extend_from_slice(&attempt.to_le_bytes());
        Self { buf, attempt }
    }

    pub(super) fn push_span(&mut self, raw: &[u8]) -> (u32, u32, u64) {
        let span_hash = hash_bytes(raw);
        let offset = self.buf.len() as u32;
        if let Some(compressed) = lz::compress(raw) {
            self.buf.push(1);
            self.buf
                .extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            self.buf.extend_from_slice(&compressed);
        } else {
            self.buf.push(0);
            self.buf
                .extend_from_slice(&(raw.len() as u32).to_le_bytes());
            self.buf.extend_from_slice(raw);
        }
        let len = (self.buf.len() as u32) - offset;
        (offset, len, span_hash)
    }

    pub(super) fn finish(self) -> Vec<u8> {
        self.buf
    }
}

fn validate_delta_header(blob: &[u8], expected_attempt: u64) -> Result<(), AutosaveError> {
    if blob.len() < 16 || &blob[..4] != MAGIC_DELTA {
        return Err(AutosaveError::Corrupt("delta blob magic mismatch"));
    }
    let ver = u32::from_le_bytes(blob[4..8].try_into().unwrap());
    let attempt = u64::from_le_bytes(blob[8..16].try_into().unwrap());
    if ver != FORMAT_VER || attempt != expected_attempt {
        return Err(AutosaveError::Corrupt("delta blob header mismatch"));
    }
    Ok(())
}

pub(super) fn read_span_from_delta(
    blob: &[u8],
    offset: u32,
    len: u32,
    expected_hash: u64,
) -> Result<Vec<u8>, AutosaveError> {
    let start = offset as usize;
    let end = start
        .checked_add(len as usize)
        .filter(|&e| e <= blob.len())
        .ok_or(AutosaveError::Corrupt("span slice out of bounds"))?;
    let slice = &blob[start..end];
    if slice.len() < 5 {
        return Err(AutosaveError::Corrupt("span record truncated"));
    }
    let flags = slice[0];
    let payload_len = u32::from_le_bytes(slice[1..5].try_into().unwrap()) as usize;
    if 5 + payload_len != slice.len() {
        return Err(AutosaveError::Corrupt("span payload length mismatch"));
    }
    let payload = &slice[5..];
    let raw = match flags {
        0 => payload.to_vec(),
        1 => lz::decompress(payload)?,
        _ => return Err(AutosaveError::Corrupt("unknown span compression flag")),
    };
    if hash_bytes(&raw) != expected_hash {
        return Err(AutosaveError::Corrupt("span digest mismatch"));
    }
    Ok(raw)
}

pub(super) type LoadedRoot = (RootImage, BTreeMap<u64, Vec<u8>>);

pub(super) fn validate_root<S: DurableStore>(
    store: &S,
    prefix: &str,
    root: RootImage,
) -> Result<LoadedRoot, AutosaveError> {
    let mut blobs = BTreeMap::new();
    for attempt in root.referenced_attempts() {
        let Some(blob) = store.get(&delta_name(prefix, attempt))? else {
            return Err(AutosaveError::Corrupt("referenced delta blob missing"));
        };
        validate_delta_header(&blob, attempt)?;
        blobs.insert(attempt, blob);
    }
    // Verify every referenced span digest before trusting this root (LLP 1183.019 A2).
    for s in root.generations.iter().chain(&root.alive) {
        let blob = &blobs[&s.blob_attempt];
        read_span_from_delta(blob, s.offset, s.len, s.span_hash)?;
    }
    for col in &root.columns {
        for s in &col.spans {
            let blob = &blobs[&s.blob_attempt];
            read_span_from_delta(blob, s.offset, s.len, s.span_hash)?;
        }
    }
    for res in &root.resources {
        if let ResourceRef::Present {
            blob_attempt,
            offset,
            len,
            span_hash,
            ..
        } = &res.kind
        {
            let blob = &blobs[blob_attempt];
            read_span_from_delta(blob, *offset, *len, *span_hash)?;
        }
    }
    Ok((root, blobs))
}

pub(super) fn load_and_validate_root<S: DurableStore>(
    store: &S,
    prefix: &str,
    slot: u8,
) -> Result<Option<LoadedRoot>, AutosaveError> {
    let Some(bytes) = store.get(&root_name(prefix, slot))? else {
        return Ok(None);
    };
    let root = RootImage::decode_blob(&bytes)?;
    validate_root(store, prefix, root).map(Some)
}
