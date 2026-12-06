//! PSX DOOM Fire cellular automaton for `exact-terminal`.
//!
//! Renders an authentic 37-step PSX DOOM fire simulation at 2x vertical pixel
//! resolution (`cols` x `rows * 2`) using `exact-terminal`'s live RGBA image
//! half-block (`▀`) truecolor pipeline, paired with a Contract HUD and modal help.

use exact_plan::Value;
use exact_terminal::image::Decoded;
use exact_terminal::CallHandler;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Build-time generated product links for `apps/tui-fire/terminal.contract`.
pub mod terminal_links {
    include!(concat!(env!("OUT_DIR"), "/terminal_links.rs"));
}

pub const LIVE_SRC: &str = "live://doom-fire";
const MAX_HEAT: u8 = 36;

/// Authentic 37-color PSX DOOM Fire palette (0 = black ember, 36 = white hot).
pub const DOOM_PALETTE: [[u8; 3]; 37] = [
    [0x07, 0x07, 0x07],
    [0x1F, 0x07, 0x07],
    [0x2F, 0x0F, 0x07],
    [0x47, 0x0F, 0x07],
    [0x57, 0x17, 0x07],
    [0x67, 0x1F, 0x07],
    [0x77, 0x1F, 0x07],
    [0x8F, 0x27, 0x07],
    [0x9F, 0x2F, 0x07],
    [0xAF, 0x3F, 0x07],
    [0xBF, 0x47, 0x07],
    [0xC7, 0x47, 0x07],
    [0xDF, 0x4F, 0x07],
    [0xDF, 0x57, 0x07],
    [0xDF, 0x57, 0x07],
    [0xD7, 0x5F, 0x07],
    [0xD7, 0x5F, 0x07],
    [0xD7, 0x67, 0x0F],
    [0xCF, 0x6F, 0x0F],
    [0xCF, 0x77, 0x0F],
    [0xCF, 0x7F, 0x0F],
    [0xCF, 0x87, 0x17],
    [0xC7, 0x87, 0x17],
    [0xC7, 0x8F, 0x17],
    [0xC7, 0x97, 0x1F],
    [0xBF, 0x9F, 0x1F],
    [0xBF, 0x9F, 0x1F],
    [0xBF, 0xA7, 0x27],
    [0xBF, 0xA7, 0x27],
    [0xBF, 0xAF, 0x2F],
    [0xB7, 0xAF, 0x2F],
    [0xB7, 0xB7, 0x2F],
    [0xB7, 0xB7, 0x37],
    [0xCF, 0xCF, 0x6F],
    [0xDF, 0xDF, 0x9F],
    [0xEF, 0xEF, 0xC7],
    [0xFF, 0xFF, 0xFF],
];

/// Electric cobalt/cyan plasma palette.
const PLASMA_PALETTE: [[u8; 3]; 37] = [
    [0x05, 0x06, 0x0C],
    [0x09, 0x0B, 0x1C],
    [0x0D, 0x11, 0x2D],
    [0x11, 0x18, 0x3F],
    [0x14, 0x20, 0x54],
    [0x17, 0x29, 0x68],
    [0x19, 0x33, 0x7E],
    [0x1B, 0x3E, 0x94],
    [0x1C, 0x4A, 0xAA],
    [0x1D, 0x56, 0xBF],
    [0x1E, 0x63, 0xD2],
    [0x20, 0x71, 0xDF],
    [0x22, 0x7F, 0xE8],
    [0x25, 0x8C, 0xEF],
    [0x2A, 0x9A, 0xF4],
    [0x31, 0xA7, 0xF7],
    [0x39, 0xB3, 0xFA],
    [0x42, 0xBF, 0xFC],
    [0x4C, 0xC9, 0xFD],
    [0x56, 0xD2, 0xFE],
    [0x62, 0xDA, 0xFE],
    [0x6F, 0xE1, 0xFF],
    [0x7C, 0xE7, 0xFF],
    [0x8A, 0xEC, 0xFF],
    [0x97, 0xF0, 0xFF],
    [0xA4, 0xF3, 0xFF],
    [0xB1, 0xF6, 0xFF],
    [0xBD, 0xF8, 0xFF],
    [0xC8, 0xFA, 0xFF],
    [0xD2, 0xFB, 0xFF],
    [0xDC, 0xFC, 0xFF],
    [0xE4, 0xFD, 0xFF],
    [0xEB, 0xFE, 0xFF],
    [0xF1, 0xFE, 0xFF],
    [0xF6, 0xFF, 0xFF],
    [0xFB, 0xFF, 0xFF],
    [0xFF, 0xFF, 0xFF],
];

