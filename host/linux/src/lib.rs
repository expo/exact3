//! The Linux host (LLP 1231): one session's scene painted in whole pixels, into a frame
//! with no display or onto a Wayland surface, and driven by a keyboard, a keypad, a
//! pointer or a finger. What one device's system gives its apps (a keypad's table, an
//! on-screen keyboard, the background) the app gives the host.
//!
//! Linked only by Linux binaries and tests: no other host carries a byte of it (P9).

pub mod answer;
pub mod font;
pub mod frame;
pub mod host;
pub mod keymap;
pub mod keys;
pub mod paint;
pub mod remote;
#[cfg(target_os = "linux")]
pub mod wayland;

pub use answer::{Answer, Typed};
pub use frame::{Frame, Picture, Rect};
pub use host::{After, Calls, Host, Http, Keyboard, Leave, Pictures, Search, TOUCH_SLOP};
pub use keys::{Held, Key, Keys};
pub use paint::Painted;
pub use remote::Direction;
