//! Writes each in-tree game's Vulkan bundle, `<game>.shaders`, into the
//! directory it is given (LLP 1183.014 N11): the bake the hosted checks
//! register, which `exact-android-tool game` packages as the game's asset.
//! `EXACT_SPIRV_VAL` names the pinned SPIR-V validator. With `--verify`, it
//! reads bundles as the host registers them instead: the game's own key
//! table, then a Vulkan manifest whose framing, order and seals decode.

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "../tests/hosted/bake.rs"]
mod bake;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|flag| flag == "--verify") {
        for path in args[1..].iter().map(std::path::Path::new) {
            if let Err(why) = verify(path) {
                eprintln!("{}: {why}", path.display());
                std::process::exit(1);
            }
            println!("{} verified", path.display());
        }
        return;
    }
    let [directory] = &args[..] else {
        panic!("use bake_shaders <directory> or bake_shaders --verify <bundle>...");
    };
    let directory = std::path::PathBuf::from(directory);
    std::fs::create_dir_all(&directory).expect("create the bundle directory");
    for game in [bake::drift(), bake::greybox()] {
        let path = directory.join(format!("{}.shaders", game.registered.name));
        let bundle = bake::bundle(&game);
        std::fs::write(&path, &bundle).expect("write the game's bundle");
        println!("{} {}", path.display(), bundle.len());
    }
}

/// The bundle `<game>.shaders` decodes as the host reads it, and its key table is the one
/// the game's renderer makes.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn verify(path: &std::path::Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read the bundle failed: {e}"))?;
    let name = path.file_stem().and_then(|stem| stem.to_str());
    let game = [bake::drift(), bake::greybox()]
        .into_iter()
        .find(|game| Some(game.registered.name) == name)
        .ok_or("names no registered game; fix: name the bundle <game>.shaders")?;
    let (keys, manifest) = exact_game_render_core::ShaderKeys::decode(&bytes)?;
    if keys != (game.table)() {
        return Err("its key table is not the game's; fix: rebake it".into());
    }
    if exact_gpu_manifest::decode_vulkan_manifest(manifest)?.is_empty() {
        return Err("its Vulkan manifest has no shader; fix: rebake it".into());
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() {
    panic!("the Vulkan bundles are baked on Linux or macOS");
}
