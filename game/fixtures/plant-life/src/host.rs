//! What the page adds to the drawn game, and the window shares: its producers, its
//! sounds, the cues a player hears, and the notes a page is told.
//!
//! The simulation's cues are its own: a tick that plants, waters, feeds, refills or
//! picks leaves a cue for it, and an action leaves a note. A host hears them as
//! one-shot sounds ([`heard`] turns each into the audio crate's play cue as it is
//! delivered), and a page is told each note as an event; neither changes what the
//! world emits, so its hash and its saves are the simulation's.

use crate::art::Models;
use crate::hud::{Note, What};
use crate::{FED, NOTE, PICKED, PLANTED, REFILLED, WATERED};
use exact_game_audio::{
    Audio, BusId, Envelope, Filter, Gain, Noise, Oscillator, Pitch, Play, SoundId, Source, Wave,
    PLAY,
};
use exact_game_core::data;
use exact_game_core::{Cue, CueKey, Outbound};
use exact_game_session::Arrives;
use exact_game_session::{Entry, Unread};

/// The actions a page presses: the simulation's, and the view's.
pub const ACTIONS: [&str; 13] = [
    "act", "water", "refill", "feed", "jump", "north", "south", "east", "west", "overview",
    "smooth", "look", "closeup",
];

/// The sounds, by name.
pub const PLANT: SoundId = SoundId::named("plant-life.plant");
pub const WATER: SoundId = SoundId::named("plant-life.water");
pub const FEED: SoundId = SoundId::named("plant-life.feed");
pub const REFILL: SoundId = SoundId::named("plant-life.refill");
pub const PICK: SoundId = SoundId::named("plant-life.pick");
pub const SALE: SoundId = SoundId::named("plant-life.sale");
/// What weather sounds like while it lasts: a voice the picture declares.
pub const RAIN: SoundId = SoundId::named("plant-life.rain");

fn tone(wave: Wave, hz: f32, seconds: f32, decay: f32) -> Source {
    Source::Oscillator(Oscillator {
        wave,
        hz,
        seconds,
        envelope: Envelope {
            attack: 0.005,
            decay,
            sustain: 0.25,
            release: 0.08,
        },
    })
}

fn noise(seconds: f32, attack: f32, sustain: f32, release: f32) -> Source {
    let decay = 0.1;
    let envelope = Envelope {
        attack,
        decay,
        sustain,
        release,
    };
    Source::Noise(Noise { seconds, envelope })
}

/// The sound bank, made in code: filtered noise bursts and warm harmonic tones.
pub fn sounds() -> Audio {
    Audio::new()
        .bus("effects")
        .sound("plant-life.plant", noise(0.16, 0.002, 0.1, 0.05))
        .filter("plant-life.plant", Filter::low_pass(620.0))
        .sound("plant-life.water", tone(Wave::Sine, 540.0, 0.28, 0.18))
        .filter("plant-life.water", Filter::low_pass(2400.0))
        .sound("plant-life.feed", tone(Wave::Triangle, 330.0, 0.22, 0.12))
        .filter("plant-life.feed", Filter::low_pass(1800.0))
        .sound("plant-life.refill", tone(Wave::Sine, 280.0, 0.38, 0.28))
        .filter("plant-life.refill", Filter::low_pass(1400.0))
        .sound("plant-life.pick", tone(Wave::Triangle, 880.0, 0.2, 0.11))
        .filter("plant-life.pick", Filter::low_pass(3600.0))
        .sound("plant-life.sale", tone(Wave::Triangle, 1175.0, 0.26, 0.14))
        .filter("plant-life.sale", Filter::low_pass(4200.0))
        .sound("plant-life.rain", noise(2.0, 0.3, 0.9, 0.5))
        .filter("plant-life.rain", Filter::low_pass(1100.0))
}

/// The sound a delivered cue is heard as, if any.
pub fn sound_of(cue: &Cue) -> Option<(SoundId, f32)> {
    match cue.key.kind {
        k if k == PLANTED.id => Some((PLANT, 0.5)),
        k if k == WATERED.id => Some((WATER, 0.4)),
        k if k == FED.id => Some((FEED, 0.4)),
        k if k == REFILLED.id => Some((REFILL, 0.4)),
        k if k == PICKED.id => Some((PICK, 0.35)),
        k if k == NOTE.id => match cue.value::<Note>() {
            Ok(note) if note.what == What::Sold && note.coins > 0 => Some((SALE, 0.3)),
            Ok(note) if note.what == What::Delivered => Some((SALE, 0.3)),
            _ => None,
        },
        _ => None,
    }
}

