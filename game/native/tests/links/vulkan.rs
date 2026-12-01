use super::*;

/// LLD's ELF map lists only retained sections. Read the archive and member of
/// each input section, including data with local or C names, and every symbol's
/// mangled name, including generics compiled outside the crate that owns them.
fn linked_screens(map: &str, both: bool) -> Check {
    if !map.lines().next().is_some_and(|line| {
        line.split_whitespace()
            .eq(["VMA", "LMA", "Size", "Align", "Out", "In", "Symbol"])
    }) {
        return Err("unrecognized ELF link map".into());
    }
    let names_wgpu = |s: &str| s.contains("wgpu") || s.contains("naga");
    let (mut native, mut reference, mut foreign) = (0, 0, None);
    for line in map.lines().skip(1) {
        let mut field = line.trim_start();
        for _ in 0..4 {
            field = field
                .split_once(char::is_whitespace)
                .map_or("", |(_, rest)| rest.trim_start());
        }
        if let Some((path, _)) = field.rsplit_once(":(") {
            let object = path.rsplit('/').next().unwrap_or(path);
            if names_wgpu(object) {
                foreign.get_or_insert(object);
            }
        } else {
            if field.starts_with('_') && names_wgpu(field) {
                foreign.get_or_insert(field);
            }
            match root(field) {
                Some("exact_gpu_vulkan") => native += 1,
                Some("exact_gpu_wgpu") => reference += 1,
                _ => {}
            }
        }
    }
    if native == 0 || (both && reference == 0) || (!both && foreign.is_some()) {
        Err(format!("Vulkan functions {native}, wgpu functions {reference}, first wgpu contribution {foreign:?}"))
    } else {
        Ok(())
    }
}

#[test]
fn seeded_an_archive_or_mangled_name_of_wgpu_is_refused() {
    let alone = "VMA LMA Size Align Out In Symbol\n1 1 4 4 /a path/wgpu-tree/libgame.rlib(game.o):(.text)\n1 1 4 4 _RNvCs1_16exact_gpu_vulkan4draw\n";
    linked_screens(alone, false).unwrap();
    assert!(linked_screens(alone, true).is_err());
    for name in [
        "libwgpu_types.rlib(c.o):(.data)",
        "/a path/libnaga.rlib(n.o):(.gcc_except_table)",
        "_ZN4wgpu5Queue6submit17h0123456789abcdefE",
        "_RINvCs1_5alloc4dropNtCs2_16wgpu_naga_bridge5StateE",
    ] {
        assert!(
            linked_screens(&format!("{alone}2 2 4 4 {name}"), false).is_err(),
            "{name}"
        );
    }
}

#[test]
#[ignore = "builds release products and reads their link maps"]
fn native_only_and_both_screen_products_link_their_executors() {
    let mut products = std::collections::BTreeMap::new();
    for (name, both) in [
        ("drift-vulkan", false),
        ("wharf-vulkan", false),
        ("drift", true),
        ("wharf", true),
        ("default-entry", true),
    ] {
        let (map, _, binary) = linked(name, both).unwrap();
        linked_screens(&map, both).unwrap();
        assert!(
            linked_screens(&map, !both).is_err(),
            "{name} passed as the opposite build"
        );
        println!(
            "{name}: {} bytes, {} stripped",
            binary.metadata().unwrap().len(),
            stripped(&binary)
        );
        products.insert(name, binary);
    }
    starts(&products["wharf-vulkan"], &products["default-entry"]);
}

fn starts(alone: &std::path::Path, both: &std::path::Path) {
    // All four runs read the bundle beside their executable. Keep it private
    // to this check even when another checkout shares the Cargo target.
    let native = common::scratch("wharf-vulkan");
    let default = native.with_file_name("default-entry");
    std::fs::copy(alone, &native).unwrap();
    std::fs::copy(both, &default).unwrap();
    let png = native.with_extension("png");
    let shot = |binary: &std::path::Path, no_device| {
        let _ = std::fs::remove_file(&png);
        let mut run = Command::new(binary);
        if no_device {
            run.env("VK_DRIVER_FILES", native.with_extension("absent-icd"));
        }
        let out = run
            .args(["--held", "--ticks", "60", "--screenshot"])
            .arg(&png)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        (
            out.status.success(),
            log.lines().next().unwrap_or("").to_owned(),
            std::fs::read(&png).ok(),
        )
    };
    let (ok, first, reference) = shot(&default, false);
    assert!(
        ok && first.starts_with("the game gave no shader bundle")
            && first.contains("the host stays on wgpu"),
        "{first}"
    );
    let reference = reference.expect("the wgpu picture");
    assert!(reference.starts_with(b"\x89PNG"));
    let bundle = super::wharf::bake(native.parent().unwrap());
    std::fs::write(native.with_file_name("wharf.shaders"), bundle).unwrap();
    let (ok, first, picture) = shot(&default, false);
    assert!(
        ok && first.starts_with("the Vulkan adapter (")
            && first.ends_with("is outside the measured Linux population: the host stays on wgpu")
            && picture.as_ref() == Some(&reference),
        "{first}"
    );
    let (ok, first, picture) = shot(&native, false);
    assert!(
        ok && !first.contains("stays on wgpu") && picture.as_ref() == Some(&reference),
        "{first}"
    );
    let (ok, first, picture) = shot(&native, true);
    assert!(
        !ok && picture.is_none()
            && first.starts_with("the Vulkan executor refuses this system (")
            && first.contains("); fix: build the game with the host's wgpu screen")
            && first.matches("fix: ").count() == 1,
        "{first}"
    );
    let (_, first, _) = shot(&default, true);
    assert!(
        first.starts_with("the Vulkan executor refuses this system (")
            && first.ends_with("the host stays on wgpu"),
        "{first}"
    );
}
