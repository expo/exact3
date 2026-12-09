//! The Linux host (LLP 1231): one session's scene painted in whole pixels, into a frame
//! with no display or onto a Wayland surface, and driven by a keyboard, a pointer or a
//! finger. Its first panel is the Flipper One's, 256 by 144 pixels with a D-pad and no
//! pointer.
//!
//! Linked only by Linux binaries and tests: no other host carries a byte of it (P9).

pub mod answer;
pub mod font;
pub mod frame;
pub mod host;
pub mod keymap;
pub mod keys;
pub mod paint;
#[cfg(unix)]
pub mod panel;
pub mod remote;
#[cfg(target_os = "linux")]
pub mod wayland;

pub use answer::{Answer, Typed};
pub use frame::{Frame, Picture, Rect};
pub use host::{After, Calls, Host, Http, Keyboard, Pictures, Search, TOUCH_SLOP};
pub use keys::{Held, Key, Keys};
pub use paint::Painted;
pub use remote::Direction;

/// The Flipper One panel's size, in pixels.
pub const PANEL: (u32, u32) = (256, 144);
