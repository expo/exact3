//! Versioned save envelope for `HostedWorld` (LLP 1187.000 A14).
//!
//! Format `EW01`:
//! - `[0..4]` magic `"EW01"`
//! - `[4..12]` `stopped_wall_ns: u64` (LE)
//! - `[12..20]` `resumed_away_ns: u64` (LE)
//! - `[20]` `focused: u8` (0 or 1)
//! - `[21]` `origin: u8` (`0=Device, 1=Wake, 2=Tool, 3=App`)
//! - `[22..26]` `save_len: u32` (LE)
//! - `[26..26 + save_len]` `Session::save()` bytes
//! - `[26 + save_len..]` `InputQueue::snapshot()` bytes

use exact_game_host::{InputQueue, Origin, Refusal, WallTime};
use exact_game_session::DeviceEvent;

const MAGIC: &[u8; 4] = b"EW01";

pub(crate) struct Decoded {
    pub(crate) away_ns: u64,
    pub(crate) focused: bool,
    pub(crate) origin: Origin,
    pub(crate) save_bytes: Vec<u8>,
    pub(crate) queue: InputQueue<DeviceEvent>,
}

pub(crate) fn encode(
    stopped: WallTime,
    resumed_away: u64,
    focused: bool,
    origin: Origin,
    save_bytes: &[u8],
    queue_snapshot: &[u8],
) -> Result<Vec<u8>, Refusal> {
    let save_len = u32::try_from(save_bytes.len())
        .map_err(|_| Refusal("world save exceeds envelope length bound".into()))?;
    let mut out = Vec::with_capacity(26 + save_bytes.len() + queue_snapshot.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&stopped.0.to_le_bytes());
    out.extend_from_slice(&resumed_away.to_le_bytes());
    out.push(u8::from(focused));
    out.push(match origin {
        Origin::Device => 0,
        Origin::Wake => 1,
        Origin::Tool => 2,
        Origin::App => 3,
    });
    out.extend_from_slice(&save_len.to_le_bytes());
    out.extend_from_slice(save_bytes);
    out.extend_from_slice(queue_snapshot);
    Ok(out)
}

pub(crate) fn decode(bytes: &[u8], now: WallTime) -> Result<Decoded, Refusal> {
    let bad = || Refusal("keep the unreadable hosted world envelope aside; start fresh".into());
    let (magic, rest) = bytes.split_first_chunk::<4>().ok_or_else(bad)?;
    if magic != MAGIC {
        return Err(bad());
    }
    let (stopped_b, rest) = rest.split_first_chunk::<8>().ok_or_else(bad)?;
    let (owed_b, rest) = rest.split_first_chunk::<8>().ok_or_else(bad)?;
    let (&[focused_b, origin_b], rest) = rest.split_first_chunk::<2>().ok_or_else(bad)?;
    if focused_b > 1 || origin_b > 3 {
        return Err(bad());
    }
    let (save_len_b, rest) = rest.split_first_chunk::<4>().ok_or_else(bad)?;
    let save_len = u32::from_le_bytes(*save_len_b) as usize;
    let (save_slice, queue_slice) = rest.split_at_checked(save_len).ok_or_else(bad)?;
    let queue = InputQueue::restore(queue_slice).map_err(|_| bad())?;
    let stopped = u64::from_le_bytes(*stopped_b);
    let owed = u64::from_le_bytes(*owed_b);
    let away_ns = owed.saturating_add(now.0.saturating_sub(stopped));
    let origin = match origin_b {
        0 => Origin::Device,
        1 => Origin::Wake,
        2 => Origin::Tool,
        _ => Origin::App,
    };
    Ok(Decoded {
        away_ns,
        focused: focused_b != 0,
        origin,
        save_bytes: save_slice.to_vec(),
        queue,
    })
}