/// Toxic BFG emerald-to-chartreuse palette.
const BFG_PALETTE: [[u8; 3]; 37] = [
    [0x05, 0x09, 0x06],
    [0x07, 0x16, 0x09],
    [0x0A, 0x22, 0x0D],
    [0x0C, 0x2F, 0x11],
    [0x0F, 0x3D, 0x14],
    [0x12, 0x4C, 0x17],
    [0x16, 0x5C, 0x1A],
    [0x1B, 0x6C, 0x1D],
    [0x21, 0x7C, 0x1F],
    [0x28, 0x8D, 0x21],
    [0x31, 0x9D, 0x23],
    [0x3B, 0xAD, 0x25],
    [0x47, 0xBC, 0x27],
    [0x55, 0xC9, 0x2A],
    [0x63, 0xD5, 0x2E],
    [0x72, 0xDF, 0x33],
    [0x82, 0xE7, 0x3A],
    [0x91, 0xEE, 0x42],
    [0x9F, 0xF3, 0x4C],
    [0xAC, 0xF6, 0x58],
    [0xB8, 0xF9, 0x65],
    [0xC3, 0xFB, 0x73],
    [0xCD, 0xFC, 0x82],
    [0xD5, 0xFD, 0x91],
    [0xDC, 0xFE, 0x9F],
    [0xE2, 0xFE, 0xAD],
    [0xE8, 0xFF, 0xBA],
    [0xED, 0xFF, 0xC6],
    [0xF1, 0xFF, 0xD1],
    [0xF4, 0xFF, 0xDB],
    [0xF7, 0xFF, 0xE4],
    [0xF9, 0xFF, 0xEB],
    [0xFB, 0xFF, 0xF1],
    [0xFC, 0xFF, 0xF6],
    [0xFE, 0xFF, 0xFA],
    [0xFF, 0xFF, 0xFD],
    [0xFF, 0xFF, 0xFF],
];

/// Synthwave violet-magenta-coral palette.
const SYNTH_PALETTE: [[u8; 3]; 37] = [
    [0x09, 0x05, 0x0F],
    [0x18, 0x08, 0x26],
    [0x28, 0x0B, 0x3D],
    [0x3A, 0x0E, 0x54],
    [0x4E, 0x11, 0x6A],
    [0x64, 0x14, 0x7E],
    [0x7A, 0x17, 0x8E],
    [0x92, 0x1B, 0x99],
    [0xAA, 0x1F, 0x9E],
    [0xC0, 0x24, 0x9E],
    [0xD4, 0x2B, 0x99],
    [0xE4, 0x35, 0x90],
    [0xF0, 0x42, 0x86],
    [0xF8, 0x52, 0x7B],
    [0xFC, 0x63, 0x72],
    [0xFE, 0x74, 0x6B],
    [0xFF, 0x85, 0x67],
    [0xFF, 0x95, 0x66],
    [0xFF, 0xA4, 0x69],
    [0xFF, 0xB2, 0x70],
    [0xFF, 0xBE, 0x7B],
    [0xFF, 0xC9, 0x88],
    [0xFF, 0xD2, 0x97],
    [0xFF, 0xDA, 0xA6],
    [0xFF, 0xE1, 0xB5],
    [0xFF, 0xE7, 0xC3],
    [0xFF, 0xEC, 0xCF],
    [0xFF, 0xF0, 0xDA],
    [0xFF, 0xF4, 0xE3],
    [0xFF, 0xF7, 0xEB],
    [0xFF, 0xF9, 0xF1],
    [0xFF, 0xFB, 0xF6],
    [0xFF, 0xFC, 0xF9],
    [0xFF, 0xFD, 0xFB],
    [0xFF, 0xFE, 0xFD],
    [0xFF, 0xFF, 0xFE],
    [0xFF, 0xFF, 0xFF],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    Doom,
    Plasma,
    Bfg,
    Synth,
}

impl Palette {
    pub fn name(self) -> &'static str {
        match self {
            Self::Doom => "DOOM",
            Self::Plasma => "Plasma",
            Self::Bfg => "BFG",
            Self::Synth => "Synth",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Doom => Self::Plasma,
            Self::Plasma => Self::Bfg,
            Self::Bfg => Self::Synth,
            Self::Synth => Self::Doom,
        }
    }

    pub fn table(self) -> &'static [[u8; 3]; 37] {
        match self {
            Self::Doom => &DOOM_PALETTE,
            Self::Plasma => &PLASMA_PALETTE,
            Self::Bfg => &BFG_PALETTE,
            Self::Synth => &SYNTH_PALETTE,
        }
    }
}

