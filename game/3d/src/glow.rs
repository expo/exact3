//! Emission that follows a track (LLP 1183.008.004): a [`Glow`] beside an
//! owner's [`crate::Solid`] draws that solid's emission from a [`Track`], which
//! the producer's shader evaluates at each frame's tick and phase.
//!
//! `present` writes a glow once, when its cause happens; nothing rewrites it while
//! it runs, so its scope reruns at no tick of the curve and no byte of it is
//! written again. The solid's own payload carries the track in slots the
//! material leaves free: the value and whether a track is there; the target and
//! the curve; the start's two words, its phase and the duration. The shader reads
//! the displayed time the renderer gives the producers that ask
//! (`Registrar::displayed_tick`: the tick shown, as two words, and its phase in
//! 256ths). Its deadline ([`exact_game_core::Look::until`], from the `tracks:`
//! list) keeps frames coming until the curve ends.
//!
//! A producer draws glows once told it does ([`crate::Solids::glows`]); one not
//! told links none of it, and its shader text is as it was.

use crate::Solid;
#[cfg(not(exact_baked_shaders))]
use exact_game_core::data::{find, Replaced};
use exact_game_core::{components, Owner, Track};
use exact_game_render_core::{Changes, Registrar};

/// A solid's emission, in candela a square metre, while it follows a track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glow {
    pub emissive: Track<[f32; 3]>,
}

impl Glow {
    /// Emission that follows `emissive`.
    pub fn new(emissive: Track<[f32; 3]>) -> Glow {
        Glow { emissive }
    }
}

components! { tracks: [Glow(emissive)] }

/// The payload's first slot the glow writes: after the material's twelve.
const FIRST: usize = 12;

exact_game_core::math::shader_fns! {
    use exact_game_core::sampling;

    /// One channel of a glow's emission at a tick and a phase.
    fn lit_glow_channel(
        value: f32,
        goal: f32,
        tick_lo: u32,
        tick_hi: u32,
        phase: f32,
        start_lo: u32,
        start_hi: u32,
        start_phase: u32,
        ticks: u32,
        curve: u32,
    ) -> f32 {
        let fraction = exact_track_fraction(
            tick_lo,
            tick_hi,
            phase,
            start_lo,
            start_hi,
            start_phase,
            ticks,
            curve,
            false,
        );
        return exact_track_f32(value, goal, fraction, curve);
    }
}

/// What the lit shader adds for glows: the track's definition and the glow's
/// emission at the displayed time, which replaces the material's.
#[cfg(not(exact_baked_shaders))]
const WGSL: &str = r"
fn lit_glow(m: array<vec4f, 8>) -> vec3f {
    if (m[3].w == 0.0) {
        return m[1].rgb;
    }
    let s = bitcast<vec4u>(m[5]);
    let k = exact_globals.time;
    let p = f32(k.z) / 256.0;
    let curve = u32(m[4].w);
    return vec3f(
        lit_glow_channel(m[3].x, m[4].x, k.x, k.y, p, s.x, s.y, s.z, s.w, curve),
        lit_glow_channel(m[3].y, m[4].y, k.x, k.y, p, s.x, s.y, s.z, s.w, curve),
        lit_glow_channel(m[3].z, m[4].z, k.x, k.y, p, s.x, s.y, s.z, s.w, curve));
}
";

/// The start of the lit shader's line the glow replaces: the material's emission
/// (local lights, where given, add theirs after it).
#[cfg(not(exact_baked_shaders))]
const EMISSION: &str = "var c = m[1].rgb";

/// An owner, its glow's track, and the solid last put for it.
type Row = (Owner, Option<Track<[f32; 3]>>, Option<Solid>);

/// The glows a producer was given, by owner, each with the solid last put for it.
#[derive(Default)]
pub(crate) struct Glows {
    rows: Vec<Row>,
}

