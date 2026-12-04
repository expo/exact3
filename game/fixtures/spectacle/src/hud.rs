//! Zero-`format!` Contract HUD JSON publisher and `postMessage` command parser.

use exact_game_core::Publication;
use exact_game_host::Origin;

/// Inbound topic carrying Contract UI `postMessage(cmd, "world")` strings.
pub const SAY: &str = "spectacle.say";

/// Plain JSON HUD record publication consumed by `exactSurface("world")`.
pub const HUD_JSON: Publication<String> = Publication::named("hud_json");

/// Parsed user command from Contract HUD or Web wheel/keyboard bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Scene(u8),
    Act,
    Secondary,
    TimeNext,
    ToggleGi,
    ToggleRays,
    SeaNext,
    Zoom(i32),
    Reset,
    ToggleHud,
}

pub fn parse_command(raw: &str) -> Option<Command> {
    let (_, body) = Origin::read(raw);
    let mut parts = body.split_whitespace();
    let head = parts.next()?;
    let cmd = match head {
        "scene" => {
            let idx = parts.next()?.parse::<u8>().ok()?;
            if idx > crate::LAST_SCENE {
                return None;
            }
            Command::Scene(idx)
        }
        "act" => Command::Act,
        "secondary" => Command::Secondary,
        "time" => Command::TimeNext,
        "toggle_gi" => Command::ToggleGi,
        "toggle_rays" => Command::ToggleRays,
        "sea" => Command::SeaNext,
        "zoom" => {
            let delta = parts.next()?.parse::<i32>().ok()?;
            Command::Zoom(delta.max(-8).min(8))
        }
        "reset" => Command::Reset,
        "toggle_hud" => Command::ToggleHud,
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(cmd)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudSnapshot {
    pub scene: u8,
    pub hud_hidden: bool,
    pub tod_preset: u8,
    pub gi_on: bool,
    pub rays_on: bool,
    pub sea_preset: u8,
    pub blast_intact: bool,
    pub blast_detonations: u32,
    pub gusting: bool,
    pub jellies: u32,
    pub flying: bool,
    pub note_code: u8,
}

pub fn scene_title(scene: u8) -> &'static str {
    match scene {
        0 => "Lantern Dusk Valley",
        1 => "Storm Harbor",
        2 => "Demolition Yard",
        3 => "Wind Pavilion",
        4 => "Cliff Citadel",
        _ => "Beechwood",
    }
}

pub fn scene_hint(scene: u8) -> &'static str {
    match scene {
        0 => "Tap to launch · Drag to orbit",
        1 => "Tap water · Drag to orbit",
        2 => "Tap to blast · Drag to orbit",
        3 => "Tap banner · Drag to orbit",
        4 => "Tap roofs to kindle · Drag to look",
        _ => "Tap for a gust · Drag to look",
    }
}

pub fn time_label(tod: u8) -> &'static str {
    match tod % 4 {
        0 => "Dusk",
        1 => "Night",
        2 => "Dawn",
        _ => "Noon",
    }
}

pub fn sea_label(sea: u8) -> &'static str {
    match sea % 3 {
        0 => "Calm",
        1 => "Swell",
        _ => "Storm",
    }
}

pub fn note_text(code: u8) -> &'static str {
    match code {
        1 => "Sky lantern released",
        2 => "Radiance Cascades GI enabled",
        3 => "Radiance Cascades GI paused",
        4 => "Volumetric sun shafts enabled",
        5 => "Volumetric sun shafts paused",
        6 => "Time of day shifted",
        7 => "Buoyant cargo dropped",
        8 => "Sea state updated",
        9 => "Pinpoint charge detonated",
        10 => "Watchtower chain detonation!",
        11 => "Demolition yard rebuilt",
        12 => "Crosswind gust sweeping pavilion!",
        13 => "Silk banner plucked",
        14 => "Soft jelly dropped onto pedestals",
        15 => "Scene reset",
        16 => "Fire takes the rooftops",
        17 => "Cinematic flight",
        18 => "Free look: drag to orbit",
        19 => "A gust through the crowns",
        20 => "Standing still: drag to look",
        21 => "Walking on",
        _ => "",
    }
}

fn push_u32(out: &mut String, mut n: u32) {
    if n == 0 {
        out.push('0');
        return;
    }
    let mut buf = [0u8; 10];
    let mut i = 0usize;
    while n > 0 {
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        i += 1;
    }
    while i > 0 {
        i -= 1;
        out.push(buf[i] as char);
    }
}

fn push_bool(out: &mut String, v: bool) {
    out.push_str(if v { "true" } else { "false" });
}

fn push_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

/// Encodes `HudSnapshot` as compact valid JSON without invoking `core::fmt` float formatting.
pub fn encode_hud_json(s: &HudSnapshot) -> String {
    let mut out = String::with_capacity(320);
    out.push_str("{\"scene\":");
    push_u32(&mut out, u32::from(s.scene));
    out.push_str(",\"title\":");
    push_str(&mut out, scene_title(s.scene));
    out.push_str(",\"hint\":");
    push_str(&mut out, scene_hint(s.scene));
    out.push_str(",\"note\":");
    push_str(&mut out, note_text(s.note_code));
    out.push_str(",\"hudHidden\":");
    push_bool(&mut out, s.hud_hidden);
    out.push_str(",\"timeLabel\":");
    push_str(&mut out, time_label(s.tod_preset));
    out.push_str(",\"giOn\":");
    push_bool(&mut out, s.gi_on);
    out.push_str(",\"raysOn\":");
    push_bool(&mut out, s.rays_on);
    out.push_str(",\"seaState\":");
    push_u32(&mut out, u32::from(s.sea_preset % 3));
    out.push_str(",\"seaLabel\":");
    push_str(&mut out, sea_label(s.sea_preset));
    out.push_str(",\"intact\":");
    push_bool(&mut out, s.blast_intact);
    out.push_str(",\"detonations\":");
    push_u32(&mut out, s.blast_detonations);
    out.push_str(",\"gusting\":");
    push_bool(&mut out, s.gusting);
    out.push_str(",\"jellies\":");
    push_u32(&mut out, s.jellies);
    out.push_str(",\"flying\":");
    push_bool(&mut out, s.flying);
    out.push('}');
    out
}
