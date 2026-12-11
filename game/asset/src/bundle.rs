//! Compact content-addressed multi-family asset bundle (`EXASBND1`, LLP 1226.001 D3).
//!
//! Packages one or more baked [`crate::Catalogue`] families (for example `Rgba8`
//! fallback alongside `Astc4x4`) and a single deduplicated content-addressed
//! record store into a flat byte slice for mobile world delivery, validating
//! magic, lengths, every record digest, and catalogue completeness before
//! shelving.

use crate::model_picture::Encoding;
use crate::{Catalogue, Kind, Refused};
use exact_game_core::data::Hasher;
use exact_gpu_device::{Capabilities, Capability};
use std::collections::BTreeMap;

/// Magic header for `AssetBundle` wire v1.
pub const ASSET_BUNDLE_MAGIC: [u8; 8] = *b"EXASBND1";

/// One encoding family (its [`Encoding`] tag and checked catalogue bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetFamily {
    pub encoding: Encoding,
    pub catalogue: Vec<u8>,
}

/// Measured delivered and resident GPU texture bytes for one bundle family.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FamilyMetrics {
    pub catalogue_bytes: usize,
    pub model_bytes: usize,
    pub model_picture_bytes: usize,
    pub other_bytes: usize,
    pub total_bytes: usize,
    pub gpu_texture_bytes: usize,
}

/// Multi-family baked asset bundle selectable by live GPU [`Capabilities`].
///
/// Shared records (such as rigid/animated `Kind::Model` geometry) are stored
/// once in `records` (sorted by digest) and referenced by both the `Rgba8` and
/// `Astc4x4` catalogues.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetBundle {
    pub families: Vec<AssetFamily>,
    pub records: Vec<(u64, Vec<u8>)>,
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.bytes(bytes);
    h.finish()
}

fn read_u32(bytes: &[u8], at: &mut usize) -> Result<u32, Refused> {
    let end = at.checked_add(4).ok_or(Refused::Short)?;
    let slice = bytes.get(*at..end).ok_or(Refused::Short)?;
    *at = end;
    Ok(u32::from_le_bytes(slice.try_into().unwrap()))
}

fn read_u64(bytes: &[u8], at: &mut usize) -> Result<u64, Refused> {
    let end = at.checked_add(8).ok_or(Refused::Short)?;
    let slice = bytes.get(*at..end).ok_or(Refused::Short)?;
    *at = end;
    Ok(u64::from_le_bytes(slice.try_into().unwrap()))
}

fn read_slice<'a>(bytes: &'a [u8], at: &mut usize, len: usize) -> Result<&'a [u8], Refused> {
    let end = at.checked_add(len).ok_or(Refused::Short)?;
    let slice = bytes.get(*at..end).ok_or(Refused::Short)?;
    *at = end;
    Ok(slice)
}

