//! Compact deduplicated `.postcard` `BufferProvider` for `exact-js-intl-catalogue`
//! and `exact-js-intl-collator` (LLP 1198 D4).
//!
//! Runtime code links ZERO `icu_*_data` crates; every formatter loads from one
//! immutable `.postcard` asset (`icu.postcard`, or `icu-collator.postcard` for
//! opt-in collation) through `icu_provider::BufferProvider` + `BufferFormat::Postcard1`.

use icu_locale_fallback::LocaleFallbacker;
use icu_provider::buf::{BufferFormat, BufferMarker};
use icu_provider::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"EXICU02\0";

#[derive(Serialize, Deserialize)]
struct BlobWire {
    payloads: Vec<Vec<u8>>,
    markers: Vec<MarkerWire>,
}

#[derive(Serialize, Deserialize)]
struct MarkerWire {
    hash: [u8; 4],
    checksum: Option<u64>,
    is_singleton: bool,
    /// Sorted by `(locale, attributes)` for deterministic output.
    entries: Vec<(String, String, u32)>,
}

/// Deterministic builder for `icu.postcard` and `icu-collator.postcard` assets.
#[derive(Default)]
pub struct BlobBuilder {
    payloads: Vec<Vec<u8>>,
    payload_index: HashMap<Vec<u8>, u32>,
    markers: BTreeMap<[u8; 4], MarkerAccum>,
}

struct MarkerAccum {
    checksum: Option<u64>,
    is_singleton: bool,
    entries: BTreeMap<(String, String), u32>,
}

impl BlobBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_marker(&mut self, marker: DataMarkerInfo) {
        let hash = marker.id.hashed().to_bytes();
        self.markers.entry(hash).or_insert_with(|| MarkerAccum {
            checksum: None,
            is_singleton: marker.is_singleton,
            entries: BTreeMap::new(),
        });
    }

    pub fn insert_entry(
        &mut self,
        marker: DataMarkerInfo,
        checksum: Option<u64>,
        locale: &str,
        attributes: &str,
        postcard_bytes: Vec<u8>,
    ) {
        let idx = if let Some(&existing) = self.payload_index.get(&postcard_bytes) {
            existing
        } else {
            let next = self.payloads.len() as u32;
            self.payload_index.insert(postcard_bytes.clone(), next);
            self.payloads.push(postcard_bytes);
            next
        };
        let hash = marker.id.hashed().to_bytes();
        let accum = self.markers.entry(hash).or_insert_with(|| MarkerAccum {
            checksum,
            is_singleton: marker.is_singleton,
            entries: BTreeMap::new(),
        });
        if accum.checksum.is_none() {
            accum.checksum = checksum;
        }
        accum
            .entries
            .insert((locale.to_string(), attributes.to_string()), idx);
    }

    pub fn finish(self) -> Result<Vec<u8>, String> {
        let markers = self
            .markers
            .into_iter()
            .map(|(hash, accum)| MarkerWire {
                hash,
                checksum: accum.checksum,
                is_singleton: accum.is_singleton,
                entries: accum
                    .entries
                    .into_iter()
                    .map(|((loc, attr), idx)| (loc, attr, idx))
                    .collect(),
            })
            .collect();
        let wire = BlobWire {
            payloads: self.payloads,
            markers,
        };
        let body = postcard::to_allocvec(&wire).map_err(|e| format!("encode icu blob: {e}"))?;
        let mut out = Vec::with_capacity(MAGIC.len() + body.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&body);
        Ok(out)
    }
}

struct MarkerIndex {
    checksum: Option<u64>,
    is_singleton: bool,
    /// Map `(locale, attributes)` -> index in `payloads`.
    exact: HashMap<(String, String), u32>,
    /// Sorted list for prefix-match attribute queries (`attributes_prefix_match`).
    sorted: Vec<(String, String, u32)>,
}

struct RawBlobProvider {
    payloads: Arc<[Vec<u8>]>,
    markers: HashMap<[u8; 4], MarkerIndex>,
}

impl RawBlobProvider {
    fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < MAGIC.len() || &bytes[..MAGIC.len()] != MAGIC {
            return Err("invalid icu.postcard magic header".into());
        }
        let wire: BlobWire = postcard::from_bytes(&bytes[MAGIC.len()..])
            .map_err(|e| format!("decode icu.postcard: {e}"))?;
        let mut markers = HashMap::with_capacity(wire.markers.len());
        for m in wire.markers {
            let mut exact = HashMap::with_capacity(m.entries.len());
            for (loc, attr, idx) in &m.entries {
                exact.insert((loc.clone(), attr.clone()), *idx);
            }
            markers.insert(
                m.hash,
                MarkerIndex {
                    checksum: m.checksum,
                    is_singleton: m.is_singleton,
                    exact,
                    sorted: m.entries,
                },
            );
        }
        Ok(Self {
            payloads: wire.payloads.into(),
            markers,
        })
    }

    fn lookup(&self, m: &MarkerIndex, loc: &str, attr: &str, prefix_match: bool) -> Option<&[u8]> {
        if let Some(&idx) = m.exact.get(&(loc.to_string(), attr.to_string())) {
            return self.payloads.get(idx as usize).map(Vec::as_slice);
        }
        if prefix_match {
            for (eloc, eattr, idx) in &m.sorted {
                if eloc == loc && eattr.starts_with(attr) {
                    return self.payloads.get(*idx as usize).map(Vec::as_slice);
                }
            }
        }
        None
    }
}

