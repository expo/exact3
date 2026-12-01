//! A hostless game's drive as wasm, with no `unsafe` in the game: the exports
//! `game/scripts/architectures` reads, over a buffer the host is handed and
//! hands back.

use crate::{drive_history, History};
use exact_game_core::Game;

/// What a wasm drive holds between its exports ([`drive_exports!`]): the encoded
/// drive the host writes in, then each pin's tick, world hash and emitted digest.
#[doc(hidden)]
pub struct DriveBuffer {
    pub input: Vec<u8>,
    pub pins: Vec<u64>,
    pub refusal: Vec<u8>,
    held: bool,
    history: Option<History>,
}

/// Why a run names no history.
const UNNAMED: &str = "the history is none of 0 (uninterrupted), 1 (loaded) and 2 (restarted); \
                       name one of them before the run";

/// Why a buffer holds no input.
const UNALLOCATED: &str = "the drive's length cannot be allocated in this instance; \
                           write a drive that fits in its memory";

impl DriveBuffer {
    /// A buffer for a drive of `len` bytes, the host's until it releases it.
    /// When `len` bytes cannot be allocated it holds no input, and its run is
    /// refused with the reason.
    pub fn new(len: u32) -> Box<DriveBuffer> {
        let mut input = Vec::new();
        let held = usize::try_from(len).is_ok_and(|len| input.try_reserve_exact(len).is_ok());
        let refusal = match held {
            true => {
                input.resize(len as usize, 0);
                Vec::new()
            }
            false => UNALLOCATED.as_bytes().to_vec(),
        };
        Box::new(DriveBuffer {
            input,
            pins: Vec::new(),
            refusal,
            held,
            history: Some(History::Uninterrupted),
        })
    }

    /// Names the history the next run is: its place in [`History::ALL`]. A number
    /// that names none refuses the run with the three it could be.
    pub fn history(&mut self, number: u32) {
        self.history = History::ALL.get(number as usize).copied();
    }

    /// Where the host writes the drive's bytes, or null when they could not be
    /// allocated: the host writes nothing then, and the run is refused.
    pub fn input(&mut self) -> *mut u8 {
        match self.held {
            true => self.input.as_mut_ptr(),
            false => std::ptr::null_mut(),
        }
    }

    /// Runs the drive written in: the number of pins, or `u32::MAX` with the
    /// refusal's text when the drive is refused.
    pub fn run<G: Game>(&mut self) -> u32 {
        if !self.held {
            return u32::MAX;
        }
        let Some(history) = self.history else {
            self.refusal = UNNAMED.as_bytes().to_vec();
            return u32::MAX;
        };
        match drive_history::<G>(&self.input, history) {
            Ok(hashes) => {
                let pin = |h: &crate::DriveHash| [h.tick.0, h.world, h.emitted];
                self.pins = hashes.iter().flat_map(pin).collect();
                hashes.len() as u32
            }
            Err(refusal) => {
                self.refusal = refusal.into_bytes();
                u32::MAX
            }
        }
    }
}

/// Exports a game's portable drive for `game/scripts/architectures`: put
/// `exact_game_scenario::drive_exports!(Game);` in the game's `src/lib.rs` under
/// `#[cfg(all(target_arch = "wasm32", exact_architecture))]`. The host makes a
/// buffer for the drive's bytes, writes them at its input unless that is null,
/// names the history where it is not the uninterrupted one, runs it, reads the
/// pins (three words each) or the refusal, and releases the buffer.
#[macro_export]
macro_rules! drive_exports {
    ($game:ty) => {
        #[no_mangle]
        pub extern "C" fn exact_scenario_drive_buffer(len: u32) -> Box<$crate::DriveBuffer> {
            $crate::DriveBuffer::new(len)
        }
        #[no_mangle]
        pub extern "C" fn exact_scenario_drive_release(b: Box<$crate::DriveBuffer>) {
            drop(b);
        }
        #[no_mangle]
        pub extern "C" fn exact_scenario_drive_input(b: &mut $crate::DriveBuffer) -> *mut u8 {
            b.input()
        }
        #[no_mangle]
        pub extern "C" fn exact_scenario_drive_history(b: &mut $crate::DriveBuffer, history: u32) {
            b.history(history)
        }
        #[no_mangle]
        pub extern "C" fn exact_scenario_drive_run(b: &mut $crate::DriveBuffer) -> u32 {
            b.run::<$game>()
        }
        #[no_mangle]
        pub extern "C" fn exact_scenario_drive_pins(b: &mut $crate::DriveBuffer) -> *const u64 {
            b.pins.as_ptr()
        }
        #[no_mangle]
        pub extern "C" fn exact_scenario_drive_refusal(b: &mut $crate::DriveBuffer) -> *const u8 {
            b.refusal.as_ptr()
        }
        #[no_mangle]
        pub extern "C" fn exact_scenario_drive_refusal_len(b: &mut $crate::DriveBuffer) -> u32 {
            b.refusal.len() as u32
        }
    };
}
