//! Generates fail-closed `EXKA` v1 keyframe animation wire codecs and press-feedback flag
//! constants for Rust and Swift from `scene/tables/motion.json` (`LLP 1055` D5, `LLP 1063`,
//! `P11`, `P15`).
use serde_json::Value;
use std::fmt::Write;

struct MotionSpec {
    magic_bytes: [u8; 4],
    version: u8,
    max_anims: u8,
    max_stops: u8,
    max_direction: u8,
    max_fill_mode: u8,
    press_has_opacity: u32,
    press_opacity_absolute: u32,
    press_has_scale: u32,
    press_has_bg: u32,
    anim_has_enter: u32,
    anim_has_exit: u32,
    entry_infinite: u8,
    entry_paused: u8,
    prop_opacity: u8,
    prop_translate: u8,
    prop_scale: u8,
    prop_rotate: u8,
    prop_background: u8,
    header_bytes: usize,
}

fn field_width(ty: &str) -> usize {
    match ty {
        "u8" => 1,
        "u8[4]" => 4,
        other => panic!("unknown motion header field type {other}"),
    }
}

fn parse_spec(table: &Value) -> MotionSpec {
    let magic_ascii = table["magic_ascii"].as_str().unwrap();
    assert_eq!(magic_ascii.len(), 4, "motion magic must be 4 ASCII bytes");
    let raw_bytes: Vec<u8> = table["magic_bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(raw_bytes.as_slice(), magic_ascii.as_bytes());
    let magic_bytes: [u8; 4] = raw_bytes.try_into().unwrap();
    let header_bytes = table["header"]["bytes"].as_u64().unwrap() as usize;
    let sum: usize = table["header"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| field_width(f[1].as_str().unwrap()))
        .sum();
    assert_eq!(sum, header_bytes);
    let easing_kinds: Vec<&str> =
        table["easing_kinds"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(
        easing_kinds,
        ["linear", "ease", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"]
    );
    MotionSpec {
        magic_bytes,
        version: table["version"].as_u64().unwrap() as u8,
        max_anims: table["max_anims"].as_u64().unwrap() as u8,
        max_stops: table["max_stops"].as_u64().unwrap() as u8,
        max_direction: table["max_direction"].as_u64().unwrap() as u8,
        max_fill_mode: table["max_fill_mode"].as_u64().unwrap() as u8,
        press_has_opacity: table["press_flags"]["has_opacity"].as_u64().unwrap() as u32,
        press_opacity_absolute: table["press_flags"]["opacity_absolute"].as_u64().unwrap() as u32,
        press_has_scale: table["press_flags"]["has_scale"].as_u64().unwrap() as u32,
        press_has_bg: table["press_flags"]["has_bg"].as_u64().unwrap() as u32,
        anim_has_enter: table["anim_flags"]["has_enter"].as_u64().unwrap() as u32,
        anim_has_exit: table["anim_flags"]["has_exit"].as_u64().unwrap() as u32,
        entry_infinite: table["entry_flags"]["infinite"].as_u64().unwrap() as u8,
        entry_paused: table["entry_flags"]["paused"].as_u64().unwrap() as u8,
        prop_opacity: table["prop_mask"]["opacity"].as_u64().unwrap() as u8,
        prop_translate: table["prop_mask"]["translate"].as_u64().unwrap() as u8,
        prop_scale: table["prop_mask"]["scale"].as_u64().unwrap() as u8,
        prop_rotate: table["prop_mask"]["rotate"].as_u64().unwrap() as u8,
        prop_background: table["prop_mask"]["background"].as_u64().unwrap() as u8,
        header_bytes,
    }
}

pub(super) fn generate(table: &Value) -> (String, String) {
    let spec = parse_spec(table);
    (generate_rust(&spec), generate_swift(&spec))
}

fn generate_rust(s: &MotionSpec) -> String {
    let [m0, m1, m2, m3] = s.magic_bytes;
    let entry_valid = s.entry_infinite | s.entry_paused;
    let prop_valid =
        s.prop_opacity | s.prop_translate | s.prop_scale | s.prop_rotate | s.prop_background;
    let mut out = String::new();
    writeln!(
        out,
        r#"// Generated from scene/tables/motion.json (LLP 1055 D5, LLP 1063, P11, P15). Do not edit directly.
use alloc::{{string::String, vec::Vec}};

pub mod press_flag {{
    pub const HAS_OPACITY: u32 = {press_has_opacity};
    pub const OPACITY_ABSOLUTE: u32 = {press_opacity_absolute};
    pub const HAS_SCALE: u32 = {press_has_scale};
    pub const HAS_BG: u32 = {press_has_bg};
}}

pub mod anim_flag {{
    pub const HAS_ENTER: u32 = {anim_has_enter};
    pub const HAS_EXIT: u32 = {anim_has_exit};
}}

pub const WIRE_MAGIC: [u8; 4] = [{m0}, {m1}, {m2}, {m3}];
pub const WIRE_VERSION: u8 = {ver};
pub const WIRE_HEADER_BYTES: usize = {header_bytes};
pub const MAX_ANIMS: usize = {max_anims};
pub const MAX_STOPS: usize = {max_stops};
pub const MAX_DIRECTION: u8 = {max_direction};
pub const MAX_FILL_MODE: u8 = {max_fill_mode};

pub const ENTRY_INFINITE: u8 = {entry_infinite};
pub const ENTRY_PAUSED: u8 = {entry_paused};
pub const ENTRY_VALID_MASK: u8 = {entry_valid};

pub const PROP_OPACITY: u8 = {prop_opacity};
pub const PROP_TRANSLATE: u8 = {prop_translate};
pub const PROP_SCALE: u8 = {prop_scale};
pub const PROP_ROTATE: u8 = {prop_rotate};
pub const PROP_BACKGROUND: u8 = {prop_background};
pub const PROP_VALID_MASK: u8 = {prop_valid};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WireEasing {{
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier {{ x1: f32, y1: f32, x2: f32, y2: f32 }},
}}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireStop {{
    pub offset: f32,
    pub easing: Option<WireEasing>,
    pub opacity: Option<f32>,
    pub translate: Option<[f32; 4]>,
    pub scale: Option<f32>,
    pub rotate: Option<f32>,
    pub background: Option<[u32; 2]>,
}}

#[derive(Clone, Debug, PartialEq)]
pub struct WireAnim {{
    pub name: String,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub iterations: f32,
    pub infinite: bool,
    pub paused: bool,
    pub direction: u8,
    pub fill_mode: u8,
    pub easing: WireEasing,
    pub stops: Vec<WireStop>,
}}

fn validate_easing(e: WireEasing) -> Result<(), &'static str> {{
    if let WireEasing::CubicBezier {{ x1, y1, x2, y2 }} = e {{
        if !x1.is_finite() || !y1.is_finite() || !x2.is_finite() || !y2.is_finite() {{
            return Err("non-finite cubic-bezier control point");
        }}
        if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {{
            return Err("cubic-bezier x control point outside 0..=1");
        }}
    }}
    Ok(())
}}

fn validate_anim(a: &WireAnim) -> Result<(), &'static str> {{
    if u16::try_from(a.name.len()).is_err() {{
        return Err("animation name too long");
    }}
    if !a.duration_ms.is_finite() || a.duration_ms < 0.0 {{
        return Err("invalid animation duration");
    }}
    if !a.delay_ms.is_finite() {{
        return Err("non-finite animation delay");
    }}
    if !a.iterations.is_finite() || a.iterations < 0.0 {{
        return Err("invalid animation iterations");
    }}
    if a.direction > MAX_DIRECTION {{
        return Err("invalid animation direction");
    }}
    if a.fill_mode > MAX_FILL_MODE {{
        return Err("invalid animation fill mode");
    }}
    validate_easing(a.easing)?;
    if a.stops.len() > MAX_STOPS {{
        return Err("too many keyframe stops");
    }}
    let mut prev_offset = 0.0f32;
    for stop in &a.stops {{
        if !stop.offset.is_finite() || !(0.0..=1.0).contains(&stop.offset) {{
            return Err("invalid keyframe stop offset");
        }}
        if stop.offset < prev_offset {{
            return Err("keyframe stops are not monotonically ordered");
        }}
        prev_offset = stop.offset;
        if let Some(e) = stop.easing {{
            validate_easing(e)?;
        }}
        if let Some(op) = stop.opacity {{
            if !op.is_finite() || !(0.0..=1.0).contains(&op) {{
                return Err("invalid keyframe opacity");
            }}
        }}
        if let Some(tr) = stop.translate {{
            if !tr.iter().all(|v| v.is_finite()) {{
                return Err("non-finite keyframe translate");
            }}
        }}
        if let Some(sc) = stop.scale {{
            if !sc.is_finite() {{
                return Err("non-finite keyframe scale");
            }}
        }}
        if let Some(rot) = stop.rotate {{
            if !rot.is_finite() {{
                return Err("non-finite keyframe rotate");
            }}
        }}
    }}
    Ok(())
}}

fn push_f32(out: &mut Vec<u8>, v: f32) {{
    out.extend_from_slice(&v.to_le_bytes());
}}

fn push_u32(out: &mut Vec<u8>, v: u32) {{
    out.extend_from_slice(&v.to_le_bytes());
}}

fn push_easing(out: &mut Vec<u8>, e: WireEasing) {{
    match e {{
        WireEasing::Linear => out.push(0),
        WireEasing::Ease => out.push(1),
        WireEasing::EaseIn => out.push(2),
        WireEasing::EaseOut => out.push(3),
        WireEasing::EaseInOut => out.push(4),
        WireEasing::CubicBezier {{ x1, y1, x2, y2 }} => {{
            out.push(5);
            push_f32(out, x1);
            push_f32(out, y1);
            push_f32(out, x2);
            push_f32(out, y2);
        }}
    }}
}}

fn push_anim(out: &mut Vec<u8>, a: &WireAnim) -> Result<(), &'static str> {{
    validate_anim(a)?;
    let name = a.name.as_bytes();
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(name);
    push_f32(out, a.duration_ms);
    push_f32(out, a.delay_ms);
    push_f32(out, if a.infinite {{ 0.0 }} else {{ a.iterations }});
    out.push(a.direction);
    out.push(a.fill_mode);
    let flags = (if a.infinite {{ ENTRY_INFINITE }} else {{ 0 }})
        | (if a.paused {{ ENTRY_PAUSED }} else {{ 0 }});
    out.push(flags);
    push_easing(out, a.easing);
    out.push(a.stops.len() as u8);
    for stop in &a.stops {{
        push_f32(out, stop.offset);
        match stop.easing {{
            None => out.push(0),
            Some(e) => {{
                out.push(1);
                push_easing(out, e);
            }}
        }}
        let mut mask = 0u8;
        if stop.opacity.is_some() {{
            mask |= PROP_OPACITY;
        }}
        if stop.translate.is_some() {{
            mask |= PROP_TRANSLATE;
        }}
        if stop.scale.is_some() {{
            mask |= PROP_SCALE;
        }}
        if stop.rotate.is_some() {{
            mask |= PROP_ROTATE;
        }}
        if stop.background.is_some() {{
            mask |= PROP_BACKGROUND;
        }}
        out.push(mask);
        if let Some(op) = stop.opacity {{
            push_f32(out, op);
        }}
        if let Some([tx, ty, tx_pct, ty_pct]) = stop.translate {{
            push_f32(out, tx);
            push_f32(out, ty);
            push_f32(out, tx_pct);
            push_f32(out, ty_pct);
        }}
        if let Some(sc) = stop.scale {{
            push_f32(out, sc);
        }}
        if let Some(rot) = stop.rotate {{
            push_f32(out, rot);
        }}
        if let Some([light, dark]) = stop.background {{
            push_u32(out, light);
            push_u32(out, dark);
        }}
    }}
    Ok(())
}}

