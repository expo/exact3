//! Prints the digest of the fixed script, computed here.

#[path = "../tests/common/script.rs"]
mod script;

fn main() {
    println!("{:#018x}", script::digest(&[]));
}
