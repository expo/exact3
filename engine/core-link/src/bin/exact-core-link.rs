use std::{env, fs, process};

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() == 3 && args[1] == "--has-images" {
        let bytes = fs::read(&args[2]).unwrap_or_else(|e| {
            eprintln!("read {}: {e}", args[2]);
            process::exit(1);
        });
        let plan = exact_plan::Plan::decode(&bytes).unwrap_or_else(|e| {
            eprintln!("decode {}: {e}", args[2]);
            process::exit(1);
        });
        println!("{}", u8::from(exact_core_link::plan_uses_images(&plan)));
        return;
    }
    if args.len() == 3 && args[1] == "--tier2-text" {
        let bytes = fs::read(&args[2]).unwrap_or_else(|e| {
            eprintln!("read {}: {e}", args[2]);
            process::exit(1);
        });
        let plan = exact_plan::Plan::decode(&bytes).unwrap_or_else(|e| {
            eprintln!("decode {}: {e}", args[2]);
            process::exit(1);
        });
        let promotions = exact_core_link::plan_tier2_text_promotions(&plan);
        if !promotions.is_empty() {
            eprintln!(
                "exact-core-link: {}",
                exact_core_link::format_tier2_promotion_diagnostic(&promotions)
            );
            println!("1");
        } else {
            println!("0");
        }
        return;
    }
    if args.len() < 3 {
        eprintln!("usage: exact-core-link <app.plan> <core-links.rs> [--images] | --has-images <app.plan> | --tier2-text <app.plan>");
        process::exit(2);
    }
    let bytes = fs::read(&args[1]).unwrap_or_else(|e| {
        eprintln!("read {}: {e}", args[1]);
        process::exit(1);
    });
    let plan = exact_plan::Plan::decode(&bytes).unwrap_or_else(|e| {
        eprintln!("decode {}: {e}", args[1]);
        process::exit(1);
    });
    let images = args.iter().skip(3).any(|a| a == "--images");
    let emitted = if images {
        exact_core_link::emit_images(&plan)
    } else {
        exact_core_link::emit(&plan)
    };
    match emitted {
        Ok(source) => {
            fs::write(&args[2], source).unwrap_or_else(|e| {
                eprintln!("write {}: {e}", args[2]);
                process::exit(1);
            });
        }
        Err(refusal) => {
            eprintln!("core link refused: {refusal}");
            process::exit(1);
        }
    }
}
