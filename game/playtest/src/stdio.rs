//! Reusable stdio JSONL runner, canonical `exact-game-replay` capsule export/replay,
//! `LLP 1183.009` / `LLP 1183.008.000` held-save verification, and geometry-backed
//! `exact-game-id-pass` pixel picking (`LLP 1226.003 D1`).

use crate::json::handle_json_line;
use crate::session::PlaytestSession;
use crate::types::{PlaytestAdapter, PlaytestError, MAX_JSON_LINE_BYTES};
use exact_game_core::{
    first_difference, Game, InputEvent, InputKind, Owner, Player, Section, Sim, ViewId,
};
use exact_game_id_pass::rasterize_geometry_id;
use exact_game_replay::{Capsule, Recorder, Replay};
use std::io::{self, BufRead, Write};

/// `LLP 1183.009` reload classification for a held save opened by a candidate build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadOutcome {
    /// Same identity and schema; candidate adopted the held save verbatim.
    Continued,
    /// Candidate migrated the held save cleanly via a declared migration path.
    Restored,
    /// Held save was incompatible; candidate cleanly restarted from session start.
    Restarted,
}

impl ReloadOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Continued => "continued",
            Self::Restored => "restored",
            Self::Restarted => "restarted",
        }
    }
}

/// Outcome of same-identity deterministic replay of a canonical `exact_game_replay::Capsule`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapsuleReplayReport {
    pub matched: bool,
    pub end_tick: u64,
    pub final_hash: u64,
    pub first_divergence_tick: Option<u64>,
    pub detail: Option<String>,
}

/// Outcome of `LLP 1183.009` held-save verification + `LLP 1183.008.000` post-`Section::Identity` diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldSaveReport {
    pub outcome: ReloadOutcome,
    pub refusal: Option<String>,
    pub end_tick: u64,
    pub world_hash: u64,
    pub candidate_save: Vec<u8>,
    pub identity_changed: bool,
    pub world_hash_matched: Option<bool>,
    pub first_difference: Option<String>,
}

/// Outcome of a geometry-backed `exact-game-id-pass` pixel pick (`LLP 1226.000 D2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PixelPickReport {
    pub x: u32,
    pub y: u32,
    pub id: Option<u32>,
    pub owner: Option<Owner>,
    pub producer: Option<String>,
    pub opaque: Option<bool>,
}

/// Runs a persistent bounded JSONL playtest loop reading newline-delimited commands from
/// `reader` and writing one JSONL response line per command to `writer` until clean EOF.
pub fn run_stdio_jsonl<G, A, R, W>(
    session: &mut PlaytestSession<G, A>,
    mut reader: R,
    mut writer: W,
) -> io::Result<()>
where
    G: Game,
    A: PlaytestAdapter<G>,
    R: BufRead,
    W: Write,
{
    let mut raw = Vec::new();
    loop {
        raw.clear();
        let n = read_bounded_line(&mut reader, &mut raw, MAX_JSON_LINE_BYTES + 1)?;
        if n == 0 {
            return Ok(());
        }
        while matches!(raw.last(), Some(b'\n' | b'\r')) {
            raw.pop();
        }
        if raw.is_empty() {
            continue;
        }
        let line = match std::str::from_utf8(&raw) {
            Ok(s) => s,
            Err(_) => {
                writeln!(
                    writer,
                    "{{\"ok\":false,\"refused\":\"invalid_json\",\"phase\":\"validate\",\"may_have_applied\":false,\"message\":\"request line is not valid UTF-8\"}}"
                )?;
                writer.flush()?;
                continue;
            }
        };
        let reply = handle_json_line(session, line);
        writeln!(writer, "{reply}")?;
        writer.flush()?;
    }
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    cap: usize,
) -> io::Result<usize> {
    let mut total = 0usize;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            let keep = take.min(cap.saturating_sub(out.len()));
            out.extend_from_slice(&buf[..keep]);
            reader.consume(take);
            total += take;
            return Ok(total);
        }
        let len = buf.len();
        let keep = len.min(cap.saturating_sub(out.len()));
        out.extend_from_slice(&buf[..keep]);
        reader.consume(len);
        total += len;
        // Drain rest of oversized line without allocating unbounded memory; handle_json_line will refuse > MAX_JSON_LINE_BYTES.
        if out.len() >= cap {
            loop {
                let rest = reader.fill_buf()?;
                if rest.is_empty() {
                    return Ok(total);
                }
                if let Some(pos) = rest.iter().position(|&b| b == b'\n') {
                    let take = pos + 1;
                    reader.consume(take);
                    total += take;
                    return Ok(total);
                }
                let rlen = rest.len();
                reader.consume(rlen);
                total += rlen;
            }
        }
    }
}

