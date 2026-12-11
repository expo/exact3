//! Deterministic baked asset facts, fit contracts, and static foot-pivot
//! normalization (LLP 1183.015 A4).
//!
//! Static rigid models (`EXAR` version 1) expose world-space bounds and may be
//! normalized deterministically to a bottom-center foot pivot. Animated/skinned
//! models (`EXAR` version 2) keep vertices in local joint space with inverse-bind
//! matrices, so vertex-only normalization refuses them cleanly (`A-fit`).

use crate::gltf::{self, BakedModel};
use crate::wav;
use crate::Fault;
use exact_game_asset::animation::AnimatedModel;
use exact_game_asset::model::{self, ModelRecord, HEADER, PART, VERTEX};

/// Geometric and structural summary extracted from a baked model record.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelFacts {
    pub animated: bool,
    pub bytes: usize,
    pub vertices: u32,
    pub triangles: u32,
    pub parts: u32,
    pub materials: u32,
    pub nodes: u32,
    pub pictures: u32,
    pub clips: usize,
    /// Model-space AABB minimum `[x, y, z]` in metres (`None` for animated local-space meshes).
    pub bounds_min: Option<[f32; 3]>,
    /// Model-space AABB maximum `[x, y, z]` in metres (`None` for animated local-space meshes).
    pub bounds_max: Option<[f32; 3]>,
    /// Extents `max - min` in metres (`None` for animated local-space meshes).
    pub extents: Option<[f32; 3]>,
    /// Offset from `(0, 0, 0)` to the bottom-center foot pivot `(center_x, min_y, center_z)`.
    pub foot_pivot_offset: Option<[f32; 3]>,
}

/// Summary extracted from a decoded PCM WAV file.
#[derive(Clone, Debug, PartialEq)]
pub struct WavFacts {
    pub rate: u32,
    pub channels: u8,
    pub frames: usize,
    pub duration_seconds: f32,
    /// Normalized peak amplitude in `[0.0, 1.0]`.
    pub peak: f32,
    /// Count of samples hitting full-scale integer extremes (`i16::MIN` or `i16::MAX`).
    pub full_scale_samples: usize,
    /// Maximum per-channel normalized jump from last frame to first frame.
    pub loop_seam_delta: f32,
}

/// Declarative fit contract for static baked 3D assets.
#[derive(Clone, Debug, PartialEq)]
pub struct FitContract {
    pub min_height_m: Option<f32>,
    pub max_height_m: Option<f32>,
    pub max_extent_m: Option<f32>,
    pub max_triangles: Option<u32>,
    pub max_foot_pivot_offset_m: Option<f32>,
}

