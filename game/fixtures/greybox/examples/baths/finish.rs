//! The JSON boundary expands names into saved values. A replay never looks
//! up a preset, reads a file or depends on which visitors are visible.
use super::*;
use edit::decimal;
use exact_game_3d::{Material, Override, FINISHES};
use serde_json::{json, Value};

pub type Materials = [Override; hall::PART_COUNT];

impl Shot {
    pub fn material(&self, part: &str) -> Override {
        self.materials[hall::parts()
            .position(|n| n == part)
            .expect("registered part")]
    }
}

fn fields(o: Override) -> Value {
    let mut result = json!({});
    if let Some([r, g, b, _]) = o.base {
        result["tint"] = json!([r, g, b].map(decimal));
    }
    if let Some(rgb) = o.emissive {
        result["emissive"] = json!(rgb.map(decimal));
    }
    for (key, value) in [
        ("metallic", o.metallic),
        ("roughness", o.roughness),
        ("clearcoat", o.clearcoat),
        ("translucency", o.translucency),
        ("pattern_scale", o.pattern_scale),
        ("pattern_strength", o.pattern_strength),
    ] {
        if let Some(v) = value {
            result[key] = decimal(v).into();
        }
    }
    result
}

pub fn settings(materials: &Materials) -> Value {
    let mut result = json!({});
    for (part, &o) in hall::parts().zip(materials) {
        if o != Override::default() {
            result[part] = fields(o);
        }
    }
    result
}

pub fn describe(name: &str, m: Material) -> Value {
    let mut v = fields(Override {
        base: Some(m.base),
        roughness: Some(m.roughness),
        metallic: Some(m.metallic),
        clearcoat: Some(m.clearcoat),
        translucency: Some(m.translucency),
        emissive: Some(m.emissive),
        pattern_scale: Some(m.pattern_scale),
        pattern_strength: Some(m.pattern_strength),
    });
    v["part"] = name.into();
    v["pattern"] = format!("{:?}", m.pattern).into();
    v["source"] = "game/fixtures/greybox/examples/baths/hall.rs#materials".into();
    v
}

fn apply(mut o: Override, value: &Value) -> Result<Override, String> {
    if value.is_null() {
        return Ok(Override::default());
    }
    let map = value
        .as_object()
        .filter(|m| !m.is_empty())
        .ok_or("expect finish fields or null")?;
    if let Some(name) = map.get("preset") {
        o = FINISHES
            .iter()
            .find(|(n, _)| name == *n)
            .ok_or_else(|| format!("unknown preset {name}, see library"))?
            .1;
    }
    for (key, v) in map {
        let scalar = |lo, hi| {
            v.as_f64()
                .filter(|x| (lo..=hi).contains(x))
                .map(|x| x as f32)
                .ok_or_else(|| format!("{key} must be in {lo}..={hi}"))
        };
        let rgb = |hi| {
            let c: [f64; 3] = serde_json::from_value(v.clone())
                .map_err(|_| format!("{key} needs three linear channels"))?;
            if c.iter().any(|x| !(0.0..=hi).contains(x)) {
                return Err(format!("{key} channels must be in 0..={hi}"));
            }
            Ok(c.map(|x| x as f32))
        };
        match key.as_str() {
            "preset" => {}
            "tint" => {
                let [r, g, b] = rgb(1.)?;
                o.base = Some([r, g, b, 1.]);
            }
            "emissive" => o.emissive = Some(rgb(65504.)?),
            "roughness" => o.roughness = Some(scalar(0., 1.)?),
            "metallic" => o.metallic = Some(scalar(0., 1.)?),
            "clearcoat" => o.clearcoat = Some(scalar(0., 1.)?),
            "translucency" => o.translucency = Some(scalar(0., 1.)?),
            "pattern_scale" => o.pattern_scale = Some(scalar(0.125, 15.875)?),
            "pattern_strength" => o.pattern_strength = Some(scalar(0., 1.)?),
            _ => return Err(format!("unknown finish field {key}")),
        }
    }
    Ok(o)
}

pub fn patch(materials: &mut Materials, changes: &Value) -> Result<(), String> {
    if changes.is_null() {
        *materials = Default::default();
        return Ok(());
    }
    for (part, v) in changes
        .as_object()
        .ok_or("materials needs a map of part names")?
    {
        let i = hall::parts()
            .position(|n| n == part)
            .ok_or_else(|| format!("unknown material part {part}, see library"))?;
        materials[i] = apply(materials[i], v).map_err(|e| format!("materials.{part} {e}"))?;
    }
    Ok(())
}

pub fn library(mut shot: Shot) -> Value {
    let mut presets = json!({});
    for &(name, o) in FINISHES {
        presets[name] = fields(o);
    }
    let mut parts = json!({});
    let materials = hall::materials();
    shot.visitors = true;
    hall::instances(shot, 0, |name, i, _| {
        parts[name] = describe(name, shot.material(name).apply(materials[i]));
    });
    json!({"presets":presets,"parts":parts,"views":views(&shot),
        "ranges":{"tint":[0,1],"emissive":[0,65504],"roughness":[0,1],"metallic":[0,1],
        "translucency":[0,1],"clearcoat":[0,1],"pattern_scale":[0.125,15.875],"pattern_strength":[0,1]}})
}

pub fn views(shot: &Shot) -> Value {
    let mut views: serde_json::Map<String, Value> =
        serde_json::from_str(include_str!("views.json")).expect("reference views");
    for camera in views.values_mut() {
        camera["guide"] = false.into();
    }
    // Keep the flume framed without moving the ladder or resetting play.
    for key in ["eye", "focus"] {
        let x = &mut views.get_mut("flume").unwrap()[key][0];
        *x = decimal(shot.slide_x + x.as_f64().unwrap() as f32).into();
    }
    views.into()
}