/// What a producer given glows asks of them. Only [`crate::Solids::glows`] makes
/// one, so a producer never told reaches none of its code.
pub(crate) trait Glowing {
    /// Declares the glow look and the displayed time the shader reads.
    fn register(&self, r: &mut Registrar<'_>);
    /// Adds the glow to the lit shader's text.
    #[cfg(not(exact_baked_shaders))]
    fn text(&self, text: &mut String);
    /// Keeps each changed glow's track, and returns the owners whose glow
    /// changed, each with the solid last put for it, to put again.
    fn sync(&mut self, changes: &Changes<'_>) -> Vec<(Owner, Solid)>;
    /// Keeps the solid put for `owner`, which a change of its glow alone puts again.
    fn solid(&mut self, owner: &Owner, solid: Option<&Solid>);
    /// Whether `owner` has a glow, which its solid draws from a payload of its own.
    fn has(&self, owner: &Owner) -> bool;
    /// Writes `owner`'s glow, if it has one, into its solid's payload bytes.
    fn write(&self, owner: &Owner, payload: &mut [u8]);
}

/// A producer's glows, made by [`crate::Solids::glows`].
pub(crate) fn glows() -> Box<dyn Glowing> {
    Box::new(Glows::default())
}

impl Glowing for Glows {
    fn register(&self, r: &mut Registrar<'_>) {
        r.look::<Glow>();
        r.displayed_tick();
        r.shader_part(11, &[1]);
    }

    #[cfg(not(exact_baked_shaders))]
    fn text(&self, text: &mut String) {
        let at = find(text, EMISSION).expect("the lit shader's emission");
        let after = &text[at + EMISSION.len()..];
        assert!(find(after, EMISSION).is_none(), "the lit shader's emission");
        *text = text.replaced(EMISSION, "var c = lit_glow(m)");
        text.push_str(exact_game_core::TRACK_WGSL);
        text.push_str(TEXT);
        text.push_str(WGSL);
    }

    fn sync(&mut self, changes: &Changes<'_>) -> Vec<(Owner, Solid)> {
        let mut again = Vec::new();
        for (owner, glow) in changes.of::<Glow>() {
            let track = glow.map(|g| g.emissive);
            if let Some(g) = &track {
                check(g);
            }
            self.set(owner, |row| row.1 = track);
            let at = self.rows.binary_search_by(|row| row.0.cmp(owner));
            if let Some(solid) = at.ok().and_then(|at| self.rows[at].2.clone()) {
                again.push((owner.clone(), solid));
            }
        }
        again
    }

    fn solid(&mut self, owner: &Owner, solid: Option<&Solid>) {
        self.set(owner, |row| row.2 = solid.cloned());
    }

    fn has(&self, owner: &Owner) -> bool {
        let at = self.rows.binary_search_by(|row| row.0.cmp(owner));
        at.is_ok_and(|at| self.rows[at].1.is_some())
    }

    fn write(&self, owner: &Owner, payload: &mut [u8]) {
        let Ok(at) = self.rows.binary_search_by(|row| row.0.cmp(owner)) else {
            return;
        };
        let Some(track) = self.rows[at].1 else {
            return;
        };
        let words = encode(&track);
        let slots = &mut payload[FIRST * 4..(FIRST + 12) * 4];
        for (bytes, word) in slots.chunks_mut(4).zip(words) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
    }
}

/// Refuses a track a shader cannot draw.
fn check(track: &Track<[f32; 3]>) {
    let finite = |c: &[f32; 3]| c.iter().all(|e| e.is_finite() && *e >= 0.0);
    assert_with_values!(
        finite(&track.value) && finite(&track.target),
        "a `Glow`'s emission is finite and not negative",
        "a `Glow`'s emission is finite and not negative: {track:?}"
    );
}

impl Glows {
    fn set(&mut self, owner: &Owner, f: impl FnOnce(&mut Row)) {
        let at = match self.rows.binary_search_by(|row| row.0.cmp(owner)) {
            Ok(at) => at,
            Err(at) => {
                self.rows.insert(at, (owner.clone(), None, None));
                at
            }
        };
        f(&mut self.rows[at]);
        if self.rows[at].1.is_none() && self.rows[at].2.is_none() {
            self.rows.remove(at);
        }
    }
}

/// A track as the shader reads it, twelve words after the material's: the value
/// and one; the target and the curve; the start's low and high words, its phase
/// and the duration. The first eight are numbers, the last four whole words.
pub fn encode(track: &Track<[f32; 3]>) -> [u32; 12] {
    let [r, g, b] = track.value;
    let [tr, tg, tb] = track.target;
    let start = track.start.0;
    let numbers = [r, g, b, 1.0, tr, tg, tb, track.curve as u32 as f32];
    let mut words = [0; 12];
    for (word, number) in words.iter_mut().zip(numbers) {
        *word = number.to_bits();
    }
    words[8..].copy_from_slice(&[
        start as u32,
        (start >> 32) as u32,
        u32::from(track.phase.bits()),
        track.ticks,
    ]);
    words
}

/// What the shader draws for a glow's words ([`encode`]) at a clock: the same
/// definition the shader runs, as Rust.
pub fn drawn(words: &[u32; 12], tick: u64, phase: f32) -> [f32; 3] {
    let number = |n: usize| f32::from_bits(words[n]);
    let curve = number(7) as u32;
    [0, 1, 2].map(|c| {
        lit_glow_channel(
            number(c),
            number(4 + c),
            tick as u32,
            (tick >> 32) as u32,
            phase,
            words[8],
            words[9],
            words[10],
            words[11],
            curve,
        )
    })
}