/// Fast xorshift64* PRNG (zero dependencies, deterministic under fixed seed).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn from_clock() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0xDEAD_BEEF_CAFE_BABEu64);
        Self::new(nanos ^ (nanos.rotate_left(17)))
    }

    #[inline]
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D)) >> 32) as u32
    }
}

/// Interactive PSX DOOM Fire simulation host.
pub struct FireHost {
    width: usize,
    height: usize,
    /// Heat grid (`width * height`), values in `0..=36`.
    heat: Vec<u8>,
    palette: Palette,
    /// Wind bias in `-3..=3` (negative = left, positive = right).
    wind: i32,
    /// Flame intensity in `1..=5` (5 = roaring tall flames, 1 = low embers).
    intensity: u8,
    /// Whether the bottom fire emitter row is lit.
    lit: bool,
    paused: bool,
    hud: bool,
    quit: bool,
    rng: Rng,
    /// Minimum duration between simulation ticks (33 ms ≈ 30 FPS).
    frame_interval: Duration,
    last_step: Instant,
    /// Rolling FPS estimator.
    fps_window_start: Instant,
    fps_window_frames: u32,
    fps_display: u32,
    /// Dirty flag for `live_image` so unchanged frames don't rebuild RGBA.
    dirty: bool,
    /// Last processed key `seq` and surface tick `surface_seq`.
    last_seq: i64,
    last_tick: i64,
    /// Whether live wall-clock ticking is enabled (false in deterministic unit tests).
    live_clock: bool,
}

impl FireHost {
    /// Interactive live-clock DOOM Fire host (30 FPS).
    pub fn live(cols: usize, rows: usize) -> Self {
        let mut host = Self::with_rng(cols, rows, Rng::from_clock(), true);
        host.prewarm(90);
        host
    }

    /// Deterministic fixed-seed DOOM Fire host for headless VT100 tests.
    pub fn deterministic(cols: usize, rows: usize, seed: u64) -> Self {
        let mut host = Self::with_rng(cols, rows, Rng::new(seed), false);
        host.prewarm(90);
        host
    }

    fn with_rng(cols: usize, rows: usize, rng: Rng, live_clock: bool) -> Self {
        let w = cols.max(4);
        let fire_rows = rows.saturating_sub(1).max(2);
        let h = fire_rows * 2;
        let mut heat = vec![0u8; w * h];
        for x in 0..w {
            heat[(h - 1) * w + x] = MAX_HEAT;
        }
        let now = Instant::now();
        Self {
            width: w,
            height: h,
            heat,
            palette: Palette::Doom,
            wind: 0,
            intensity: 4,
            lit: true,
            paused: false,
            hud: true,
            quit: false,
            rng,
            frame_interval: Duration::from_millis(33),
            last_step: now,
            fps_window_start: now,
            fps_window_frames: 0,
            fps_display: 30,
            dirty: true,
            last_seq: -1,
            last_tick: -1,
            live_clock,
        }
    }

    fn prewarm(&mut self, steps: usize) {
        for _ in 0..steps {
            self.step_simulation();
        }
        self.dirty = true;
    }

    /// Resize the pixel grid to match `(cols, fire_rows * 2)`.
    pub fn resize_canvas(&mut self, cols: usize, rows: usize) {
        let w = cols.max(4);
        let fire_rows = if self.hud {
            rows.saturating_sub(1).max(2)
        } else {
            rows.max(2)
        };
        let h = fire_rows * 2;
        if w == self.width && h == self.height {
            return;
        }
        let mut next = vec![0u8; w * h];
        // Copy bottom-aligned slice of existing flames so resizing feels seamless.
        let copy_h = h.min(self.height);
        let copy_w = w.min(self.width);
        for dy in 0..copy_h {
            let src_y = self.height - 1 - dy;
            let dst_y = h - 1 - dy;
            for x in 0..copy_w {
                next[dst_y * w + x] = self.heat[src_y * self.width + x];
            }
        }
        if self.lit {
            for x in 0..w {
                next[(h - 1) * w + x] = MAX_HEAT;
            }
        }
        self.width = w;
        self.height = h;
        self.heat = next;
        self.dirty = true;
    }

