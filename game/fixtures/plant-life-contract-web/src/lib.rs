//! Embedded Contract HUD Web WASM entry for Plant Life (LLP 1225.003 D1):
//! exports [`ContractWindowed`] accepting raw plain-text commands on
//! `plant-life.say` and publishing single-source Rust `hud_json`
//! (`Shape::Str(Cap(65_000))`) with derived unread toast/refusal notes and
//! bag-order caching, at 0 B cost to standalone `exact-game-plant-life`.
#![forbid(unsafe_code)]

use exact_game_core::data;
use exact_game_plant_life::contract_hud::{
    HudJson, HudProjector, HUD_JSON_MAX_BYTES, HUD_JSON_NAME,
};

/// Session-owned Contract HUD bridge for Web (`embed.mjs`): tracks publication
/// history epoch for snapshot/restore resets, drains unread `NOTE` and
/// `SAY_REFUSED` cues into [`HudProjector`], and emits `hud_json` (`HudJson`)
/// plus snapshot-end markers (`kind = 5`).
pub struct ContractTold {
    publications: Option<exact_game_session::PublicationReader>,
    cues: Option<exact_game_session::Reader>,
    projector: HudProjector,
    epoch: u64,
    omit_hud: bool,
}

impl ContractTold {
    pub fn new(s: &mut exact_game_web::Session, publications: bool) -> Self {
        Self {
            publications: publications.then(|| s.shared().publications()),
            cues: publications.then(|| s.reader()),
            projector: HudProjector::default(),
            epoch: 0,
            omit_hud: false,
        }
    }

    pub fn omit(&mut self, s: &mut exact_game_web::Session) -> u32 {
        match data::decode::<String>(&s.bytes) {
            Ok(name) => {
                if name == HUD_JSON_NAME {
                    self.omit_hud = true;
                }
                0
            }
            Err(_) => 1,
        }
    }

    pub fn attach(&mut self, s: &mut exact_game_web::Session) -> u32 {
        if self.cues.is_none() {
            self.cues = Some(s.reader());
        }
        0
    }

    pub fn history(&mut self, s: &mut exact_game_web::Session) -> u64 {
        self.publications.as_mut().map_or(0, |reader| {
            s.shared()
                .publication_history(reader)
                .unwrap_or_else(|_| panic!("a live publication reader"))
        })
    }

    pub fn take(&mut self, s: &mut exact_game_web::Session) -> u32 {
        use exact_game_web::HostRecord;

        let epoch = self.history(s);
        let snapshot = epoch != std::mem::replace(&mut self.epoch, epoch);
        if snapshot {
            self.projector.reset();
        }

        if let Some(reader) = self.cues.clone() {
            let code = s.take(&reader, &mut |_, unread| {
                self.projector.observe_entries(unread.entries);
            });
            if code != 0 {
                return code;
            }
        }

        let mut rows = Vec::new();
        if self.publications.is_some() && !self.omit_hud {
            let json = s.shared().read(|sim| {
                if snapshot {
                    Some(self.projector.project_force(sim))
                } else {
                    self.projector.project_if_changed(sim)
                }
            });
            match json {
                Ok(Some(text)) => {
                    let encoded = data::encode(&HudJson(text));
                    if encoded.len() <= HUD_JSON_MAX_BYTES as usize + 4 {
                        rows.push(HostRecord {
                            kind: 0,
                            name: HUD_JSON_NAME.into(),
                            payload: encoded,
                        });
                    } else {
                        let mut payload = vec![0u8];
                        payload.extend((encoded.len() as u32).to_le_bytes());
                        payload.extend(HUD_JSON_MAX_BYTES.to_le_bytes());
                        payload.extend(HUD_JSON_NAME.as_bytes());
                        rows.push(HostRecord {
                            kind: 4,
                            name: HUD_JSON_NAME.into(),
                            payload,
                        });
                    }
                }
                Ok(None) => {}
                Err(why) => return s.done(Err(why)),
            }
        }

        if snapshot {
            rows.push(HostRecord {
                kind: 5,
                name: String::new(),
                payload: Vec::new(),
            });
        }

        s.output = if rows.is_empty() {
            Vec::new()
        } else {
            data::encode(&rows)
        };
        0
    }
}

#[cfg(target_arch = "wasm32")]
mod page {
    use super::ContractTold;
    use exact_game_plant_life::contract_hud::ContractWindowed;
    use exact_game_plant_life::host;
    use exact_game_web_sound::Sound;

    exact_game_web::export!(ContractWindowed, supplied);
    exact_game_web::export_looks!(exact_game_plant_life::tuning::Tuning);
    exact_game_web_store::export!();

    exact_game_web::calls! {
        shelve(s) -> u32 = host::shelve(s);
        record(s, digest: u64) -> u32 = host::record(s, digest);
        absent(s) -> u32 = host::absent(s);
        arrived(s) -> u32 = u32::from(s.shared().arrived());
        upload(s) -> u32 = host::upload(s);
        pictures_facts(_s) -> u64 = <exact_game_asset::Facts as exact_game_core::Component>::ID;
    }

    exact_game_web::calls! {
        bridge_new(s, publications: bool) -> *mut ContractTold = Box::into_raw(Box::new(ContractTold::new(s, publications)));
        bridge_omit(s, told: &mut ContractTold) -> u32 = told.omit(s);
        bridge_holding(s) -> u32 = exact_game_web::bridge_holding(s);
        bridge_history(s, told: &mut ContractTold) -> u64 = told.history(s);
        bridge_take(s, told: &mut ContractTold) -> u32 = told.take(s);
        messages_attach(s, told: &mut ContractTold) -> u32 = told.attach(s);
    }

    fn take(sound: &mut Sound, s: &mut exact_game_web::Session) -> u32 {
        let reader = sound.reader().clone();
        s.take(&reader, &mut |w, unread| {
            host::with_heard(unread, |unread| sound.take(w, unread))
        })
    }

    exact_game_web_sound::sound_calls! {
        sound_new(s: &mut exact_game_web::Session) -> *mut Sound = match s.world() {
            Some(_) => Box::into_raw(Box::new(Sound::new(&host::sounds(), s.reader()))),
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
