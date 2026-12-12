use std::{env, fs, process};

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() == 3
        && matches!(
            args[1].as_str(),
            "--has-images"
                | "--has-tier2"
                | "--has-clock"
                | "--has-video"
                | "--has-fonts"
                | "--has-font-typography"
                | "--has-color-scheme"
                | "--has-dialogs"
                | "--has-native-views"
        )
    {
        let bytes = fs::read(&args[2]).unwrap_or_else(|e| {
            eprintln!("read {}: {e}", args[2]);
            process::exit(1);
        });
        let plan = exact_plan::Plan::decode(&bytes).unwrap_or_else(|e| {
            eprintln!("decode {}: {e}", args[2]);
            process::exit(1);
        });
        let flag = match args[1].as_str() {
            "--has-images" => exact_core_link::plan_uses_images(&plan),
            "--has-clock" => !exact_core_plan::never_wakes(&plan),
            "--has-video" => exact_core_link::plan_uses_video(&plan),
            "--has-fonts" => exact_core_link::plan_uses_custom_fonts(&plan),
            "--has-font-typography" => exact_core_link::plan_uses_android_typography(&plan),
            "--has-color-scheme" => exact_core_link::plan_uses_color_scheme(&plan),
            "--has-dialogs" => exact_core_link::plan_uses_dialogs(&plan),
            "--has-native-views" => {
                if exact_core_link::plan_has_native_view_in_dialog(&plan) {
                    eprintln!("refused: Kind::NativeView inside a <dialog>/popover is not supported on Android; move the native view outside the dialog");
                    process::exit(1);
                }
                exact_core_link::plan_uses_native_views(&plan)
            }
            _ => exact_core_link::plan_needs_tier2_text(&plan),
        };
        println!("{}", u8::from(flag));
        return;
    }
    if args.len() == 4 && args[1] == "--font-stacks" {
        let bytes = fs::read(&args[2]).unwrap_or_else(|e| {
            eprintln!("read {}: {e}", args[2]);
            process::exit(1);
        });
        let plan = exact_plan::Plan::decode(&bytes).unwrap_or_else(|e| {
            eprintln!("decode {}: {e}", args[2]);
            process::exit(1);
        });
        if let Some(json) = exact_core_link::serialize_custom_font_stacks(&plan) {
            fs::write(&args[3], json).unwrap_or_else(|e| {
                eprintln!("write {}: {e}", args[3]);
                process::exit(1);
            });
            println!("1");
        } else {
            println!("0");
        }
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
        eprintln!(
            "usage: exact-core-link <app.plan> <core-links.rs> [--images] [--tier2] | --has-images <app.plan> | --has-tier2 <app.plan> | --has-clock <app.plan> | --has-video <app.plan> | --has-fonts <app.plan> | --has-font-typography <app.plan> | --has-color-scheme <app.plan> | --has-dialogs <app.plan> | --has-native-views <app.plan> | --tier2-text <app.plan>"
        );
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
    if exact_core_link::plan_has_native_view_in_dialog(&plan) {
        eprintln!("refused: Kind::NativeView inside a <dialog>/popover is not supported on Android; move the native view outside the dialog");
        process::exit(1);
    }
    let images = args.iter().skip(3).any(|a| a == "--images");
    let tier2 = args.iter().skip(3).any(|a| a == "--tier2");
    let emitted = match (images, tier2) {
        (true, true) => exact_core_link::emit_images_tier2(&plan),
        (true, false) => exact_core_link::emit_images(&plan),
        (false, true) => exact_core_link::emit_tier2(&plan),
        (false, false) => exact_core_link::emit(&plan),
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