    /// Advance the DOOM Fire cellular automaton by one step.
    pub fn step_simulation(&mut self) {
        let w = self.width;
        let h = self.height;
        if w == 0 || h < 2 {
            return;
        }

        // Update the bottom heat source row (either blazing or cooling down smoothly).
        let bottom = (h - 1) * w;
        if self.lit {
            for x in 0..w {
                let cur = self.heat[bottom + x];
                if cur < MAX_HEAT {
                    let boost = 2 + (self.rng.next_u32() % 4) as u8;
                    self.heat[bottom + x] = cur.saturating_add(boost).min(MAX_HEAT);
                }
            }
        } else {
            for x in 0..w {
                let cur = self.heat[bottom + x];
                if cur > 0 {
                    let cool = 1 + (self.rng.next_u32() % 3) as u8;
                    self.heat[bottom + x] = cur.saturating_sub(cool);
                }
            }
        }

        // Scale cooling probability gently with canvas height & intensity so flames
        // reach nicely up the screen whether the terminal is 20 rows or 70 rows tall.
        // Base PSX DOOM decays by `r & 1` (avg 0.5 per row) on ~168px height.
        // On a 48px terminal, higher decay keeps the flame crest inside the viewport;
        // on a 140px tall terminal, gentler decay lets flames lick near the top.
        let target_height = match self.intensity {
            1 => (h as f32 * 0.35).max(8.0),
            2 => (h as f32 * 0.52).max(12.0),
            3 => (h as f32 * 0.68).max(16.0),
            4 => (h as f32 * 0.85).max(20.0),
            _ => (h as f32 * 1.15).max(26.0),
        };
        // Expected decay per pixel row ≈ MAX_HEAT / target_height.
        // We compute a 16-bit threshold for 0 vs 1 vs 2 decay steps.
        let avg_decay = (f32::from(MAX_HEAT) / target_height).clamp(0.18, 3.2);
        let floor_decay = avg_decay.floor() as u8;
        let frac_prob = ((avg_decay - f32::from(floor_decay)) * 256.0) as u32;

        // Propagate heat upward from row y (1..h) into row y-1.
        for y in 1..h {
            let src_row = y * w;
            let dst_row = (y - 1) * w;
            for x in 0..w {
                let pixel = self.heat[src_row + x];
                if pixel == 0 {
                    self.heat[dst_row + x] = 0;
                    continue;
                }
                let r = self.rng.next_u32();
                // Lateral drift: PSX DOOM uses `(r & 3) - 1`, shifted by user wind.
                let jitter = (r & 3) as i32 - 1;
                let spread = jitter + self.wind;
                let dst_x = (x as i32 + spread).rem_euclid(w as i32) as usize;

                // Vertical cooling: floor_decay + probabilistic +1 + tiny flicker.
                let roll = (r >> 8) & 0xFF;
                let extra = u8::from(roll < frac_prob);
                let flicker = u8::from(((r >> 16) & 7) == 0);
                let decay = floor_decay.saturating_add(extra).saturating_add(flicker);
                self.heat[dst_row + dst_x] = pixel.saturating_sub(decay);
            }
        }
        self.dirty = true;
    }

    /// Encode current heat buffer into an RGBA `Decoded` frame for `exact-terminal`.
    fn render_rgba(&self) -> Decoded {
        let pal = self.palette.table();
        let mut rgba = Vec::with_capacity(self.width * self.height * 4);
        for &h in &self.heat {
            let [r, g, b] = pal[(h as usize).min(MAX_HEAT as usize)];
            rgba.push(r);
            rgba.push(g);
            rgba.push(b);
            rgba.push(255);
        }
        Decoded {
            width: self.width as u32,
            height: self.height as u32,
            rgba,
            png: Vec::new(),
        }
    }

    pub fn palette(&self) -> Palette {
        self.palette
    }

    pub fn wind(&self) -> i32 {
        self.wind
    }

    pub fn intensity(&self) -> u8 {
        self.intensity
    }

    pub fn is_lit(&self) -> bool {
        self.lit
    }

    pub fn max_heat(&self) -> u8 {
        self.heat.iter().copied().max().unwrap_or(0)
    }