pub fn encode_wire(enter: &[WireAnim], exit: &[WireAnim]) -> Result<Vec<u8>, &'static str> {{
    if enter.len() > MAX_ANIMS || exit.len() > MAX_ANIMS {{
        return Err("too many animations");
    }}
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&WIRE_MAGIC);
    out.push(WIRE_VERSION);
    out.push(enter.len() as u8);
    out.push(exit.len() as u8);
    for a in enter {{
        push_anim(&mut out, a)?;
    }}
    for a in exit {{
        push_anim(&mut out, a)?;
    }}
    Ok(out)
}}

fn encode_base64(bytes: &[u8]) -> String {{
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {{
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {{ u32::from(chunk[1]) }} else {{ 0 }};
        let b2 = if chunk.len() > 2 {{ u32::from(chunk[2]) }} else {{ 0 }};
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {{ TABLE[((n >> 6) & 0x3f) as usize] as char }} else {{ '=' }});
        out.push(if chunk.len() > 2 {{ TABLE[(n & 0x3f) as usize] as char }} else {{ '=' }});
    }}
    out
}}

fn decode_base64(input: &str) -> Result<Vec<u8>, &'static str> {{
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {{
        return Err("invalid base64 motion wire length");
    }}
    let val = |b: u8| -> Option<u32> {{
        match b {{
            b'A'..=b'Z' => Some(u32::from(b - b'A')),
            b'a'..=b'z' => Some(u32::from(b - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(b - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }}
    }};
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for (idx, chunk) in bytes.chunks_exact(4).enumerate() {{
        let last = idx + 1 == bytes.len() / 4;
        let a = val(chunk[0]).ok_or("invalid base64 char")?;
        let b = val(chunk[1]).ok_or("invalid base64 char")?;
        let c = if chunk[2] == b'=' {{
            if !last || chunk[3] != b'=' {{
                return Err("misplaced base64 padding");
            }}
            None
        }} else {{
            Some(val(chunk[2]).ok_or("invalid base64 char")?)
        }};
        let d = if chunk[3] == b'=' {{
            if !last {{
                return Err("misplaced base64 padding");
            }}
            None
        }} else {{
            Some(val(chunk[3]).ok_or("invalid base64 char")?)
        }};
        let n = (a << 18) | (b << 12) | (c.unwrap_or(0) << 6) | d.unwrap_or(0);
        out.push(((n >> 16) & 0xff) as u8);
        if c.is_some() {{
            out.push(((n >> 8) & 0xff) as u8);
        }}
        if d.is_some() {{
            out.push((n & 0xff) as u8);
        }}
    }}
    Ok(out)
}}

struct WireCursor<'a>(&'a [u8], usize);