impl DynamicDataProvider<BufferMarker> for RawBlobProvider {
    fn load_data(
        &self,
        marker: DataMarkerInfo,
        req: DataRequest,
    ) -> Result<DataResponse<BufferMarker>, DataError> {
        let Some(m) = self.markers.get(&marker.id.hashed().to_bytes()) else {
            return Err(DataErrorKind::MarkerNotFound.with_req(marker, req));
        };
        let bytes = if m.is_singleton {
            m.sorted
                .first()
                .and_then(|(_, _, idx)| self.payloads.get(*idx as usize).map(Vec::as_slice))
        } else {
            let loc = req.id.locale.to_string();
            let attr = req.id.marker_attributes.as_str();
            self.lookup(m, &loc, attr, req.metadata.attributes_prefix_match)
        };
        let Some(slice) = bytes else {
            return Err(DataErrorKind::IdentifierNotFound.with_req(marker, req));
        };
        let mut metadata = DataResponseMetadata::default();
        metadata.buffer_format = Some(BufferFormat::Postcard1);
        metadata.checksum = m.checksum;
        Ok(DataResponse {
            payload: DataPayload::from_owned_buffer(slice.to_vec().into_boxed_slice()),
            metadata,
        })
    }
}

/// `icu4x` `BufferProvider` backed by a `.postcard` blob with CLDR locale fallback.
pub struct PostcardBlobProvider {
    raw: RawBlobProvider,
    fallbacker: Option<LocaleFallbacker>,
}

impl PostcardBlobProvider {
    /// Load a `.postcard` blob and initialize its embedded `LocaleFallbacker` if present.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let raw = RawBlobProvider::from_bytes(bytes)?;
        let fallbacker = LocaleFallbacker::try_new_with_buffer_provider(&raw).ok();
        Ok(Self { raw, fallbacker })
    }

    /// Number of markers indexed in this blob.
    pub fn marker_count(&self) -> usize {
        self.raw.markers.len()
    }

    /// Number of unique deduplicated postcard payloads in this blob.
    pub fn unique_payload_count(&self) -> usize {
        self.raw.payloads.len()
    }

    /// Return `(marker_hash_hex, entry_count, unique_payload_bytes)` sorted descending by bytes.
    pub fn marker_byte_breakdown(&self) -> Vec<(String, usize, usize)> {
        let mut out = Vec::with_capacity(self.raw.markers.len());
        for (hash, m) in &self.raw.markers {
            let mut seen = HashSet::new();
            let mut bytes = 0usize;
            for (_, _, idx) in &m.sorted {
                if seen.insert(*idx) {
                    if let Some(p) = self.raw.payloads.get(*idx as usize) {
                        bytes += p.len();
                    }
                }
            }
            out.push((
                format!(
                    "{:02x}{:02x}{:02x}{:02x}",
                    hash[0], hash[1], hash[2], hash[3]
                ),
                m.sorted.len(),
                bytes,
            ));
        }
        out.sort_by(|a, b| b.2.cmp(&a.2));
        out
    }
}

impl DynamicDataProvider<BufferMarker> for PostcardBlobProvider {
    fn load_data(
        &self,
        marker: DataMarkerInfo,
        req: DataRequest,
    ) -> Result<DataResponse<BufferMarker>, DataError> {
        let Some(m) = self.raw.markers.get(&marker.id.hashed().to_bytes()) else {
            return Err(DataErrorKind::MarkerNotFound.with_req(marker, req));
        };
        if m.is_singleton {
            let Some(slice) = m
                .sorted
                .first()
                .and_then(|(_, _, idx)| self.raw.payloads.get(*idx as usize).map(Vec::as_slice))
            else {
                return Err(DataErrorKind::IdentifierNotFound.with_req(marker, req));
            };
            let mut metadata = DataResponseMetadata::default();
            metadata.buffer_format = Some(BufferFormat::Postcard1);
            metadata.checksum = m.checksum;
            return Ok(DataResponse {
                payload: DataPayload::from_owned_buffer(slice.to_vec().into_boxed_slice()),
                metadata,
            });
        }

        let attr = req.id.marker_attributes.as_str();
        let prefix = req.metadata.attributes_prefix_match;
        let loc_str = req.id.locale.to_string();
        if let Some(slice) = self.raw.lookup(m, &loc_str, attr, prefix) {
            let mut metadata = DataResponseMetadata::default();
            metadata.buffer_format = Some(BufferFormat::Postcard1);
            metadata.checksum = m.checksum;
            return Ok(DataResponse {
                payload: DataPayload::from_owned_buffer(slice.to_vec().into_boxed_slice()),
                metadata,
            });
        }

        if let Some(fb) = &self.fallbacker {
            let cfg_fb = fb.for_config(marker.fallback_config);
            let mut iter = cfg_fb.fallback_for(req.id.locale.clone());
            loop {
                let candidate = iter.get().to_string();
                if let Some(slice) = self.raw.lookup(m, &candidate, attr, prefix) {
                    let mut metadata = DataResponseMetadata::default();
                    metadata.buffer_format = Some(BufferFormat::Postcard1);
                    metadata.checksum = m.checksum;
                    metadata.locale = Some(iter.take());
                    return Ok(DataResponse {
                        payload: DataPayload::from_owned_buffer(slice.to_vec().into_boxed_slice()),
                        metadata,
                    });
                }
                if iter.get().is_unknown() {
                    break;
                }
                iter.step();
            }
        }

        // Last resort: check `"und"` root entry directly when fallbacker is absent.
        if let Some(slice) = self.raw.lookup(m, "und", attr, prefix) {
            let mut metadata = DataResponseMetadata::default();
            metadata.buffer_format = Some(BufferFormat::Postcard1);
            metadata.checksum = m.checksum;
            return Ok(DataResponse {
                payload: DataPayload::from_owned_buffer(slice.to_vec().into_boxed_slice()),
                metadata,
            });
        }

        Err(DataErrorKind::IdentifierNotFound.with_req(marker, req))
    }
}
