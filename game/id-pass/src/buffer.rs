use crate::encoding::{decode_id, IdError};
use crate::table::ProducerIdTable;
use exact_game_core::{Entity, Owner};
use exact_game_data::{shared_sort_by, OrderedMap};
use exact_game_render_core::LookReport;
use exact_gpu_device::{Format, ReplyBody};

/// Borrowed target matching `Owner::Entity` or `Owner::Instance` without allocating `Rc<[u8]>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerRef<'a> {
    Entity(Entity),
    Instance { scope: (u32, u32), key: &'a [u8] },
}

impl<'a> OwnerRef<'a> {
    pub fn matches(&self, owner: &Owner) -> bool {
        match (*self, owner) {
            (Self::Entity(a), Owner::Entity(b)) => a == *b,
            (Self::Instance { scope: sa, key: ka }, Owner::Instance { scope: sb, key: kb }) => {
                sa == *sb && ka == kb.as_ref()
            }
            _ => false,
        }
    }
}

/// Exact hit returned by [`IdBuffer::pick`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickHit {
    pub id: u32,
    pub owner: Owner,
    pub producer: String,
}

/// Exact per-owner pixel coverage computed from an [`IdBuffer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExactCoverage {
    pub visible_pixels: u64,
    pub total_pixels: u64,
    /// `[min_x, min_y, max_x_exclusive, max_y_exclusive]`.
    pub bounds: [u32; 4],
}

/// Exact visibility autopsy upgrading `LookReport` with GPU ID-buffer pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExactVisibility {
    Visible {
        visible_pixels: u64,
        total_pixels: u64,
        bounds: [u32; 4],
        has_translucent_parts: bool,
    },
    OccludedBy {
        occluders: Vec<(Owner, u64)>,
    },
    TranslucentUnattributed,
    ZeroExtent,
    OffScreen,
    RejectedByProducer {
        producer: String,
        reason: String,
    },
    AbsentFromReport,
}