impl<G: Game, A: PlaytestAdapter<G>> PlaytestSession<G, A> {
    /// Exports the current session's recorded history (initial save + ordered inputs +
    /// periodic state hashes) as canonical `exact_game_replay::Capsule` bytes (`LLP 1226.003 D1`).
    pub fn export_capsule_bytes(&self) -> Result<Vec<u8>, PlaytestError> {
        let mut sim = Sim::load::<G>(&self.initial_save)
            .map_err(|e| PlaytestError::InitFailed(format!("export_capsule reload failed: {e}")))?;
        let mut recorder = Recorder::start(&sim, 1).map_err(|e| {
            PlaytestError::InitFailed(format!("recorder start failed: {:?}", e.refusal()))
        })?;
        let target_tick = self.sim.tick().0;
        let mut next_input = 0usize;
        for step in 0..target_tick {
            while next_input < self.input_log.len() && self.input_log[next_input].enqueue.0 <= step
            {
                let mut ev = self.input_log[next_input].event.clone();
                if ev.at.0 < sim.tick().0 {
                    ev.at = sim.tick();
                }
                let _ = sim.input(ev);
                next_input += 1;
            }
            sim.step(1);
            recorder.observe(&sim).map_err(|e| {
                PlaytestError::InitFailed(format!("recorder observe failed: {:?}", e.refusal()))
            })?;
        }
        let capsule = recorder.finish().map_err(|e| {
            PlaytestError::InitFailed(format!("recorder finish failed: {:?}", e.refusal()))
        })?;
        Ok(capsule.encode())
    }

    /// Replays a canonical `exact_game_replay::Capsule` under this build's identity.
    /// Refuses mismatched identities cleanly (`LLP 1183.009`, `LLP 1226.003 D1`).
    pub fn replay_capsule_bytes(&self, bytes: &[u8]) -> Result<CapsuleReplayReport, PlaytestError> {
        let capsule = Capsule::decode(bytes).map_err(|e| {
            PlaytestError::InputRefused(format!("invalid capsule: {:?}", e.refusal()))
        })?;
        if capsule.header().identity != self.identity {
            return Err(PlaytestError::InputRefused(format!(
                "capsule identity {:?} does not match build identity {:?}; use verify_held_save for cross-build reload",
                capsule.header().identity,
                self.identity
            )));
        }
        let end_tick = capsule.end_tick();
        let mut replay = Replay::open::<G>(&capsule, self.identity).map_err(|e| {
            PlaytestError::InputRefused(format!("replay open refused: {:?}", e.refusal()))
        })?;
        match replay.step_to(end_tick) {
            Ok(()) => {
                let final_hash = replay.sim().hash();
                Ok(CapsuleReplayReport {
                    matched: true,
                    end_tick: end_tick.0,
                    final_hash,
                    first_divergence_tick: None,
                    detail: None,
                })
            }
            Err(err) => {
                let at = replay.sim().tick().0;
                Ok(CapsuleReplayReport {
                    matched: false,
                    end_tick: at,
                    final_hash: replay.sim().hash(),
                    first_divergence_tick: Some(at),
                    detail: Some(format!("{:?}", err.refusal())),
                })
            }
        }
    }