/// What a sound player reads: the deliveries, with each cue a player hears also
/// given as the audio crate's one-shot, numbered apart from the cues of its tick.
pub fn heard(entries: &[Entry]) -> Vec<Entry> {
    let mut out = Vec::with_capacity(entries.len());
    for (n, entry) in entries.iter().enumerate() {
        out.push(entry.clone());
        let (history, cue, replayed) = match entry {
            Entry::Out {
                history,
                out: Outbound::Cue(cue),
            } => (*history, cue, false),
            Entry::Out {
                history,
                out: Outbound::Replayed(cue),
            } => (*history, cue, true),
            _ => continue,
        };
        let Some((sound, gain)) = sound_of(cue) else {
            continue;
        };
        let play = Play {
            sound,
            bus: BusId::named("effects"),
            gain: Gain::new(gain),
            pitch: Pitch::UNITY,
            place: None,
        };
        let key = CueKey {
            tick: cue.key.tick,
            kind: PLAY.id,
            source: None,
            n: u32::MAX - n as u32,
        };
        let cue = Cue {
            key,
            payload: data::encode(&play),
        };
        out.push(Entry::Out {
            history,
            out: if replayed {
                Outbound::Replayed(cue)
            } else {
                Outbound::Cue(cue)
            },
        });
    }
    out
}

/// The deliveries with their heard one-shots, for a sound player's `take`.
pub fn with_heard<R>(unread: Unread<'_>, take: impl FnOnce(Unread<'_>) -> R) -> R {
    let entries = heard(unread.entries);
    take(Unread {
        lost: unread.lost,
        entries: &entries,
        history: unread.history,
    })
}

/// The garden's producers before its art arrives: the lit post that exposes
/// and tone-maps the scene, which its view asks for. Its solids, which draw the
/// art, are added when the art's catalogue is shelved (`art::add_to`).
pub fn producers(renderer: &mut exact_game_render_core::Renderer) {
    renderer.msaa(exact_game_render_core::SampleCount::Four);
    // A page built with the seed `unlit-post` has no lit post, so its lit view is refused at attach.
    #[cfg(not(plant_life_seed_unlit))]
    renderer.add(exact_game_post::post!(
        lit;
        builtins,
        exact_game_post::AmbientOcclusion,
        exact_game_post::Bloom,
    ));
    // Both hosts attach the garden's view as view 0.
    renderer.light(exact_game_core::ViewId(0));
}

/// A page's shelving of the art (the asset shell's `shelve`): adds the solids
/// that draw it from the catalogue in the input, and leaves in the output the
/// digests of every record to fetch, as little-endian `u64`s.
pub fn shelve(s: &mut exact_game_web::Session) -> u32 {
    let catalogue = std::mem::take(&mut s.bytes);
    let done = s.shared().shelve_with(catalogue, crate::art::add_to);
    let wanted = s.shared().arrives(|m: &mut Models| m.wanted());
    s.output.clear();
    wanted
        .unwrap_or_default()
        .iter()
        .for_each(|d| s.output.extend(d.to_le_bytes()));
    s.done(done)
}

fn missed((why, handle): exact_game_asset::Missed) -> exact_game_session::Refusal {
    exact_game_session::refusal::asset(handle, why.code(), why.fix())
}

/// Gives the record in the input, fetched by `digest`.
pub fn record(s: &mut exact_game_web::Session, digest: u64) -> u32 {
    let bytes = std::mem::take(&mut s.bytes);
    let done = s.shared().arrives(|m: &mut Models| m.record(digest, bytes));
    s.done(done.and_then(|r| r.map_err(missed)))
}

/// Refuses arrival, naming the first record that has not come.
pub fn absent(s: &mut exact_game_web::Session) -> u32 {
    let first = s.shared().arrives(|m: &mut Models| m.missing());
    let refused =
        first.and_then(|h| Err(missed((exact_game_asset::Refused::Absent, h.unwrap_or(0)))));
    s.done(refused)
}

/// Leaves in the output the frame that writes the last step of arrival.
pub fn upload(s: &mut exact_game_web::Session) -> u32 {
    let done = s.shared().upload();
    let done = done.map(|frame| s.encode(frame, false));
    s.done(done)
}

impl exact_game_web::WebGame for crate::Drawn {
    #[cfg(not(plant_life_seed_unlit))]
    fn renderer(generation: u32, lifetime: u64) -> exact_game_web::Renderer {
        exact_game_web::Renderer::for_post(Default::default(), generation, lifetime)
    }
    fn producers(renderer: &mut exact_game_web::Renderer) {
        producers(renderer);
    }
    fn identity() -> exact_game_core::Identity {
        crate::IDENTITY
    }
}

/// The note an entry delivered, if it was told in `history`.
pub fn note(entry: &Entry, history: u64) -> Option<&Cue> {
    match entry {
        Entry::Out {
            history: told,
            out: Outbound::Cue(cue),
        } if *told == history && cue.key.kind == NOTE.id => Some(cue),
        _ => None,
    }
}

