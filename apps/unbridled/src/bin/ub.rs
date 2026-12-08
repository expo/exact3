//! `ub` short-alias CLI entrypoint for `unbridled`.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    unbridled::cli::run()
}
