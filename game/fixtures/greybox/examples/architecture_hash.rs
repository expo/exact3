//! Writes the walk's portable drive, or runs one and prints each pin's tick,
//! world hash and emitted digest: the native leg of `game/scripts/architectures`.
#![forbid(unsafe_code)]

fn main() {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.len() != 2 || arguments[0] != "write" && arguments[0] != "run" {
        eprintln!("usage: architecture_hash <write|run> <drive-file>");
        std::process::exit(2);
    }
    if arguments[0] == "write" {
        let drive = exact_game_greybox::drive::architecture_drive();
        std::fs::write(&arguments[1], drive).expect("write the encoded drive");
        return;
    }
    let bytes = std::fs::read(&arguments[1]).expect("read the encoded drive");
    let hashes = exact_game_scenario::drive::<exact_game_greybox::Greybox>(&bytes)
        .expect("run the encoded drive");
    for hash in hashes {
        println!(
            "{} {:#018x} {:#018x}",
            hash.tick.0, hash.world, hash.emitted
        );
    }
}