impl<'a> WireCursor<'a> {{
    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {{
        let end = self.1.checked_add(n).ok_or("motion wire overflow")?;
        let slice = self.0.get(self.1..end).ok_or("truncated motion wire")?;
        self.1 = end;
        Ok(slice)
    }}
    fn u8(&mut self) -> Result<u8, &'static str> {{
        Ok(self.take(1)?[0])
    }}
    fn u16(&mut self) -> Result<u16, &'static str> {{
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }}
    fn u32(&mut self) -> Result<u32, &'static str> {{
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }}
    fn f32(&mut self) -> Result<f32, &'static str> {{
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }}
    fn easing(&mut self) -> Result<WireEasing, &'static str> {{
        let e = match self.u8()? {{
            0 => WireEasing::Linear,
            1 => WireEasing::Ease,
            2 => WireEasing::EaseIn,
            3 => WireEasing::EaseOut,
            4 => WireEasing::EaseInOut,
            5 => WireEasing::CubicBezier {{
                x1: self.f32()?,
                y1: self.f32()?,
                x2: self.f32()?,
                y2: self.f32()?,
            }},
            _ => return Err("unknown easing kind"),
        }};
        validate_easing(e)?;
        Ok(e)
    }}
    fn anim(&mut self) -> Result<WireAnim, &'static str> {{
        let nlen = usize::from(self.u16()?);
        let name = String::from(core::str::from_utf8(self.take(nlen)?).map_err(|_| "invalid animation name utf8")?);
        let duration_ms = self.f32()?;
        let delay_ms = self.f32()?;
        let iterations = self.f32()?;
        let direction = self.u8()?;
        let fill_mode = self.u8()?;
        let flags = self.u8()?;
        if flags & !ENTRY_VALID_MASK != 0 {{
            return Err("unknown animation entry flags");
        }}
        let easing = self.easing()?;
        let stop_count = usize::from(self.u8()?);
        if stop_count > MAX_STOPS {{
            return Err("too many keyframe stops");
        }}
        let mut stops = Vec::with_capacity(stop_count);
        for _ in 0..stop_count {{
            let offset = self.f32()?;
            let stop_easing = match self.u8()? {{
                0 => None,
                1 => Some(self.easing()?),
                _ => return Err("invalid stop easing flag"),
            }};
            let mask = self.u8()?;
            if mask & !PROP_VALID_MASK != 0 {{
                return Err("unknown keyframe property mask");
            }}
            let opacity = if mask & PROP_OPACITY != 0 {{ Some(self.f32()?) }} else {{ None }};
            let translate = if mask & PROP_TRANSLATE != 0 {{
                Some([self.f32()?, self.f32()?, self.f32()?, self.f32()?])
            }} else {{
                None
            }};
            let scale = if mask & PROP_SCALE != 0 {{ Some(self.f32()?) }} else {{ None }};
            let rotate = if mask & PROP_ROTATE != 0 {{ Some(self.f32()?) }} else {{ None }};
            let background = if mask & PROP_BACKGROUND != 0 {{
                Some([self.u32()?, self.u32()?])
            }} else {{
                None
            }};
            stops.push(WireStop {{
                offset,
                easing: stop_easing,
                opacity,
                translate,
                scale,
                rotate,
                background,
            }});
        }}
        let anim = WireAnim {{
            name,
            duration_ms,
            delay_ms,
            iterations,
            infinite: (flags & ENTRY_INFINITE) != 0,
            paused: (flags & ENTRY_PAUSED) != 0,
            direction,
            fill_mode,
            easing,
            stops,
        }};
        validate_anim(&anim)?;
        Ok(anim)
    }}
}}