impl AssetBundle {
    /// Encodes all families and deduplicated records into canonical `EXASBND1` bytes.
    pub fn encode(&self) -> Result<Vec<u8>, Refused> {
        if self.families.is_empty() {
            return Err(Refused::Empty);
        }
        if self.families.len() > u8::MAX as usize {
            return Err(Refused::Overflow);
        }
        let mut by_digest = BTreeMap::<u64, &[u8]>::new();
        for (digest, rec) in &self.records {
            if hash_bytes(rec) != *digest {
                return Err(Refused::Digest);
            }
            if let Some(prev) = by_digest.insert(*digest, rec.as_slice()) {
                if prev != rec.as_slice() {
                    return Err(Refused::Digest);
                }
            }
        }
        let mut seen_encodings = 0u8;
        for fam in &self.families {
            if seen_encodings & fam.encoding.bit() != 0 {
                return Err(Refused::Order);
            }
            seen_encodings |= fam.encoding.bit();
            let cat = Catalogue::read(&fam.catalogue)?;
            for i in 0..cat.len() {
                let entry = cat.entry(i).ok_or(Refused::Short)?;
                if entry.kind == Kind::ModelPicture && entry.keepers != fam.encoding as u32 {
                    return Err(Refused::Field);
                }
                let Some(rec) = by_digest.get(&entry.digest) else {
                    return Err(Refused::Absent);
                };
                if rec.len() != entry.bytes as usize {
                    return Err(Refused::Length);
                }
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(&ASSET_BUNDLE_MAGIC);
        out.push(self.families.len() as u8);
        for fam in &self.families {
            out.push(fam.encoding as u8);
            let cat_len = u32::try_from(fam.catalogue.len()).map_err(|_| Refused::Overflow)?;
            out.extend_from_slice(&cat_len.to_le_bytes());
            out.extend_from_slice(&fam.catalogue);
        }
        let rec_count = u32::try_from(by_digest.len()).map_err(|_| Refused::Overflow)?;
        out.extend_from_slice(&rec_count.to_le_bytes());
        for (digest, rec) in by_digest {
            out.extend_from_slice(&digest.to_le_bytes());
            let rlen = u32::try_from(rec.len()).map_err(|_| Refused::Overflow)?;
            out.extend_from_slice(&rlen.to_le_bytes());
            out.extend_from_slice(rec);
        }
        Ok(out)
    }

    /// Decodes an `EXASBND1` byte slice and verifies every catalogue, record digest,
    /// and catalogue-to-record completeness invariant.
    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        let mut at = 0;
        let magic = read_slice(bytes, &mut at, 8)?;
        if magic != ASSET_BUNDLE_MAGIC {
            return Err(Refused::Magic);
        }
        let count = *bytes.get(at).ok_or(Refused::Short)? as usize;
        at += 1;
        if count == 0 {
            return Err(Refused::Empty);
        }
        let mut families = Vec::with_capacity(count);
        let mut seen_encodings = 0u8;
        for _ in 0..count {
            let enc_byte = *bytes.get(at).ok_or(Refused::Short)?;
            at += 1;
            let encoding = Encoding::from_byte(enc_byte).ok_or(Refused::Field)?;
            if seen_encodings & encoding.bit() != 0 {
                return Err(Refused::Order);
            }
            seen_encodings |= encoding.bit();
            let cat_len = read_u32(bytes, &mut at)? as usize;
            let cat_bytes = read_slice(bytes, &mut at, cat_len)?;
            let cat = Catalogue::read(cat_bytes)?;
            for i in 0..cat.len() {
                let entry = cat.entry(i).ok_or(Refused::Short)?;
                if entry.kind == Kind::ModelPicture && entry.keepers != encoding as u32 {
                    return Err(Refused::Field);
                }
            }
            families.push(AssetFamily {
                encoding,
                catalogue: cat_bytes.to_vec(),
            });
        }
        let rec_count = read_u32(bytes, &mut at)? as usize;
        if rec_count > (bytes.len() - at) / 12 {
            return Err(Refused::Short);
        }
        let mut records = Vec::with_capacity(rec_count);
        let mut prev_digest: Option<u64> = None;
        for _ in 0..rec_count {
            let digest = read_u64(bytes, &mut at)?;
            if prev_digest.is_some_and(|p| p >= digest) {
                return Err(Refused::Order);
            }
            prev_digest = Some(digest);
            let rlen = read_u32(bytes, &mut at)? as usize;
            let rec = read_slice(bytes, &mut at, rlen)?;
            if hash_bytes(rec) != digest {
                return Err(Refused::Digest);
            }
            records.push((digest, rec.to_vec()));
        }
        if at != bytes.len() {
            return Err(Refused::Length);
        }
        for fam in &families {
            let cat = Catalogue::read(&fam.catalogue)?;
            for i in 0..cat.len() {
                let entry = cat.entry(i).ok_or(Refused::Short)?;
                let idx = records
                    .binary_search_by_key(&entry.digest, |r| r.0)
                    .map_err(|_| Refused::Absent)?;
                if records[idx].1.len() != entry.bytes as usize {
                    return Err(Refused::Length);
                }
            }
        }
        Ok(Self { families, records })
    }

    /// Selects the highest-priority family supported by `caps` (following
    /// [`Encoding::PRIORITY`], failing closed with `None` when no family is supported).
    pub fn select(&self, caps: Capabilities) -> Option<&AssetFamily> {
        let supported = |enc: Encoding| match enc {
            Encoding::Rgba8 => true,
            Encoding::Astc4x4 | Encoding::Astc8x8 => caps.has(Capability::TextureCompressionAstc),
            Encoding::Bc7 => caps.has(Capability::TextureCompressionBc),
        };
        Encoding::PRIORITY.into_iter().find_map(|enc| {
            supported(enc)
                .then(|| self.families.iter().find(|f| f.encoding == enc))
                .flatten()
        })
    }

    /// Returns the deduplicated `(digest, record)` list referenced by `family`'s catalogue.
    pub fn records_for(&self, family: &AssetFamily) -> Result<Vec<(u64, Vec<u8>)>, Refused> {
        let cat = Catalogue::read(&family.catalogue)?;
        let mut digests: Vec<u64> = (0..cat.len())
            .filter_map(|i| cat.entry(i))
            .map(|e| e.digest)
            .collect();
        digests.sort_unstable();
        digests.dedup();
        let mut out = Vec::with_capacity(digests.len());
        for d in digests {
            let idx = self
                .records
                .binary_search_by_key(&d, |r| r.0)
                .map_err(|_| Refused::Absent)?;
            out.push(self.records[idx].clone());
        }
        Ok(out)
    }

    /// Computes exact delivered and resident GPU texture bytes for the named `encoding` family.
    pub fn family_metrics(&self, encoding: Encoding) -> Option<FamilyMetrics> {
        let family = self.families.iter().find(|f| f.encoding == encoding)?;
        let cat = Catalogue::read(&family.catalogue).ok()?;
        let mut seen = BTreeMap::<u64, (Kind, usize)>::new();
        for i in 0..cat.len() {
            let entry = cat.entry(i)?;
            seen.entry(entry.digest)
                .or_insert((entry.kind, entry.bytes as usize));
        }
        let mut m = FamilyMetrics {
            catalogue_bytes: family.catalogue.len(),
            ..FamilyMetrics::default()
        };
        for (kind, bytes) in seen.into_values() {
            match kind {
                Kind::Model => m.model_bytes += bytes,
                Kind::ModelPicture => {
                    m.model_picture_bytes += bytes;
                    m.gpu_texture_bytes += bytes.saturating_sub(16);
                }
                _ => m.other_bytes += bytes,
            }
        }
        m.total_bytes = m.catalogue_bytes + m.model_bytes + m.model_picture_bytes + m.other_bytes;
        Some(m)
    }
}
