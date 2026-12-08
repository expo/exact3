//! `unbridled` CLI entrypoint.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    unbridled::cli::run()
}