    fn handle_key(&mut self, k: &str, cols: usize, rows: usize) {
        match k {
            "q" | "Q" | "Ctrl+c" => self.quit = true,
            "p" | "P" => {
                self.palette = self.palette.next();
                self.dirty = true;
            }
            "1" => {
                self.palette = Palette::Doom;
                self.dirty = true;
            }
            "2" => {
                self.palette = Palette::Plasma;
                self.dirty = true;
            }
            "3" => {
                self.palette = Palette::Bfg;
                self.dirty = true;
            }
            "4" => {
                self.palette = Palette::Synth;
                self.dirty = true;
            }
            "ArrowLeft" | "h" => {
                self.wind = (self.wind - 1).max(-3);
            }
            "ArrowRight" | "l" => {
                self.wind = (self.wind + 1).min(3);
            }
            "ArrowUp" | "k" => {
                self.intensity = (self.intensity + 1).min(5);
            }
            "ArrowDown" | "j" => {
                self.intensity = self.intensity.saturating_sub(1).max(1);
            }
            "e" | "E" => {
                self.lit = !self.lit;
                self.paused = false;
            }
            " " => {
                self.paused = !self.paused;
            }
            "f" | "F" => {
                self.hud = !self.hud;
                self.resize_canvas(cols, rows);
            }
            "r" | "R" => {
                self.palette = Palette::Doom;
                self.wind = 0;
                self.intensity = 4;
                self.lit = true;
                self.paused = false;
                self.hud = true;
                self.resize_canvas(cols, rows);
                self.prewarm(40);
            }
            _ => {}
        }
    }

    fn snapshot_value(&self) -> Value {
        let wind_str = match self.wind {
            w if w < 0 => format!("Wind {} {}", "←".repeat((-w) as usize), w),
            w if w > 0 => format!("Wind {} +{}", "→".repeat(w as usize), w),
            _ => "Wind · 0".into(),
        };
        let heat_str = format!("Heat {}/5", self.intensity);
        let dims_str = format!("{}×{}px", self.width, self.height);
        let status = if self.paused {
            "PAUSED"
        } else if !self.lit {
            "COOLING"
        } else {
            ""
        };
        let fps_str = if self.paused {
            "0 fps".into()
        } else {
            format!("{} fps", self.fps_display)
        };
        Value::Record(
            vec![
                Value::str(LIVE_SRC),
                Value::str(self.palette.name()),
                Value::str(&wind_str),
                Value::str(&heat_str),
                Value::str(&fps_str),
                Value::str(status),
                Value::Bool(self.hud),
                Value::Bool(false),
                Value::str(&dims_str),
            ]
            .into(),
        )
    }
}

fn arg_num(args: &[Value], idx: usize, default: f64) -> f64 {
    match args.get(idx) {
        Some(Value::Number(n)) => *n,
        _ => default,
    }
}

impl CallHandler for FireHost {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        if source != "snapshot" {
            return Err(format!("unknown call `{source}`"));
        }
        let seq = arg_num(args, 0, 0.0) as i64;
        let key = args.get(1).and_then(Value::as_str).unwrap_or("");
        let vp_w = arg_num(args, 2, 800.0);
        let vp_h = arg_num(args, 3, 400.0);
        let tick = arg_num(args, 4, 0.0) as i64;
        let cols = ((vp_w / f64::from(exact_terminal::COLUMN)).round() as usize).max(4);
        let rows = ((vp_h / f64::from(exact_terminal::ROW)).round() as usize).max(3);

        self.resize_canvas(cols, rows);

        if seq != self.last_seq {
            self.last_seq = seq;
            if !key.is_empty() {
                self.handle_key(key, cols, rows);
            }
        }
        if tick != self.last_tick {
            let first = self.last_tick < 0;
            self.last_tick = tick;
            if !first && !self.paused {
                self.step_simulation();
            }
        }
        Ok(self.snapshot_value())
    }

    fn should_quit(&self) -> bool {
        self.quit
    }

    fn on_resize(&mut self, cols: usize, rows: usize) {
        self.resize_canvas(cols, rows);
    }

    fn poll_interval_ms(&self) -> u64 {
        if self.paused {
            100
        } else {
            33
        }
    }

    fn poll_changed(&mut self) -> bool {
        if !self.live_clock || self.paused {
            return false;
        }
        let now = Instant::now();
        if now.duration_since(self.last_step) + Duration::from_millis(1) >= self.frame_interval {
            self.last_step += self.frame_interval;
            if now.duration_since(self.last_step) > self.frame_interval {
                self.last_step = now;
            }
            self.fps_window_frames += 1;
            let elapsed = now.duration_since(self.fps_window_start);
            if elapsed >= Duration::from_millis(500) {
                let secs = elapsed.as_secs_f64().max(0.001);
                self.fps_display = (f64::from(self.fps_window_frames) / secs).round() as u32;
                self.fps_window_start = now;
                self.fps_window_frames = 0;
            }
            true
        } else {
            false
        }
    }

    fn live_image(&mut self, src: &str) -> Option<Decoded> {
        if src == LIVE_SRC && self.dirty {
            self.dirty = false;
            Some(self.render_rgba())
        } else {
            None
        }
    }
}
