//! CRC-32's forms agree: a byte a step, eight bytes a step, and the processor's
//! instructions where it has them, on every length to 300 at every alignment to 7 and on
//! 1 MiB of random bytes; the seed that puts CRC-32C's instruction in their place is
//! refused by the same check.
use super::{crc32, crc32_eight, CRC32};

/// The forms CRC-32 can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Crc32Form {
    /// A byte a step, by the one table.
    Bytes,
    Eight,
    Instructions,
    /// A seed: CRC-32C's instructions in the place of CRC-32's.
    Castagnoli,
}

/// The form `crc32` takes on this processor.
fn crc32_form() -> Crc32Form {
    match crate::format::crc32_instructions() {
        Some(_) => Crc32Form::Instructions,
        None => Crc32Form::Eight,
    }
}

/// CRC-32 of `bytes` in `form`; `None` where this processor lacks the form's instructions.
fn crc32_by(form: Crc32Form, bytes: &[u8]) -> Option<u32> {
    let sum = match form {
        Crc32Form::Bytes => bytes
            .iter()
            .fold(!0u32, |c, &b| CRC32[usize::from(c as u8 ^ b)] ^ (c >> 8)),
        Crc32Form::Eight => crc32_eight(!0, bytes),
        Crc32Form::Instructions => crate::format::crc32_instructions()?.update_crc32(!0, bytes),
        // CRC-32C, by the instructions where the processor has them.
        Crc32Form::Castagnoli => return Some(crate::format::checksum(&[bytes])),
    };
    Some(!sum)
}

/// Bytes from a fixed sequence (SplitMix64), the same run to run.
fn random(n: usize) -> Vec<u8> {
    let mut x = 0x5eed_u64;
    (0..n)
        .map(|_| {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) as u8
        })
        .collect()
}

/// Whether `form` agrees with the byte form; answers how many sums it compared.
fn agrees(form: Crc32Form) -> Result<usize, String> {
    let bytes = random((1 << 20) + 8);
    let mut cases: Vec<&[u8]> = Vec::new();
    for align in 0..8 {
        for len in 0..=300 {
            cases.push(&bytes[align..align + len]);
        }
    }
    cases.push(&bytes[..1 << 20]);
    cases.push(&bytes[3..(1 << 20) + 3]);
    for case in &cases {
        let want = crc32_by(Crc32Form::Bytes, case);
        let got = crc32_by(form, case).ok_or(format!("{form:?} is not on this processor"))?;
        if Some(got) != want {
            return Err(format!(
                "{form:?} summed {} bytes at {:p} to {got:08x}, not {:08x}",
                case.len(),
                case.as_ptr(),
                want.unwrap_or_default()
            ));
        }
    }
    Ok(cases.len())
}

#[test]
fn crc32_forms_agree_at_every_length_and_alignment() {
    assert_eq!(crc32_by(Crc32Form::Bytes, b"123456789"), Some(0xCBF4_3926));
    for form in [Crc32Form::Eight, crc32_form()] {
        let compared = agrees(form).unwrap();
        println!("{form:?}: {compared} sums agree with a byte a step");
    }
    // The sum over parts is the sum over their concatenation.
    let bytes = random(1000);
    let parts: [&[u8]; 3] = [&bytes[..13], &bytes[13..512], &bytes[512..]];
    assert_eq!(Some(crc32(&parts)), crc32_by(Crc32Form::Bytes, &bytes));
}

/// The form this processor takes: the instructions on AArch64 (the CRC extension every
/// Apple arm64 processor has), eight bytes a step on x86-64.
#[test]
fn crc32_takes_the_processor_s_instructions_where_it_has_them() {
    let want = match cfg!(target_arch = "aarch64") {
        true => Crc32Form::Instructions,
        false => Crc32Form::Eight,
    };
    assert_eq!(crc32_form(), want);
    if cfg!(all(target_arch = "aarch64", target_vendor = "apple")) {
        assert_eq!(crc32_form(), Crc32Form::Instructions);
    }
}

#[test]
fn seeded_crc32c_instruction_in_crc32_s_place_is_refused() {
    let refusal = agrees(Crc32Form::Castagnoli).unwrap_err();
    assert!(refusal.starts_with("Castagnoli summed"), "{refusal}");
    println!("{refusal}");
}
