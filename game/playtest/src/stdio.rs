//! Reusable stdio JSONL runner, canonical `exact-game-replay` capsule export/replay,
//! `LLP 1183.009` / `LLP 1183.008.000` held-save verification, and geometry-backed
//! `exact-game-id-pass` pixel picking (`LLP 1226.003 D1`).

use crate::json::handle_json_line;
use crate::session::PlaytestSession;
use crate::types::{PlaytestAdapter, PlaytestError, MAX_JSON_LINE_BYTES};
use exact_game_core::{
    first_difference, AdoptOutcome, Game, InputEvent, InputKind, Owner, Player, Section, Sim, Tick,
    ViewId,
};
use exact_game_id_pass::rasterize_geometry_id;
use exact_game_replay::{first_divergence, Capsule, Frame, Recorder, Replay};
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
    /// Boundary of the replay state whose hash follows.
    pub end_tick: u64,
    pub final_hash: u64,
    /// Final hash of the reference run when comparing two recordings.
    pub baseline_hash: Option<u64>,
    /// First differing tick, or the start tick for a starting-save difference.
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

// Leave room for names and JSON escaping in the 4 KiB report (LLP 1183.001 A18).
// Keep the changed text visible even when the values share a long prefix.
fn narrow_values(a: &mut String, b: &mut String) {
    const SIDE: usize = 768;
    if a.len().max(b.len()) <= SIDE {
        return;
    }
    let common = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    for value in [a, b] {
        let start = value.floor_char_boundary(common.saturating_sub(64));
        if start > 0 {
            value.replace_range(..start, "…");
        }
        if value.len() > SIDE {
            value.truncate(value.floor_char_boundary(SIDE));
            value.push('…');
        }
    }
}

