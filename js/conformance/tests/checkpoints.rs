#![forbid(unsafe_code)]
//! Images written before this version restore and continue identically. Each
//! fixture in `tests/images` is a version-16 image (its digest, then its
//! bytes, in hexadecimal) of one module: before its initializer has run, after it with a
//! suspended generator, an async function awaiting a pending promise and
//! typed arrays, and from a fork that holds a snapshot. Its `.expected` file
//! lists the answers and the fuel of three later turns under the schedule the
//! image was written under and keeps after restore: schedule 3 for the first
//! three, and 5 for `schedule-5-midrun` (`images/schedule-5-images.md`). The
//! later fixtures are named for their schedules; `schedule-8-midrun` and
//! `schedule-10-midrun` are version-18 images (`images/schedule-8-images.md`,
//! `images/schedule-10-images.md`).
#[path = "support/checkpoint_fixtures.rs"]
mod checkpoint_fixtures;
use checkpoint_fixtures::{bytes, continue_from, restore, IMAGES};

#[test]
fn images_written_before_this_version_restore_and_continue_identically() {
    for (name, hex, expected) in IMAGES {
        let image = &bytes(hex)[..];
        // The schedule-8 and schedule-10 fixtures hold `Map` and `Set`
        // records, which version 18 admits.
        let later = matches!(name, "schedule-8-midrun" | "schedule-10-midrun");
        assert_eq!(
            u32::from_le_bytes(image[36..40].try_into().unwrap()),
            if later { 18 } else { 16 },
            "{name}"
        );
        let mut realm = restore(image).unwrap_or_else(|e| panic!("{name} does not restore: {e}"));
        let (answers, fuel) = continue_from(&mut realm, name == "before-initializer");
        let (want, want_fuel): (Vec<_>, Vec<u64>) = expected
            .lines()
            .map(|line| {
                let (answer, fuel) = line.split_once('\t').unwrap();
                (answer.to_owned(), fuel.parse::<u64>().unwrap())
            })
            .unzip();
        assert_eq!(answers, want, "{name}");
        assert_eq!(fuel, want_fuel, "{name}: fuel");
        println!("{name}: fuel {fuel:?}, written with {want_fuel:?}");
    }
}

#[test]
fn seeded_a_changed_image_is_refused() {
    // The same restore refuses an image whose bytes no longer match its digest.
    let (_, hex, _) = IMAGES[1];
    let mut changed = bytes(hex);
    let last = changed.len() - 1;
    changed[last] ^= 1;
    assert!(restore(&changed).is_err());
}

/// An image `main` wrote under fuel schedule 4, before the initializer of a
/// module that reads `Array.prototype.at`, restores to the answers, fuel and
/// charged bytes `main` gave: the inventory follows the image's schedule.
#[test]
fn a_schedule_four_image_keeps_its_intrinsic_inventory() {
    use exact_js_conformance::LocalHost;
    use exact_js_vm_api::{CallOutcome, JsRealm, Shape};
    let image = bytes(include_str!("images/at-before-initializer.hex"));
    let mut realm = restore(&image).unwrap();
    let mut lines = vec![];
    let before = realm.fuel_spent();
    let setup = realm.start_call("setup", &[], &[], &Shape::Number, &mut LocalHost);
    assert!(matches!(setup, CallOutcome::Settled(Ok(_))), "{setup:?}");
    let fuel = realm.fuel_spent() - before;
    lines.push(format!("setup\t{fuel}\t{}", realm.charged_bytes()));
    for _ in 0..3 {
        let before = realm.fuel_spent();
        let CallOutcome::Settled(Ok(answer)) =
            realm.start_call("step", &[], &[], &Shape::String, &mut LocalHost)
        else {
            panic!("step did not settle");
        };
        let fuel = realm.fuel_spent() - before;
        lines.push(format!(
            "{}\t{fuel}\t{}",
            answer.text(),
            realm.charged_bytes()
        ));
    }
    let expected: Vec<_> = include_str!("images/at-before-initializer.expected")
        .lines()
        .collect();
    assert_eq!(lines, expected);
}

fn digest_hex(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An image the build before fuel schedule 6 wrote mid-run continues
/// through arguments objects, iterator results, captured writes and
/// collections to the fuel, charge and next image that build gives
/// (`images/schedule-5-images.md`).
#[test]
fn a_schedule_five_image_continues_as_its_writer_did() {
    use exact_js_vm::Realm;
    use exact_js_vm_api::JsRealm;
    let image = bytes(include_str!("images/schedule-5-midrun.hex"));
    let mut realm = restore(&image).unwrap();
    let (answers, fuel) = continue_from(&mut realm, false);
    let expected: Vec<String> = answers
        .iter()
        .zip(&fuel)
        .map(|(answer, fuel)| format!("{answer}\t{fuel}"))
        .collect();
    let want: Vec<&str> = include_str!("images/schedule-5-midrun.expected")
        .lines()
        .collect();
    assert_eq!(expected, want);
    assert_eq!(realm.fuel_spent(), 1_829_903);
    assert_eq!(realm.charged_bytes(), 7_984_024);
    let next = Realm::encode_snapshot(&realm.snapshot().unwrap());
    assert_eq!(
        digest_hex(&next.digest),
        "6624da954ab3821a9b1f35fb7f4692d83cccca3ecc410dc6ea3b76a9d3e1ab38"
    );
}

/// An image of a realm with no module holds no record whose meaning
/// depends on a fuel schedule: restored, it is charged and has spent what
/// its writer's realm had, and a module loaded into it runs under that
/// module's own schedule exactly as in a fresh realm.
#[test]
fn an_image_before_any_module_restores_as_a_fresh_realm() {
    use exact_js_compile::compile_and_verify;
    use exact_js_conformance::LocalHost;
    use exact_js_syntax::Mode;
    use exact_js_vm::Realm;
    use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape};
    let image = bytes(include_str!("images/before-module.hex"));
    let mut restored = restore(&image).unwrap();
    assert_eq!((restored.charged_bytes(), restored.fuel_spent()), (5, 0));
    let empty = Realm::encode_snapshot(&restored.snapshot().unwrap());
    assert_eq!([&empty.digest[..], &empty.bytes].concat(), image);
    // Compare realms admitted with the budgets recorded by this fixture.
    let mut fresh = Realm::with_builtins(
        Limits {
            call_fuel: 1_000_000,
            task_fuel: 1_000_000,
            ..Limits::default()
        },
        Default::default(),
        &exact_js_bigint::BigIntTypedArrays,
    )
    .with_bigint_provider(&exact_js_bigint::BigInts);
    let source = include_str!("images/schedule-5-midrun.js");
    let mut readings = vec![];
    for realm in [&mut restored, &mut fresh] {
        let (_, code) =
            compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
        realm.load(code).unwrap();
        let mut turns = vec![];
        for _ in 0..3 {
            let CallOutcome::Settled(Ok(answer)) =
                realm.start_call("step", &[], &[], &Shape::String, &mut LocalHost)
            else {
                panic!("step did not settle");
            };
            turns.push((
                answer.text().to_owned(),
                realm.fuel_spent(),
                realm.charged_bytes(),
            ));
        }
        let next = Realm::encode_snapshot(&realm.snapshot().unwrap());
        readings.push((turns, digest_hex(&next.digest)));
    }
    assert_eq!(readings[0], readings[1]);
}