pub fn encode_base64_wire(enter: &[WireAnim], exit: &[WireAnim]) -> Result<String, &'static str> {{
    Ok(encode_base64(&encode_wire(enter, exit)?))
}}

pub fn decode_wire(bytes: &[u8]) -> Result<(Vec<WireAnim>, Vec<WireAnim>), &'static str> {{
    if bytes.len() < WIRE_HEADER_BYTES {{
        return Err("truncated motion header");
    }}
    let mut c = WireCursor(bytes, 0);
    if c.take(4)? != WIRE_MAGIC {{
        return Err("invalid motion magic");
    }}
    if c.u8()? != WIRE_VERSION {{
        return Err("unsupported motion version");
    }}
    let enter_count = usize::from(c.u8()?);
    let exit_count = usize::from(c.u8()?);
    if enter_count > MAX_ANIMS || exit_count > MAX_ANIMS {{
        return Err("too many animations");
    }}
    let mut enter = Vec::with_capacity(enter_count);
    for _ in 0..enter_count {{
        enter.push(c.anim()?);
    }}
    let mut exit = Vec::with_capacity(exit_count);
    for _ in 0..exit_count {{
        exit.push(c.anim()?);
    }}
    if c.1 != bytes.len() {{
        return Err("trailing bytes in motion wire");
    }}
    Ok((enter, exit))
}}