impl FitContract {
    /// Checks `facts` against this contract, returning every violation as an `A-fit` fault.
    pub fn check(&self, path: &str, facts: &ModelFacts) -> Result<(), Vec<Fault>> {
        let mut faults = Vec::new();
        if let Some(max_tris) = self.max_triangles {
            if facts.triangles > max_tris {
                faults.push(Fault::new(
                    "A-fit",
                    format!(
                        "{path}: has {} triangles, exceeding fit contract max {max_tris}",
                        facts.triangles
                    ),
                    "decimate the mesh or raise max_triangles in the fit contract",
                ));
            }
        }
        if let Some(ext) = facts.extents {
            let height = ext[1];
            let max_axis = ext[0].max(ext[1]).max(ext[2]);
            if let Some(min_h) = self.min_height_m {
                if height < min_h {
                    faults.push(Fault::new(
                        "A-fit",
                        format!(
                            "{path}: height {height:.4} m is below fit contract min {min_h:.4} m"
                        ),
                        "export in metres or run static normalization",
                    ));
                }
            }
            if let Some(max_h) = self.max_height_m {
                if height > max_h {
                    faults.push(Fault::new(
                        "A-fit",
                        format!(
                            "{path}: height {height:.4} m exceeds fit contract max {max_h:.4} m"
                        ),
                        "export in metres (check cm-to-m scale) or run static normalization",
                    ));
                }
            }
            if let Some(max_ext) = self.max_extent_m {
                if max_axis > max_ext {
                    faults.push(Fault::new(
                        "A-fit",
                        format!(
                            "{path}: max extent {max_axis:.4} m exceeds fit contract max {max_ext:.4} m"
                        ),
                        "rescale the model to metres",
                    ));
                }
            }
        }
        if let (Some(max_off), Some(off)) = (self.max_foot_pivot_offset_m, facts.foot_pivot_offset)
        {
            let dist = (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt();
            if dist > max_off {
                faults.push(Fault::new(
                    "A-fit",
                    format!(
                        "{path}: foot pivot offset ({:.4}, {:.4}, {:.4}) m (distance {dist:.4} m) exceeds max {max_off:.4} m",
                        off[0], off[1], off[2]
                    ),
                    "re-center the model on its base or run normalize_static_record",
                ));
            }
        }
        if faults.is_empty() {
            Ok(())
        } else {
            Err(faults)
        }
    }
}

fn u32_le(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn f32_le(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn write_f32_le(bytes: &mut [u8], at: usize, value: f32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Extracts deterministic [`ModelFacts`] from a [`BakedModel`].
pub fn baked_model_facts(baked: &BakedModel) -> Result<ModelFacts, Fault> {
    let bytes = &baked.record;
    if bytes.len() < HEADER || &bytes[..4] != b"EXAR" || bytes[4] != 5 {
        return Err(Fault::new(
            "A-fit",
            "bytes are not a valid EXAR model record".into(),
            "bake the glTF model first",
        ));
    }
    let version = bytes[5];
    if version == 2 {
        let anim = AnimatedModel::read(bytes).map_err(|err| {
            Fault::new(
                "A-fit",
                format!("animated model record invalid: {err:?}"),
                "re-bake the glTF asset",
            )
        })?;
        let [vertices, indices, parts, materials, nodes, pictures] = anim.geometry.counts();
        return Ok(ModelFacts {
            animated: true,
            bytes: bytes.len(),
            vertices,
            triangles: indices / 3,
            parts,
            materials,
            nodes,
            pictures,
            clips: anim.clip_count() as usize,
            bounds_min: None,
            bounds_max: None,
            extents: None,
            foot_pivot_offset: None,
        });
    }

    let rec = ModelRecord::read(bytes).map_err(|err| {
        Fault::new(
            "A-fit",
            format!("rigid model record invalid: {err:?}"),
            "re-bake the glTF asset",
        )
    })?;
    let [vertices, indices, parts, materials, nodes, pictures] = rec.counts();

    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p_idx in 0..parts {
        let part = rec.part(p_idx).expect("part in range");
        for axis in 0..3 {
            min[axis] = min[axis].min(part.bounds[0][axis]);
            max[axis] = max[axis].max(part.bounds[1][axis]);
        }
    }
    let extents = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    let foot_pivot_offset = [(min[0] + max[0]) * 0.5, min[1], (min[2] + max[2]) * 0.5];

    Ok(ModelFacts {
        animated: false,
        bytes: bytes.len(),
        vertices,
        triangles: indices / 3,
        parts,
        materials,
        nodes,
        pictures,
        clips: baked.clips.len(),
        bounds_min: Some(min),
        bounds_max: Some(max),
        extents: Some(extents),
        foot_pivot_offset: Some(foot_pivot_offset),
    })
}

/// Bakes raw glTF/GLB bytes and extracts [`ModelFacts`].
pub fn model_facts(bytes: &[u8], path: &str) -> Result<ModelFacts, Fault> {
    let baked = gltf::bake(bytes, path)?;
    baked_model_facts(&baked)
}

/// Deterministically scales (`scale > 0`) and shifts a static rigid model record so
/// its bottom-center foot pivot sits at `(0, 0, 0)`.
///
/// Explicitly refuses animated/skinned records (`EXAR` version 2) so inverse-bind
/// matrices and animation channels are never invalidated.
pub fn normalize_static_record(record: &[u8], scale: f32) -> Result<Vec<u8>, Fault> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(Fault::new(
            "A-fit",
            format!("normalization scale {scale} must be finite and positive"),
            "pass a positive finite metre scale",
        ));
    }
    if record.len() < HEADER || &record[..4] != b"EXAR" || record[4] != 5 {
        return Err(Fault::new(
            "A-fit",
            "bytes are not a valid EXAR model record".into(),
            "bake the glTF model first",
        ));
    }
    if record[5] != 1 {
        return Err(Fault::new(
            "A-fit",
            "cannot vertex-normalize an animated or skinned model (EXAR v2)".into(),
            "normalize the rig in its source asset so inverse-bind matrices stay aligned",
        ));
    }

    let rec = ModelRecord::read(record).map_err(|e| {
        Fault::new(
            "A-fit",
            format!("rigid model record invalid: {e:?}"),
            "re-bake the glTF asset",
        )
    })?;
    let vertex_count = u32_le(record, 8) as usize;
    let index_count = u32_le(record, 12) as usize;
    let part_count = u32_le(record, 16);

    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p_idx in 0..part_count {
        let part = rec.part(p_idx).expect("part in range");
        for axis in 0..3 {
            min[axis] = min[axis].min(part.bounds[0][axis]);
            max[axis] = max[axis].max(part.bounds[1][axis]);
        }
    }
    let pivot = [(min[0] + max[0]) * 0.5, min[1], (min[2] + max[2]) * 0.5];

    let mut out = record.to_vec();
    let v_start = HEADER;
    for v_idx in 0..vertex_count {
        let base = v_start + v_idx * VERTEX;
        for (axis, &pivot_v) in pivot.iter().enumerate() {
            let p = (f32_le(&out, base + axis * 4) - pivot_v) * scale;
            write_f32_le(&mut out, base + axis * 4, p);
        }
    }

    // Recompute exact per-part bounds directly from the transformed vertices so
    // ModelRecord::read's containment invariant holds bit-for-bit.
    let p_start = HEADER + vertex_count * VERTEX + index_count * 4;
    for p_idx in 0..part_count {
        let part = rec.part(p_idx).expect("part in range");
        let mut pmin = [f32::INFINITY; 3];
        let mut pmax = [f32::NEG_INFINITY; 3];
        let first_v = part.vertices[0] as usize;
        let count_v = part.vertices[1] as usize;
        for v_idx in first_v..first_v + count_v {
            let base = v_start + v_idx * VERTEX;
            for axis in 0..3 {
                let val = f32_le(&out, base + axis * 4);
                pmin[axis] = pmin[axis].min(val);
                pmax[axis] = pmax[axis].max(val);
            }
        }
        let p_off = p_start + p_idx as usize * PART;
        for axis in 0..3 {
            write_f32_le(&mut out, p_off + 24 + axis * 4, pmin[axis]);
            write_f32_le(&mut out, p_off + 36 + axis * 4, pmax[axis]);
        }
    }

    // Re-validate every ModelRecord invariant before returning.
    ModelRecord::read(&out).map_err(|e| {
        Fault::new(
            "A-fit",
            format!("normalized model failed validation: {e:?}"),
            "inspect source vertex positions for extreme ranges",
        )
    })?;
    let _ = model::MAX_BYTES;
    Ok(out)
}

/// Extracts deterministic [`WavFacts`] from raw PCM WAV bytes.
pub fn wav_facts(bytes: &[u8]) -> Result<WavFacts, Fault> {
    let sound = wav::decode(bytes).map_err(|msg| {
        Fault::new(
            "A-decode",
            format!("wav decode failed: {msg}"),
            "export uncompressed PCM WAV (8/16/24/32-bit int or 32-bit float)",
        )
    })?;
    let ch = usize::from(sound.channels.max(1));
    let frames = sound.samples.len() / ch;
    let duration_seconds = if sound.rate > 0 {
        frames as f32 / sound.rate as f32
    } else {
        0.0
    };
    let mut peak = 0.0_f32;
    let mut full_scale_samples = 0_usize;
    for &s in &sound.samples {
        if s == i16::MIN || s == i16::MAX {
            full_scale_samples += 1;
        }
        let a = (f32::from(s) / 32_768.0).abs().min(1.0);
        if a > peak {
            peak = a;
        }
    }
    let loop_seam_delta = if frames >= 2 {
        let last = (frames - 1) * ch;
        let mut max_d = 0.0_f32;
        for c in 0..ch {
            let a = f32::from(sound.samples[c]) / 32_768.0;
            let b = f32::from(sound.samples[last + c]) / 32_768.0;
            max_d = max_d.max((b - a).abs());
        }
        max_d
    } else {
        0.0
    };
    Ok(WavFacts {
        rate: sound.rate,
        channels: sound.channels,
        frames,
        duration_seconds,
        peak,
        full_scale_samples,
        loop_seam_delta,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pcm16_wav(rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_bytes = (samples.len() * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        for &s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    fn read_plant_life_barrel_glb() -> Vec<u8> {
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/plant-life");
        if let Ok(bytes) = std::fs::read(fixture.join("assets/art/barrel.glb")) {
            return bytes;
        }
        let thread: String = format!("{:?}", std::thread::current().id())
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        let dir = std::env::temp_dir().join(format!(
            "exact-asset-bake-barrel-{}-{thread}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let art = dir.join("art");
        let run = std::process::Command::new("bun")
            .arg(fixture.join("art/art.mjs"))
            .arg(&art)
            .output();
        let bytes = run
            .as_ref()
            .ok()
            .filter(|out| out.status.success())
            .map(|_| std::fs::read(art.join("barrel.glb")));
        let _ = std::fs::remove_dir_all(&dir);
        let out = run.expect("bun runs plant-life art/art.mjs");
        assert!(
            out.status.success(),
            "art.mjs failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        bytes
            .expect("art.mjs succeeded")
            .expect("read generated plant-life barrel.glb")
    }

    fn assert_static_model_fit_and_normalization(bytes: &[u8], model: &str) -> ModelFacts {
        let baked = gltf::bake(bytes, model).expect("bake model");
        let facts = baked_model_facts(&baked).expect("facts");
        assert!(!facts.animated);
        assert!(facts.triangles > 0);
        let ext = facts.extents.expect("static extents");
        assert!(
            ext[1] > 0.05 && ext[1] < 5.0,
            "unexpected {model} height: {ext:?}"
        );

        // The model fits this contract before normalization.
        let ok_contract = FitContract {
            min_height_m: Some(0.05),
            max_height_m: Some(5.0),
            max_extent_m: Some(5.0),
            max_triangles: Some(50_000),
            max_foot_pivot_offset_m: None,
        };
        ok_contract.check(model, &facts).unwrap();

        // Seeded failing contract: unrealistically tiny max_height_m must refuse with A-fit.
        let strict = FitContract {
            min_height_m: None,
            max_height_m: Some(0.001),
            max_extent_m: None,
            max_triangles: None,
            max_foot_pivot_offset_m: None,
        };
        let faults = strict.check(model, &facts).unwrap_err();
        assert_eq!(faults[0].id, "A-fit");

        // Static foot-pivot normalization recenters base to (0, 0, 0) and scales cleanly.
        let norm_bytes = normalize_static_record(&baked.record, 2.0).expect("normalize");
        let norm_baked = BakedModel {
            record: norm_bytes,
            pictures: vec![],
            clips: vec![],
        };
        let norm_facts = baked_model_facts(&norm_baked).expect("norm facts");
        let norm_off = norm_facts.foot_pivot_offset.expect("pivot");
        assert!(norm_off.iter().all(|v| v.abs() < 1e-4), "off={norm_off:?}");
        let norm_ext = norm_facts.extents.expect("ext");
        assert!((norm_ext[1] - ext[1] * 2.0).abs() < 1e-3);
        facts
    }

    #[test]
    fn real_plant_life_barrel_facts_fit_contract_and_normalization() {
        let bytes = read_plant_life_barrel_glb();
        assert_static_model_fit_and_normalization(&bytes, "art/barrel.glb");
    }

    #[test]
    fn lantern_isle_crate_facts_fit_contract_and_normalization() {
        let bytes = include_bytes!("../../fixtures/lantern-isle/art/crate.gltf");
        let facts = assert_static_model_fit_and_normalization(bytes, "art/crate.gltf");
        assert!(facts.foot_pivot_offset.expect("original pivot")[1].abs() > 0.05);
    }

    #[test]
    fn animated_v2_model_facts_reads_embedded_geometry_counts_and_checks_fit_contract() {
        let hex = include_str!("../../clips/tests/fixtures/indexed.hex");
        let bytes: Vec<u8> = hex
            .split_whitespace()
            .flat_map(|line| {
                (0..line.len())
                    .step_by(2)
                    .map(move |i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
            })
            .collect();
        let anim = AnimatedModel::read(&bytes).expect("valid animated EXAR v2 fixture");
        let expected = anim.geometry.counts();
        let expected_clips = anim.clip_count() as usize;
        let header_geom_bytes = u32_le(&bytes, 8);
        assert_ne!(
            header_geom_bytes, expected[0],
            "fixture must distinguish EXAR v2 geometry_bytes from vertex count"
        );

        let baked = BakedModel {
            record: bytes,
            pictures: vec![],
            clips: vec![],
        };
        let facts = baked_model_facts(&baked).expect("animated facts");
        assert!(facts.animated);
        assert_eq!(facts.vertices, expected[0]);
        assert_eq!(facts.triangles, expected[1] / 3);
        assert_eq!(facts.parts, expected[2]);
        assert_eq!(facts.materials, expected[3]);
        assert_eq!(facts.nodes, expected[4]);
        assert_eq!(facts.pictures, expected[5]);
        assert_eq!(facts.clips, expected_clips);
        assert!(facts.bounds_min.is_none());

        let too_many_tris = FitContract {
            min_height_m: None,
            max_height_m: None,
            max_extent_m: None,
            max_triangles: Some(facts.triangles.saturating_sub(1)),
            max_foot_pivot_offset_m: None,
        };
        let faults = too_many_tris.check("art/animated.glb", &facts).unwrap_err();
        assert_eq!(faults[0].id, "A-fit");
    }

    #[test]
    fn refuses_vertex_normalization_on_animated_v2_record() {
        let mut fake_v2 = vec![0u8; HEADER];
        fake_v2[..4].copy_from_slice(b"EXAR");
        fake_v2[4] = 5;
        fake_v2[5] = 2; // EXAR animated v2
        let fault = normalize_static_record(&fake_v2, 1.0).unwrap_err();
        assert_eq!(fault.id, "A-fit");
        assert!(fault.message.contains("animated"));
    }

    #[test]
    fn wav_facts_reports_clipping_and_loop_seam() {
        let samples = vec![-32_768_i16, 0, 16_000, 32_767];
        let wav = make_pcm16_wav(48_000, &samples);
        let facts = wav_facts(&wav).expect("wav facts");
        assert_eq!(facts.rate, 48_000);
        assert_eq!(facts.channels, 1);
        assert_eq!(facts.frames, 4);
        assert_eq!(facts.full_scale_samples, 2);
        assert!(facts.loop_seam_delta > 1.9);
    }
}
