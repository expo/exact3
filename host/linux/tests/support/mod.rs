//! What the session's tests share: a page booted on a panel with its first frame shown,
//! a key struck with the frame that follows, and a named node's text.
#![allow(dead_code)]
use exact_linux::{After, Host, Key};

pub fn boot(source: &str, size: (u32, u32)) -> Host {
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    let mut host = Host::boot(plan, "/", (), (), size).unwrap();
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