/// Tightly-packed RGBA8 object-ID readback buffer (top-left origin).
#[derive(Clone, Debug)]
pub struct IdBuffer {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl IdBuffer {
    /// Constructs an [`IdBuffer`] from tightly-packed `Rgba8Unorm` bytes.
    pub fn from_rgba8(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, IdError> {
        if width == 0 || height == 0 {
            return Err(IdError::InvalidDimensions { width, height });
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(IdError::InvalidDimensions { width, height })?;
        if rgba.len() != expected {
            return Err(IdError::ByteLengthMismatch {
                expected,
                actual: rgba.len(),
            });
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Unpacks a row-padded `Rgba8Unorm` staging buffer into an [`IdBuffer`].
    pub fn from_strided(
        width: u32,
        height: u32,
        bytes_per_row: usize,
        raw: &[u8],
    ) -> Result<Self, IdError> {
        if width == 0 || height == 0 {
            return Err(IdError::InvalidDimensions { width, height });
        }
        let min_row = (width as usize)
            .checked_mul(4)
            .ok_or(IdError::InvalidDimensions { width, height })?;
        if bytes_per_row < min_row {
            return Err(IdError::StrideTooSmall {
                bytes_per_row,
                min_row,
            });
        }
        let needed = bytes_per_row
            .checked_mul(height as usize)
            .ok_or(IdError::InvalidDimensions { width, height })?;
        if raw.len() < needed {
            return Err(IdError::ByteLengthMismatch {
                expected: needed,
                actual: raw.len(),
            });
        }
        let mut rgba = Vec::with_capacity(min_row * height as usize);
        for y in 0..height as usize {
            let start = y * bytes_per_row;
            rgba.extend_from_slice(&raw[start..start + min_row]);
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Validates a [`ReplyBody::Readback`] from `exact-gpu-device`, refusing
    /// non-`Rgba8Unorm` formats so channel swaps or sRGB transfer never corrupt IDs.
    pub fn from_readback(reply: &ReplyBody) -> Result<Self, IdError> {
        match reply {
            ReplyBody::Readback {
                width,
                height,
                format,
                bytes,
                ..
            } => {
                if *format != Format::Rgba8Unorm {
                    return Err(IdError::WrongFormat(*format));
                }
                Self::from_rgba8(*width, *height, bytes.clone())
            }
            _ => Err(IdError::InvalidDimensions {
                width: 0,
                height: 0,
            }),
        }
    }

    pub fn dimensions(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub(crate) fn pixel_rgba(&self, x: u32, y: u32) -> [u8; 4] {
        let off = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        [
            self.rgba[off],
            self.rgba[off + 1],
            self.rgba[off + 2],
            self.rgba[off + 3],
        ]
    }

    /// Picks the exact owner at top-left pixel `(x, y)`. Refuses corrupt pixels,
    /// unregistered IDs, and translucent attribution.
    pub fn pick(
        &self,
        x: u32,
        y: u32,
        table: &ProducerIdTable,
    ) -> Result<Option<PickHit>, IdError> {
        if x >= self.width || y >= self.height {
            return Ok(None);
        }
        let Some(id) = decode_id(self.pixel_rgba(x, y))? else {
            return Ok(None);
        };
        let rec = table.get(id).ok_or(IdError::UnregisteredId(id))?;
        if !rec.opaque {
            return Err(IdError::TranslucentAttributed { id });
        }
        Ok(Some(PickHit {
            id,
            owner: rec.owner.clone(),
            producer: rec.producer.clone(),
        }))
    }

    /// Counts exact visible pixels per owner inside `[x..x+w, y..y+h]`, sorted
    /// descending by pixel count then canonically by `Owner`.
    pub fn pick_region(
        &self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        table: &ProducerIdTable,
    ) -> Result<Vec<(Owner, u64)>, IdError> {
        let x0 = x.min(self.width);
        let y0 = y.min(self.height);
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        let mut counts: OrderedMap<Owner, u64> = OrderedMap::new();
        for py in y0..y1 {
            for px in x0..x1 {
                if let Some(hit) = self.pick(px, py, table)? {
                    if let Some(v) = counts.get_mut(&hit.owner) {
                        *v += 1;
                    } else {
                        counts.insert(hit.owner, 1);
                    }
                }
            }
        }
        let mut out: Vec<(Owner, u64)> = counts.iter().map(|(k, &v)| (k.clone(), v)).collect();
        shared_sort_by(&mut out, |a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(out)
    }

    /// Computes exact per-owner pixel coverage across the entire buffer (zero `BTreeMap`).
    pub fn coverage(
        &self,
        table: &ProducerIdTable,
    ) -> Result<Vec<(Owner, ExactCoverage)>, IdError> {
        let total_pixels = u64::from(self.width) * u64::from(self.height);
        let mut map: OrderedMap<Owner, ExactCoverage> = OrderedMap::new();
        for py in 0..self.height {
            for px in 0..self.width {
                if let Some(hit) = self.pick(px, py, table)? {
                    if let Some(cov) = map.get_mut(&hit.owner) {
                        cov.visible_pixels += 1;
                        cov.bounds[0] = cov.bounds[0].min(px);
                        cov.bounds[1] = cov.bounds[1].min(py);
                        cov.bounds[2] = cov.bounds[2].max(px + 1);
                        cov.bounds[3] = cov.bounds[3].max(py + 1);
                    } else {
                        map.insert(
                            hit.owner,
                            ExactCoverage {
                                visible_pixels: 1,
                                total_pixels,
                                bounds: [px, py, px + 1, py + 1],
                            },
                        );
                    }
                }
            }
        }
        Ok(map.iter().map(|(k, &v)| (k.clone(), v)).collect())
    }
}

fn pixel_range(from: f32, to: f32, limit: u32) -> (u32, u32) {
    // Matches `game/render-core/tests/common/device.rs:116-120` and `game/session/src/report.rs:28-31`.
    let first = (from - 0.5).ceil().max(0.0) as u32;
    let end = ((to - 0.5).ceil().max(0.0) as u32).min(limit);
    (first.min(limit), end)
}

/// Upgrades a conservative `LookReport` audit with exact GPU ID-buffer pixels.
pub fn audit_visibility(
    report: &LookReport,
    id_buffer: &IdBuffer,
    table: &ProducerIdTable,
    target: OwnerRef<'_>,
) -> Result<ExactVisibility, IdError> {
    if id_buffer.dimensions() != report.pixels {
        return Err(IdError::ViewportMismatch {
            buffer: id_buffer.dimensions(),
            report: report.pixels,
        });
    }

    let seen_records: Vec<_> = report
        .seen
        .iter()
        .filter(|s| target.matches(&s.owner))
        .collect();
    if seen_records.is_empty() {
        if let Some(rej) = report.rejected.iter().find(|r| target.matches(&r.owner)) {
            return Ok(ExactVisibility::RejectedByProducer {
                producer: rej.producer.to_string(),
                reason: rej.reason.to_string(),
            });
        }
        return Ok(ExactVisibility::AbsentFromReport);
    }

    let [w, h] = id_buffer.dimensions();
    let total_pixels = u64::from(w) * u64::from(h);
    let mut any_non_zero_extent = false;
    let mut any_on_screen = false;
    let mut visible_pixels = 0u64;
    let mut bounds = [w, h, 0, 0];
    let mut occluders: OrderedMap<Owner, u64> = OrderedMap::new();

    for rec in &seen_records {
        let [l, t, r, b] = rec.placed.rect;
        if !l.is_finite() || !t.is_finite() || !r.is_finite() || !b.is_finite() || r <= l || b <= t
        {
            continue;
        }
        any_non_zero_extent = true;
        if r <= 0.0 || b <= 0.0 || l >= w as f32 || t >= h as f32 {
            continue;
        }
        any_on_screen = true;
        let (x0, x1) = pixel_range(l, r, w);
        let (y0, y1) = pixel_range(t, b, h);
        for py in y0..y1 {
            for px in x0..x1 {
                if let Some(hit) = id_buffer.pick(px, py, table)? {
                    if target.matches(&hit.owner) {
                        visible_pixels += 1;
                        bounds[0] = bounds[0].min(px);
                        bounds[1] = bounds[1].min(py);
                        bounds[2] = bounds[2].max(px + 1);
                        bounds[3] = bounds[3].max(py + 1);
                    } else if let Some(c) = occluders.get_mut(&hit.owner) {
                        *c += 1;
                    } else {
                        occluders.insert(hit.owner, 1);
                    }
                }
            }
        }
    }

    if !any_non_zero_extent {
        return Ok(ExactVisibility::ZeroExtent);
    }
    if !any_on_screen {
        return Ok(ExactVisibility::OffScreen);
    }
    let has_translucent_parts = table.has_translucent(|o| target.matches(o));
    if visible_pixels > 0 {
        return Ok(ExactVisibility::Visible {
            visible_pixels,
            total_pixels,
            bounds,
            has_translucent_parts,
        });
    }
    if has_translucent_parts && occluders.is_empty() {
        return Ok(ExactVisibility::TranslucentUnattributed);
    }
    let mut occ_vec: Vec<(Owner, u64)> = occluders.iter().map(|(k, &v)| (k.clone(), v)).collect();
    shared_sort_by(&mut occ_vec, |a, b| {
        b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
    });
    Ok(ExactVisibility::OccludedBy { occluders: occ_vec })
}
