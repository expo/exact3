// Publishing requires Unix origin and signer ledger transactions.
#[cfg(unix)]
include!("publish.rs");

#[cfg(windows)]
fn main() {
    eprintln!(
        "{}",
        exact_toolchain::Refusal::new(
            "toolchain.unsupported-host",
            "Publish toolchain releases on Linux or macOS",
        )
    );
    std::process::exit(3);
}