    /// Loads a held save into an isolated fork of this candidate build, classifies it per
    /// `LLP 1183.009` (`continued` | `restored` | `restarted`), runs `step_ticks` (and optional
    /// pressed action inputs), and inspects post-`Section::Identity` world parity when
    /// `baseline_save` is supplied (`LLP 1183.008.000`, `LLP 1226.003 D1`).
    pub fn verify_held_save(
        &self,
        held_save: &[u8],
        step_ticks: u64,
        actions: &[String],
        baseline_save: Option<&[u8]>,
    ) -> Result<HeldSaveReport, PlaytestError> {
        if step_ticks > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: step_ticks,
                limit: self.max_step_budget,
            });
        }
        let held_identity = Sim::inspect(held_save).ok().map(|info| info.identity);
        let identity_changed = held_identity.is_some_and(|id| id != self.identity);

        let (mut sim, outcome, refusal) = match Sim::load_reported::<G>(held_save) {
            Ok((sim, report)) => {
                let migrated =
                    report.records.iter().any(|r| {
                        r.migrated > 0 || r.changed > 0 || r.defaulted > 0 || r.removed > 0
                    }) || report
                        .fields
                        .iter()
                        .any(|f| f.changed > 0 || f.defaulted > 0 || f.removed > 0);
                if identity_changed
                    && held_identity
                        .is_some_and(|saved| !self.sim.accepts_identity(saved, self.identity))
                {
                    let fresh = Sim::load::<G>(&self.initial_save).map_err(|e| {
                        PlaytestError::InitFailed(format!("candidate restart failed: {e}"))
                    })?;
                    let why = format!(
                        "held save identity {:?} does not match candidate {:?} and no migration upgraded it",
                        held_identity, self.identity
                    );
                    (fresh, ReloadOutcome::Restarted, Some(why))
                } else if !identity_changed && !migrated {
                    (sim, ReloadOutcome::Continued, None)
                } else {
                    (sim, ReloadOutcome::Restored, None)
                }
            }
            Err(load_err) => {
                let fresh = Sim::load::<G>(&self.initial_save).map_err(|e| {
                    PlaytestError::InitFailed(format!("candidate restart failed: {e}"))
                })?;
                (fresh, ReloadOutcome::Restarted, Some(load_err.to_string()))
            }
        };

        for action in actions {
            let at = sim.tick();
            let _ = sim.input(InputEvent {
                at,
                player: Player(0),
                kind: InputKind::Pressed(action.clone()),
            });
        }
        if step_ticks > 0 {
            sim.step(step_ticks);
        }
        let candidate_save = sim.save();
        let world_hash = sim.hash();

        let (world_hash_matched, first_diff_str) = if let Some(base_bytes) = baseline_save {
            let base_hash = Sim::load::<G>(base_bytes).ok().map(|s| s.hash());
            let hash_matched = base_hash.map(|h| h == world_hash);
            let diff_desc = match first_difference(base_bytes, &candidate_save) {
                Ok(None) => None,
                Ok(Some(diff)) if diff.section == Section::Identity => {
                    // Past Section::Identity comparison via canonical world_hash (`LLP 1183.008.000`).
                    if hash_matched == Some(true) {
                        None
                    } else {
                        Some("world state diverged past Section::Identity".to_string())
                    }
                }
                Ok(Some(diff)) => Some(diff.describe(&G::registration())),
                Err(e) => Some(format!("diff load error: {e}")),
            };
            (hash_matched, diff_desc)
        } else {
            (None, None)
        };

        Ok(HeldSaveReport {
            outcome,
            refusal,
            end_tick: sim.tick().0,
            world_hash,
            candidate_save,
            identity_changed,
            world_hash_matched,
            first_difference: first_diff_str,
        })
    }

    /// Runs geometry-backed `exact-game-id-pass` picking at `(x, y)` using the adapter's
    /// [`PlaytestAdapter::build_id_scene`] (`LLP 1226.000 D2`, `LLP 1226.003 D1`).
    pub fn pick_pixel(
        &self,
        x: u32,
        y: u32,
        view: ViewId,
    ) -> Result<PixelPickReport, PlaytestError> {
        let Some((scene, table)) = self.adapter.build_id_scene(&self.sim.world(), view) else {
            return Err(PlaytestError::NoLookProvider);
        };
        let buffer = rasterize_geometry_id(&scene)
            .map_err(|e| PlaytestError::InitFailed(format!("geometry id-pass failed: {e:?}")))?;
        let [w, h] = buffer.dimensions();
        if x >= w || y >= h {
            return Err(PlaytestError::InputRefused(format!(
                "pixel ({x}, {y}) outside id buffer {w}x{h}"
            )));
        }
        let hit = buffer
            .pick(x, y, &table)
            .map_err(|e| PlaytestError::InitFailed(format!("pick failed: {e:?}")))?;
        Ok(match hit {
            Some(hit) => PixelPickReport {
                x,
                y,
                id: Some(hit.id),
                owner: Some(hit.owner),
                producer: Some(hit.producer.to_string()),
                opaque: table.get(hit.id).map(|r| r.opaque),
            },
            None => PixelPickReport {
                x,
                y,
                id: None,
                owner: None,
                producer: None,
                opaque: None,
            },
        })
    }

    /// Exports the current simulation's raw core save bytes (for `verify_held_save` fixtures).
    pub fn save_bytes(&self) -> Vec<u8> {
        self.sim.save()
    }
}

/// Standard RFC 4648 base64 encoder (zero extra dependencies).
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Standard RFC 4648 base64 decoder refusing invalid characters or lengths.
pub fn base64_decode(input: &str) -> Result<Vec<u8>, PlaytestError> {
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !bytes.len().is_multiple_of(4) {
        return Err(PlaytestError::InputRefused("invalid base64 length".into()));
    }
    let val = |c: u8| -> Result<u8, PlaytestError> {
        match c {
            b'A'..=b'Z' => Ok(c - b'A'),
            b'a'..=b'z' => Ok(c - b'a' + 26),
            b'0'..=b'9' => Ok(c - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(PlaytestError::InputRefused(
                "invalid base64 character".into(),
            )),
        }
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.chunks_exact(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        } else if chunk[3] != b'=' {
            return Err(PlaytestError::InputRefused("invalid base64 padding".into()));
        }
    }
    Ok(out)
}