/// One page's publications and its notes: the bridge's publications, and the
/// game's note cues as events named for their kind.
pub struct Told {
    publications: Option<exact_game_session::PublicationReader>,
    notes: Option<exact_game_session::Reader>,
}

impl Told {
    pub fn new(s: &mut exact_game_web::Session, publications: bool) -> Told {
        Told {
            publications: publications.then(|| s.shared().publications()),
            notes: None,
        }
    }

    pub fn attach(&mut self, s: &mut exact_game_web::Session) -> u32 {
        self.notes = Some(s.reader());
        0
    }

    /// The publication history, including a load made while a packet waits for credit.
    pub fn history(&mut self, s: &mut exact_game_web::Session) -> u64 {
        self.publications.as_mut().map_or(0, |reader| {
            s.shared()
                .publication_history(reader)
                .unwrap_or_else(|_| panic!("a live publication reader"))
        })
    }

    /// Changed publications, withdrawals, and the notes delivered since the last take.
    pub fn take(&mut self, s: &mut exact_game_web::Session) -> u32 {
        use exact_game_web::HostRecord;
        let mut rows = Vec::new();
        if let Some(reader) = &mut self.publications {
            let done = s.shared().take_publications(reader, &mut |p| {
                rows.push(HostRecord {
                    kind: if p.bytes().is_some() { 0 } else { 3 },
                    name: p.name().into(),
                    payload: p.bytes().unwrap_or_default().into(),
                })
            });
            if done.is_err() {
                return s.done(done);
            }
        }
        if let Some(reader) = &self.notes {
            let code = s.take(reader, &mut |_, unread| {
                if unread.lost != 0 {
                    rows.push(HostRecord {
                        kind: 2,
                        name: String::new(),
                        payload: unread.lost.to_le_bytes().into(),
                    });
                }
                for cue in unread
                    .entries
                    .iter()
                    .filter_map(|e| note(e, unread.history))
                {
                    rows.push(HostRecord {
                        kind: 1,
                        name: NOTE.name.into(),
                        payload: cue.payload.clone(),
                    });
                }
            });
            if code != 0 {
                return code;
            }
        }
        s.output = if rows.is_empty() {
            Vec::new()
        } else {
            data::encode(&rows)
        };
        0
    }
}

#[cfg(all(target_arch = "wasm32", feature = "standalone-web-export"))]
mod page {
    use super::Told;
    use exact_game_web_sound::Sound;

    exact_game_web::export!(crate::Drawn, supplied);
    exact_game_web::export_looks!(crate::tuning::Tuning);
    exact_game_web_store::export!();

    // The asset shell's calls, arriving the art as `art::Models` does.
    exact_game_web::calls! {
        shelve(s) -> u32 = super::shelve(s);
        record(s, digest: u64) -> u32 = super::record(s, digest);
        absent(s) -> u32 = super::absent(s);
        arrived(s) -> u32 = u32::from(s.shared().arrived());
        upload(s) -> u32 = super::upload(s);
        pictures_facts(_s) -> u64 = <exact_game_asset::Facts as exact_game_core::Component>::ID;
    }

    exact_game_web::calls! {
        bridge_new(s, publications: bool) -> *mut Told = Box::into_raw(Box::new(Told::new(s, publications)));
        bridge_holding(s) -> u32 = exact_game_web::bridge_holding(s);
        bridge_history(s, told: &mut Told) -> u64 = told.history(s);
        bridge_take(s, told: &mut Told) -> u32 = told.take(s);
        messages_attach(s, told: &mut Told) -> u32 = told.attach(s);
    }

    fn take(sound: &mut Sound, s: &mut exact_game_web::Session) -> u32 {
        let reader = sound.reader().clone();
        s.take(&reader, &mut |w, unread| {
            super::with_heard(unread, |unread| sound.take(w, unread))
        })
    }

    exact_game_web_sound::sound_calls! {
        sound_new(s: &mut exact_game_web::Session) -> *mut Sound = match s.world() {
            Some(_) => Box::into_raw(Box::new(Sound::new(&super::sounds(), s.reader()))),
            None => std::ptr::null_mut(),
        };
        sound_sounds(x: &mut Sound) -> () = x.sounds();
        sound_open(x: &mut Sound, rate: u32) -> () = x.open(rate);
        sound_close(x: &mut Sound) -> () = x.close();
        sound_take(x: &mut Sound, s: &mut exact_game_web::Session) -> u32 = take(x, s);
        sound_output(x: &Sound) -> *const u8 = x.output.as_ptr();
        sound_output_len(x: &Sound) -> u32 = x.output.len() as u32;
        sound_count(x: &Sound, i: u32) -> u64 = x.counts.get(i as usize).map_or(u64::MAX, |c| *c);
        sound_keys(x: &mut Sound) -> *const u64 = x.ledger.words().as_ptr();
        sound_keys_len(x: &Sound) -> u32 = 5 * x.ledger.keys().len() as u32;
    }
}