fn input_difference(a: &[Frame], b: &[Frame]) -> String {
    fn events(frames: &[Frame], ordinal: u64) -> &[InputEvent] {
        frames
            .first()
            .filter(|f| f.ordinal() == ordinal)
            .map_or(&[], Frame::events)
    }
    let Some(ordinal) = a.iter().chain(b).map(Frame::ordinal).min() else {
        return "Recorded prefixes differ".into();
    };
    let (a, b) = (events(a, ordinal), events(b, ordinal));
    // Compare canonical events, including the sign of zero in an axis.
    let index = a
        .iter()
        .zip(b)
        .take_while(|(x, y)| exact_game_data::encode(*x) == exact_game_data::encode(*y))
        .count();
    let describe = |events: &[InputEvent]| match events.get(index) {
        Some(e) => format!("player {} at tick {} {:?}", e.player.0, e.at.0, e.kind),
        None => "absent".into(),
    };
    let (mut left, mut right) = (describe(a), describe(b));
    narrow_values(&mut left, &mut right);
    format!("Input frame {ordinal}, event {index}. Baseline {left} against candidate {right}")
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
        self.run_capsule(&self.decode_capsule(bytes)?)
    }

    /// Replay each recording within the session step budget and compare the
    /// first differing saves or input frames in baseline, candidate order.
    /// Equal recorded chains alone cannot establish that either run reproduces.
    pub fn compare_capsule_bytes(
        &self,
        baseline: &[u8],
        candidate: &[u8],
    ) -> Result<CapsuleReplayReport, PlaytestError> {
        let verify = |bytes: &[u8], side: &str| {
            let capsule = self.decode_capsule(bytes)?;
            let ticks = capsule.end_tick().0 - capsule.header().start_tick.0;
            if ticks > self.max_step_budget {
                return Err(PlaytestError::BudgetExceeded {
                    requested: ticks,
                    limit: self.max_step_budget,
                });
            }
            let report = self.run_capsule(&capsule)?;
            if let Some(detail) = report.detail {
                return Err(PlaytestError::InputRefused(format!(
                    "{side} failed replay: {detail}"
                )));
            }
            Ok((capsule, report))
        };
        let (baseline, reference) = verify(baseline, "baseline")?;
        let (candidate, mut report) = verify(candidate, "candidate")?;
        report.baseline_hash = Some(reference.final_hash);
        if let Some(diff) = first_divergence::<G>(&baseline, &candidate, self.identity)
            .map_err(|e| PlaytestError::InputRefused(format!("{} {e}", e.code())))?
        {
            report.matched = false;
            report.first_divergence_tick = Some(diff.tick.0);
            report.detail = Some(match (diff.difference, diff.frames) {
                (Some(mut state), _) => {
                    narrow_values(&mut state.a, &mut state.b);
                    state.describe(&G::registration())
                }
                (_, Some((a, b))) => input_difference(&a, &b),
                _ => "Recorded prefixes differ".into(),
            });
        }
        Ok(report)
    }

    fn decode_capsule(&self, bytes: &[u8]) -> Result<Capsule, PlaytestError> {
        let capsule = Capsule::decode(bytes).map_err(|e| {
            PlaytestError::InputRefused(format!("invalid capsule: {} {e}", e.code()))
        })?;
        if capsule.header().identity != self.identity {
            return Err(PlaytestError::InputRefused(format!(
                "capsule identity {:?} does not match build identity {:?}; use verify_held_save for cross-build reload",
                capsule.header().identity,
                self.identity
            )));
        }
        if capsule.crashed() {
            return Err(PlaytestError::InputRefused(
                "recording ends in a panic. Use Replay::step_pending to replay the unfinished tick"
                    .into(),
            ));
        }
        Ok(capsule)
    }

    fn run_capsule(&self, capsule: &Capsule) -> Result<CapsuleReplayReport, PlaytestError> {
        let mut replay = Replay::open::<G>(capsule, self.identity)
            .map_err(|e| PlaytestError::InputRefused(format!("{} {e}", e.code())))?;
        // A hash refusal leaves the next boundary installed. A panic restores an
        // earlier checkpoint. In both cases the attempted tick identifies the fault.
        let mut failure = None;
        for tick in capsule.header().start_tick.0..capsule.end_tick().0 {
            if let Err(err) = replay.step_to(Tick(tick + 1)) {
                let mut detail = format!("{} {err}", err.code());
                let expected = capsule
                    .records()
                    .iter()
                    .find(|r| r.tick.0 == tick)
                    .filter(|_| replay.sim().tick() == Tick(tick + 1))
                    .and_then(|r| r.hash.zip(r.emitted));
                if let Some((hash, emitted)) = expected {
                    detail.push_str(&format!(
                        ". Recorded hash {hash:#018x}, emitted {emitted:#018x}. Replay emitted {:#018x}",
                        replay.sim().emitted_digest()
                    ));
                }
                failure = Some((tick, detail));
                break;
            }
        }
        let (first_divergence_tick, detail) = failure.unzip();
        Ok(CapsuleReplayReport {
            matched: first_divergence_tick.is_none(),
            end_tick: replay.sim().tick().0,
            final_hash: replay.sim().hash(),
            baseline_hash: None,
            first_divergence_tick,
            detail,
        })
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
        let (mut sim, outcome, refusal, identity_changed) =
            match Sim::adopt_save::<G>(held_save, self.identity, None) {
                Ok((sim, AdoptOutcome::Continued)) => (sim, ReloadOutcome::Continued, None, false),
                Ok((sim, AdoptOutcome::Restored(_))) => {
                    let changed = Sim::identity_of(held_save)
                        .ok()
                        .is_some_and(|id| id != self.identity);
                    (sim, ReloadOutcome::Restored, None, changed)
                }
                Ok((sim, AdoptOutcome::Restarted(why))) => {
                    let changed = Sim::identity_of(held_save)
                        .ok()
                        .is_some_and(|id| id != self.identity);
                    (sim, ReloadOutcome::Restarted, Some(why), changed)
                }
                Err(adopt_err) => {
                    let fresh = Sim::load::<G>(&self.initial_save).map_err(|e| {
                        PlaytestError::InitFailed(format!("candidate restart failed: {e}"))
                    })?;
                    (
                        fresh,
                        ReloadOutcome::Restarted,
                        Some(adopt_err.reason),
                        adopt_err.identity_changed,
                    )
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
        if step_ticks > 0 && !sim.is_paused() {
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