pub fn decode_base64_wire(wire: &str) -> Result<(Vec<WireAnim>, Vec<WireAnim>), &'static str> {{
    decode_wire(&decode_base64(wire)?)
}}"#,
        ver = s.version,
        header_bytes = s.header_bytes,
        max_anims = s.max_anims,
        max_stops = s.max_stops,
        max_direction = s.max_direction,
        max_fill_mode = s.max_fill_mode,
        press_has_opacity = s.press_has_opacity,
        press_opacity_absolute = s.press_opacity_absolute,
        press_has_scale = s.press_has_scale,
        press_has_bg = s.press_has_bg,
        anim_has_enter = s.anim_has_enter,
        anim_has_exit = s.anim_has_exit,
        entry_infinite = s.entry_infinite,
        entry_paused = s.entry_paused,
        entry_valid = entry_valid,
        prop_opacity = s.prop_opacity,
        prop_translate = s.prop_translate,
        prop_scale = s.prop_scale,
        prop_rotate = s.prop_rotate,
        prop_background = s.prop_background,
        prop_valid = prop_valid,
    )
    .unwrap();
    out
}

fn generate_swift(s: &MotionSpec) -> String {
    let [m0, m1, m2, m3] = s.magic_bytes;
    let entry_valid = s.entry_infinite | s.entry_paused;
    let prop_valid =
        s.prop_opacity | s.prop_translate | s.prop_scale | s.prop_rotate | s.prop_background;
    let mut out = String::new();
    writeln!(
        out,
        r#"// Generated from scene/tables/motion.json (LLP 1055 D5, LLP 1063, P11, P15). Do not edit directly.
import Foundation

enum MotionPressFlag {{
  static let hasOpacity: UInt32 = {press_has_opacity}
  static let opacityAbsolute: UInt32 = {press_opacity_absolute}
  static let hasScale: UInt32 = {press_has_scale}
  static let hasBg: UInt32 = {press_has_bg}
}}

enum MotionAnimFlag {{
  static let hasEnter: UInt32 = {anim_has_enter}
  static let hasExit: UInt32 = {anim_has_exit}
}}

enum MotionEasingSpec: Equatable {{
  case linear
  case ease
  case easeIn
  case easeOut
  case easeInOut
  case cubicBezier(Float, Float, Float, Float)
}}

struct MotionStopSpec: Equatable {{
  let offset: Float
  let easing: MotionEasingSpec?
  let opacity: Float?
  let translate: (Float, Float, Float, Float)?
  let scale: Float?
  let rotate: Float?
  let background: (UInt32, UInt32)?

  static func == (lhs: MotionStopSpec, rhs: MotionStopSpec) -> Bool {{
    lhs.offset == rhs.offset
      && lhs.easing == rhs.easing
      && lhs.opacity == rhs.opacity
      && lhs.translate?.0 == rhs.translate?.0
      && lhs.translate?.1 == rhs.translate?.1
      && lhs.translate?.2 == rhs.translate?.2
      && lhs.translate?.3 == rhs.translate?.3
      && lhs.scale == rhs.scale
      && lhs.rotate == rhs.rotate
      && lhs.background?.0 == rhs.background?.0
      && lhs.background?.1 == rhs.background?.1
  }}
}}

struct MotionAnimSpec: Equatable {{
  let name: String
  let durationMs: Float
  let delayMs: Float
  let iterations: Float
  let infinite: Bool
  let paused: Bool
  let direction: UInt8
  let fillMode: UInt8
  let easing: MotionEasingSpec
  let stops: [MotionStopSpec]
}}

enum MotionWire {{
  static let magic: [UInt8] = [{m0}, {m1}, {m2}, {m3}]
  static let version: UInt8 = {ver}
  static let headerBytes: Int = {header_bytes}
  static let maxAnims: Int = {max_anims}
  static let maxStops: Int = {max_stops}
  static let maxDirection: UInt8 = {max_direction}
  static let maxFillMode: UInt8 = {max_fill_mode}
  static let entryInfinite: UInt8 = {entry_infinite}
  static let entryPaused: UInt8 = {entry_paused}
  static let entryValidMask: UInt8 = {entry_valid}
  static let propOpacity: UInt8 = {prop_opacity}
  static let propTranslate: UInt8 = {prop_translate}
  static let propScale: UInt8 = {prop_scale}
  static let propRotate: UInt8 = {prop_rotate}
  static let propBackground: UInt8 = {prop_background}
  static let propValidMask: UInt8 = {prop_valid}

  private struct Cursor {{
    let bytes: [UInt8]
    var pos: Int = 0

    mutating func take(_ n: Int) -> ArraySlice<UInt8>? {{
      guard n >= 0, n <= bytes.count - pos else {{ return nil }}
      let slice = bytes[pos..<(pos + n)]
      pos += n
      return slice
    }}

    mutating func u8() -> UInt8? {{
      guard let s = take(1) else {{ return nil }}
      return s[s.startIndex]
    }}

    mutating func u16() -> UInt16? {{
      guard let s = take(2) else {{ return nil }}
      let i = s.startIndex
      return UInt16(s[i]) | (UInt16(s[i + 1]) << 8)
    }}

    mutating func u32() -> UInt32? {{
      guard let s = take(4) else {{ return nil }}
      let i = s.startIndex
      return UInt32(s[i])
        | (UInt32(s[i + 1]) << 8)
        | (UInt32(s[i + 2]) << 16)
        | (UInt32(s[i + 3]) << 24)
    }}

    mutating func f32() -> Float? {{
      u32().map {{ Float(bitPattern: $0) }}
    }}

    mutating func easing() -> MotionEasingSpec? {{
      guard let kind = u8() else {{ return nil }}
      switch kind {{
      case 0: return .linear
      case 1: return .ease
      case 2: return .easeIn
      case 3: return .easeOut
      case 4: return .easeInOut
      case 5:
        guard let x1 = f32(), let y1 = f32(), let x2 = f32(), let y2 = f32(),
          x1.isFinite, y1.isFinite, x2.isFinite, y2.isFinite,
          x1 >= 0, x1 <= 1, x2 >= 0, x2 <= 1
        else {{ return nil }}
        return .cubicBezier(x1, y1, x2, y2)
      default: return nil
      }}
    }}

    mutating func anim() -> MotionAnimSpec? {{
      guard let nlen = u16(), let nameBytes = take(Int(nlen)),
        let name = String(bytes: nameBytes, encoding: .utf8),
        let durationMs = f32(), durationMs.isFinite, durationMs >= 0,
        let delayMs = f32(), delayMs.isFinite,
        let iterations = f32(), iterations.isFinite, iterations >= 0,
        let direction = u8(), direction <= MotionWire.maxDirection,
        let fillMode = u8(), fillMode <= MotionWire.maxFillMode,
        let flags = u8(), (flags & ~MotionWire.entryValidMask) == 0,
        let easing = easing(),
        let stopCount = u8(), Int(stopCount) <= MotionWire.maxStops
      else {{ return nil }}
      var stops: [MotionStopSpec] = []
      stops.reserveCapacity(Int(stopCount))
      var prevOffset: Float = 0
      for _ in 0..<Int(stopCount) {{
        guard let offset = f32(), offset.isFinite, offset >= 0, offset <= 1, offset >= prevOffset,
          let hasEasing = u8()
        else {{ return nil }}
        prevOffset = offset
        let stopEasing: MotionEasingSpec?
        if hasEasing == 0 {{
          stopEasing = nil
        }} else if hasEasing == 1 {{
          guard let e = self.easing() else {{ return nil }}
          stopEasing = e
        }} else {{
          return nil
        }}
        guard let mask = u8(), (mask & ~MotionWire.propValidMask) == 0 else {{ return nil }}
        var opacity: Float? = nil
        var translate: (Float, Float, Float, Float)? = nil
        var scale: Float? = nil
        var rotate: Float? = nil
        var background: (UInt32, UInt32)? = nil
        if mask & MotionWire.propOpacity != 0 {{
          guard let v = f32(), v.isFinite, v >= 0, v <= 1 else {{ return nil }}
          opacity = v
        }}
        if mask & MotionWire.propTranslate != 0 {{
          guard let tx = f32(), let ty = f32(), let txp = f32(), let typ = f32(),
            tx.isFinite, ty.isFinite, txp.isFinite, typ.isFinite
          else {{ return nil }}
          translate = (tx, ty, txp, typ)
        }}
        if mask & MotionWire.propScale != 0 {{
          guard let v = f32(), v.isFinite else {{ return nil }}
          scale = v
        }}
        if mask & MotionWire.propRotate != 0 {{
          guard let v = f32(), v.isFinite else {{ return nil }}
          rotate = v
        }}
        if mask & MotionWire.propBackground != 0 {{
          guard let l = u32(), let d = u32() else {{ return nil }}
          background = (l, d)
        }}
        stops.append(
          MotionStopSpec(
            offset: offset,
            easing: stopEasing,
            opacity: opacity,
            translate: translate,
            scale: scale,
            rotate: rotate,
            background: background
          )
        )
      }}
      return MotionAnimSpec(
        name: name,
        durationMs: durationMs,
        delayMs: delayMs,
        iterations: iterations,
        infinite: (flags & MotionWire.entryInfinite) != 0,
        paused: (flags & MotionWire.entryPaused) != 0,
        direction: direction,
        fillMode: fillMode,
        easing: easing,
        stops: stops
      )
    }}
  }}

  static func decode(_ wire: String) -> (enter: [MotionAnimSpec], exit: [MotionAnimSpec])? {{
    guard !wire.isEmpty, let data = Data(base64Encoded: wire) else {{ return nil }}
    return decodeBytes([UInt8](data))
  }}

  static func decodeBytes(_ bytes: [UInt8]) -> (enter: [MotionAnimSpec], exit: [MotionAnimSpec])? {{
    guard bytes.count >= headerBytes else {{ return nil }}
    var cursor = Cursor(bytes: bytes)
    guard let m = cursor.take(4), Array(m) == magic,
      let v = cursor.u8(), v == version,
      let enterCount = cursor.u8(), Int(enterCount) <= maxAnims,
      let exitCount = cursor.u8(), Int(exitCount) <= maxAnims
    else {{ return nil }}
    var enter: [MotionAnimSpec] = []
    enter.reserveCapacity(Int(enterCount))
    for _ in 0..<Int(enterCount) {{
      guard let a = cursor.anim() else {{ return nil }}
      enter.append(a)
    }}
    var exit: [MotionAnimSpec] = []
    exit.reserveCapacity(Int(exitCount))
    for _ in 0..<Int(exitCount) {{
      guard let a = cursor.anim() else {{ return nil }}
      exit.append(a)
    }}
    guard cursor.pos == cursor.bytes.count else {{ return nil }}
    return (enter, exit)
  }}
}}"#,
        ver = s.version,
        header_bytes = s.header_bytes,
        max_anims = s.max_anims,
        max_stops = s.max_stops,
        max_direction = s.max_direction,
        max_fill_mode = s.max_fill_mode,
        press_has_opacity = s.press_has_opacity,
        press_opacity_absolute = s.press_opacity_absolute,
        press_has_scale = s.press_has_scale,
        press_has_bg = s.press_has_bg,
        anim_has_enter = s.anim_has_enter,
        anim_has_exit = s.anim_has_exit,
        entry_infinite = s.entry_infinite,
        entry_paused = s.entry_paused,
        entry_valid = entry_valid,
        prop_opacity = s.prop_opacity,
        prop_translate = s.prop_translate,
        prop_scale = s.prop_scale,
        prop_rotate = s.prop_rotate,
        prop_background = s.prop_background,
        prop_valid = prop_valid,
    )
    .unwrap();
    out
}
