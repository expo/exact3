use super::super::*;

/// The live symbols an authored Back may add to an untabbed simulator release product.
/// The pair measured 26,489 B: 13,488 of Swift, 7,264 of Rust and 5,737 of the rest.
const GUARD_SYMBOL_BYTES: u64 = 27_000;

/// Sums the sizes in a link map's symbol table, which ends where the dead-stripped list begins.
fn live_symbol_bytes(map: &str) -> Result<u64> {
    let symbols = map
        .split_once("# Symbols:")
        .ok_or("the link map has no symbol table")?
        .1;
    let live = symbols.split("# Dead Stripped Symbols:").next().unwrap();
    let mut bytes = 0;
    for line in live.lines().filter(|line| line.starts_with("0x")) {
        let size = line
            .split_ascii_whitespace()
            .nth(1)
            .and_then(|size| size.strip_prefix("0x"))
            .and_then(|size| u64::from_str_radix(size, 16).ok())
            .ok_or("a link map symbol has no size")?;
        bytes += size;
    }
    Ok(bytes)
}

#[test]
#[ignore = "links two simulator products from the prebuilt catalogue"]
fn an_untabbed_guard_selects_only_back_support() -> Result<()> {
    const SOURCE: &str = r#"
routes nav
  home "/"
  detail "/detail"
  notfound

component App
  action next
    nav = push(nav, "/detail")
  action previous
    nav = back(nav)
  view
    main navigationKey=`${top(nav).id}` navigationBack="back"
      for entry in stack(nav) key=entry.id
        column navigationKey=`${entry.id}`
          if entry.name == "home"
            button "Open" press=next
          if entry.name == "detail"
            button id="back" press=previous
              text "Return"
          if entry.name == "notfound"
            text "Missing"
"#;
    let source = root().join(format!("target/guard-selection-{}", std::process::id()));
    fs::create_dir_all(&source).map_err(|e| e.to_string())?;
    let result = (|| -> Result<()> {
        fs::write(
            source.join("app.json"),
            r#"{"app":{"id":"org.exact.guard-selection","name":"Guard selection"}}"#,
        )
        .map_err(|e| e.to_string())?;
        let plan = source.join("app.contract");
        let mut readings = Vec::new();
        let guard_binding = " navigationBack=\"back\"";
        assert_eq!(SOURCE.matches(guard_binding).count(), 1);
        for (name, content) in [
            ("unguarded-selection", SOURCE.replacen(guard_binding, "", 1)),
            ("guarded-selection", SOURCE.to_owned()),
        ] {
            fs::write(&plan, content).map_err(|e| e.to_string())?;
            let mut flags = String::new();
            let product = super::super::app_product_at(
                Options {
                    simulator: true,
                    development: false,
                    reference: false,
                },
                (name, &plan),
                true,
                false,
                None,
                super::super::BuildAction::RecordSwift {
                    selection: &mut flags,
                    archive: None,
                },
                None,
            )?;
            let link_map = fs::read(product.bundle.parent().unwrap().join("link.map"))
                .map_err(|e| e.to_string())?;
            let archive = String::from_utf8_lossy(&link_map)
                .lines()
                .find(|line| line.contains("/libexact_apple_"))
                .and_then(|line| line.split_once("/aarch64-apple-ios-sim/release/"))
                .and_then(|(prefix, object)| {
                    Some((prefix.rsplit('/').next()?, object.split_once('(')?.0))
                })
                .map(|(catalogue, archive)| format!("{catalogue}/{archive}"))
                .ok_or("the executable's link map must name its Rust catalogue")?;
            let symbols = live_symbol_bytes(&String::from_utf8_lossy(&link_map))?;
            eprintln!(
                "{name}: {archive}, {} B, {symbols} B of live symbols, {flags}",
                product.executable_bytes
            );
            if name == "unguarded-selection" {
                assert_eq!(
                    archive, "rust/libexact_apple_shown.a",
                    "unguarded Rust catalogue"
                );
                assert!(
                    !flags
                        .split_ascii_whitespace()
                        .any(|flag| matches!(flag, "NATIVE_HINTS" | "-DNATIVE_HINTS")),
                    "the unguarded product must omit NATIVE_HINTS: {flags}"
                );
            }
            readings.push((archive, flags, symbols));
        }
        let [(control_archive, control, control_bytes), (guard_archive, guard, guard_bytes)] =
            readings.as_slice()
        else {
            unreachable!("both paired builds are read");
        };
        assert!(
            guard.contains(" -D BACK_GUARDS"),
            "the guarded product needs Back support"
        );
        assert_eq!(guard_archive, control_archive, "guard-only Rust catalogue");
        assert_eq!(
            guard.replacen(" -D BACK_GUARDS", "", 1),
            *control,
            "guard-only Swift selection"
        );
        // An executable's size moves in pages, so the bound is on what the linker kept.
        let cost = guard_bytes.saturating_sub(*control_bytes);
        eprintln!("an authored Back costs {cost} B of live symbols");
        assert!(
            cost <= GUARD_SYMBOL_BYTES,
            "an authored Back costs {cost} B of live symbols, above {GUARD_SYMBOL_BYTES}"
        );
        let mut flags = String::new();
        let navigation = super::super::app_product_at(
            Options {
                simulator: true,
                development: false,
                reference: false,
            },
            (
                "apple-navigation",
                &root().join("apps/apple-navigation/app.contract"),
            ),
            true,
            false,
            None,
            super::super::BuildAction::RecordSwift {
                selection: &mut flags,
                archive: None,
            },
            None,
        )?;
        let map = fs::read(navigation.bundle.parent().unwrap().join("link.map"))
            .map_err(|error| error.to_string())?;
        let map = String::from_utf8_lossy(&map);
        let linked = |name: &str| {
            map.split("# Dead Stripped Symbols:")
                .next()
                .unwrap()
                .lines()
                .any(|line| line.split_ascii_whitespace().last() == Some(name))
        };
        let uses_dialogs = [
            "create_styled_dialogs",
            "create_styled_inputs_dialogs",
            "acknowledge_dialogs",
            "set_presented_dialogs",
        ]
        .iter()
        .any(|suffix| linked(&format!("_exact_images_clock_shown_{suffix}")));
        eprintln!(
            "apple-navigation: {} B, dialog carrier {uses_dialogs}, {flags}",
            navigation.executable_bytes
        );
        assert!(
            linked("_exact_images_clock_shown_create_styled_inputs_back_guards"),
            "apple-navigation must link its image Back guard constructor"
        );
        assert!(
            !uses_dialogs,
            "apple-navigation links a dialog command entry"
        );
        Ok(())
    })();
    fs::remove_dir_all(&source).map_err(|e| e.to_string())?;
    result
}
