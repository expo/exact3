use exact_android_tool::{build, preflight, Product, Result};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "use exact-android-tool preflight or exact-android-tool build <hello|reference> <build-directory>";

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [command] if command == "preflight" => {
            preflight()?;
            println!("Android preflight passed");
        }
        [command, product, directory] if command == "build" => {
            let product = match product.to_str() {
                Some("hello") => Product::Hello,
                Some("reference") => Product::Reference,
                _ => return Err(format!("unsupported Android product {product:?}; {USAGE}")),
            };
            let directory = Path::new(directory);
            let sizes = build(product, directory, &[])?;
            println!("{} {sizes:?}", directory.join(product.apk_name()).display());
        }
        _ => return Err(format!("unsupported Android arguments {args:?}; {USAGE}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("exact-android-tool: {error}");
            ExitCode::FAILURE
        }
    }
}
