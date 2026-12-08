//! Development-only Wasm reload bridge (`LLP 1183.009` O8–O12, O14; `LLP 1229` D4 Slice 3).
//!
//! Compiled out of release `wasm32` builds (`0 B` in shipping web deliveries, `P9`) and listed
//! in `CHECK_ONLY.exports` in `game/web/build.mjs`.

use crate::{Session, WebGame};
use exact_game_core::{data, ForkBudget, Player};
use exact_game_session::{split_with_content, Origin};

const RELOAD_FORK_BUDGET: ForkBudget = ForkBudget {
    ticks: 4,
    bytes: 8 * 1024 * 1024,
};

fn escape_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

type OriginFactory =
    fn(exact_game_core::Identity, Vec<u8>, u64, fn(&mut crate::Renderer)) -> Origin;

impl Session {
    fn parse_adopt_payload(bytes: &[u8]) -> Result<(Vec<u8>, u64, &[u8]), &'static str> {
        if bytes.len() < 12 {
            return Err("adopt payload shorter than 12-byte header");
        }
        let args_len = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
        let save_at = 4usize
            .checked_add(args_len)
            .and_then(|n| n.checked_add(8))
            .ok_or("adopt payload header overflow")?;
        if save_at > bytes.len() {
            return Err("adopt payload truncated");
        }
        let args = bytes[4..4 + args_len].to_vec();
        let seed = u64::from_le_bytes(bytes[4 + args_len..save_at].try_into().unwrap());
        Ok((args, seed, &bytes[save_at..]))
    }

    fn adopt_staged_inner<G: WebGame>(
        &mut self,
        allow_restart: u32,
        make_origin: OriginFactory,
    ) -> u32 {
        self.queued.clear();
        self.pending_stamp = None;
        let (args, seed, blob) = match Self::parse_adopt_payload(&self.bytes) {
            Ok(parts) => parts,
            Err(msg) => {
                self.message = msg.into();
                self.code = "E0198";
                return 1;
            }
        };
        let (bare_save, content) = match split_with_content(blob) {
            Ok(parts) => parts,
            Err(err) => return self.code(Err(err)),
        };
        let done = self
            .session
            .adopt_staged_with(
                || Ok(make_origin(G::identity(), args, seed, G::producers)),
                G::renderer,
                bare_save,
                content.as_ref(),
                allow_restart != 0,
            )
            .and_then(|outcome| {
                self.inspect = G::inspect;
                let tick = self.session.next_tick().map_or(0, |t| t.0);
                let hash = self.session.hash()?;
                let refusal = match outcome.refusal() {
                    Some(why) => escape_json(why),
                    None => "null".into(),
                };
                let json = format!(
                    "{{\"outcome\":\"{}\",\"tick\":{},\"hash\":\"{}\",\"refusal\":{}}}",
                    outcome.as_str(),
                    tick,
                    data::hex16(hash),
                    refusal
                );
                self.output = json.into_bytes();
                Ok(())
            });
        self.code(done)
    }

    /// Adopts a held save under `Policy::Staged` without running `setup` (`Origin::of`).
    pub fn adopt_staged<G: WebGame>(&mut self, allow_restart: u32) -> u32 {
        self.adopt_staged_inner::<G>(allow_restart, Origin::of::<G>)
    }

    /// Adopts a held save under `Policy::Staged` for a game supplying content (`Origin::supplied`).
    pub fn adopt_staged_supplied<G: WebGame>(&mut self, allow_restart: u32) -> u32 {
        self.adopt_staged_inner::<G>(allow_restart, Origin::supplied::<G>)
    }

    /// Runs a 1-tick CoW fork probe on the staged world and writes its JSON receipt to `output`.
    pub fn probe_fork(&mut self) -> u32 {
        let done = self.session.probe_fork(RELOAD_FORK_BUDGET).map(|probe| {
            let json = format!(
                "{{\"paused\":{},\"ticks_run\":{},\"hash\":\"{}\"}}",
                probe.paused,
                probe.ticks_run,
                data::hex16(probe.hash)
            );
            self.output = json.into_bytes();
        });
        self.code(done)
    }

    /// Serializes the lazily retained probe fork save bytes (only when witness hashes differ).
    pub fn forked_save(&mut self) -> u32 {
        let done = self
            .session
            .take_fork_save()
            .map(|bytes| self.output = bytes);
        self.code(done)
    }

    /// Ends staging (`Policy::Staged` -> `Policy::Live`) and delivers held outbox items once.
    pub fn commit_staged(&mut self) -> u32 {
        let done = self.session.commit_staged();
        self.code(done)
    }

    /// Flushes queued timestamped input and writes `[save][content_table][u32_len]` to `output`.
    pub fn save_with_content(&mut self) -> u32 {
        let done = self
            .flush_queued()
            .and_then(|()| self.session.save())
            .map(|save| self.output = self.session.with_content(&save));
        self.code(done)
    }

    /// Reconciles held actions (`player\taction` lines in `bytes`) on the staged world.
    pub fn reconcile_actions(&mut self) -> u32 {
        let text = match std::str::from_utf8(&self.bytes) {
            Ok(s) => s,
            Err(_) => {
                self.message = "reconcile_actions payload must be UTF-8".into();
                self.code = "E0198";
                return 1;
            }
        };
        let mut kept = Vec::new();
        for line in text.lines().filter(|l| !l.is_empty()) {
            if let Some((p, action)) = line.split_once('\t') {
                if let Ok(idx) = p.parse::<u8>() {
                    kept.push((Player(idx), action.to_string()));
                }
            }
        }
        let done = self.session.reconcile_actions(&kept);
        self.code(done)
    }

    /// Writes currently held `(player, action)` pairs as `player\taction\n` lines into `output`.
    pub fn holding_actions(&mut self) -> u32 {
        let done = self.session.holding_actions().map(|held| {
            let mut out = String::new();
            for (player, action) in held {
                out.push_str(&format!("{}\t{}\n", player.0, action));
            }
            self.output = out.into_bytes();
        });
        self.code(done)
    }
}
