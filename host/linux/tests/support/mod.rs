//! What the session's tests share: a page booted on a keypad's display with its first
//! frame shown, a key struck with the frame that follows, and a named node's text.
#![allow(dead_code)]
use exact_linux::{After, Direction, Host, Key, Keys};

/// A handheld's display, in pixels.
pub const SMALL: (u32, u32) = (256, 144);

/// A keypad as a handheld has: a D-pad, Back, Escape, and four keys under labels on the
/// display, each named by the letter it sends. The codes are `linux/input-event-codes.h`'s.
pub const KEYPAD: &[(u32, Key)] = &[
    (103, Key::Arrow(Direction::Up)),
    (108, Key::Arrow(Direction::Down)),
    (105, Key::Arrow(Direction::Left)),
    (106, Key::Arrow(Direction::Right)),
    (28, Key::Ok),
    (14, Key::Back),
    (1, Key::Named("Escape")),
    (45, Key::Named("x")),
    (46, Key::Named("c")),
    (47, Key::Named("v")),
    (48, Key::Named("b")),
];

pub fn boot(source: &str, size: (u32, u32)) -> Host {
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    let mut host = Host::boot(plan, "/", (), (), size).unwrap();
    host.keys_are(Keys::Keypad(KEYPAD));
    host.frame().unwrap();
    host
}

pub fn key(host: &mut Host, key: Key) -> After {
    let after = host.key(key).unwrap();
    host.frame().unwrap();
    after
}

pub fn text(host: &Host, name: &str) -> String {
    host.text(name).unwrap_or_default()
}
