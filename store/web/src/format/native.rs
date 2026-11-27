//! CRC-32C instructions are enabled only for the functions reached through detection.
use super::{Checksum, Wide};
#[cfg(target_arch = "aarch64")]
use core::arch::aarch64::{__crc32b, __crc32cb, __crc32cd, __crc32d};
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::{_mm_crc32_u64, _mm_crc32_u8};

pub(crate) struct Instructions(());

pub(super) fn for_reads() -> super::Wide {
    available().map_or_else(super::Wide::new, super::Wide::Instructions)
}

pub(super) fn available() -> Option<Instructions> {
    #[cfg(target_arch = "aarch64")]
    let available = std::arch::is_aarch64_feature_detected!("crc");
    #[cfg(target_arch = "x86_64")]
    let available = std::arch::is_x86_feature_detected!("sse4.2");
    available.then_some(Instructions(()))
}

impl Instructions {
    #[allow(unsafe_code)]
    pub(super) fn update(&self, sum: u32, bytes: &[u8]) -> u32 {
        // Only detection constructs Instructions, so this processor supports the call.
        unsafe { update(sum, bytes) }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "crc")]
fn update(mut sum: u32, bytes: &[u8]) -> u32 {
    let mut words = bytes.chunks_exact(8);
    for word in &mut words {
        sum = __crc32cd(sum, u64::from_le_bytes(word.try_into().unwrap()));
    }
    for &byte in words.remainder() {
        sum = __crc32cb(sum, byte);
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.2")]
fn update(mut sum: u32, bytes: &[u8]) -> u32 {
    let mut words = bytes.chunks_exact(8);
    for word in &mut words {
        sum = _mm_crc32_u64(sum.into(), u64::from_le_bytes(word.try_into().unwrap())) as u32;
    }
    for &byte in words.remainder() {
        sum = _mm_crc32_u8(sum, byte);
    }
    sum
}

/// CRC-32 under the IEEE polynomial by the processor's instructions, where it has them
/// for this polynomial: AArch64's CRC extension, detected at run time as CRC-32C's is, and
/// known at compile time where the target guarantees it. x86-64's instruction sums
/// CRC-32C only.
pub(crate) fn crc32_instructions() -> Option<Instructions> {
    #[cfg(target_arch = "aarch64")]
    return available();
    #[cfg(target_arch = "x86_64")]
    None
}

#[cfg(target_arch = "aarch64")]
impl Instructions {
    #[allow(unsafe_code)]
    pub(crate) fn update_crc32(&self, sum: u32, bytes: &[u8]) -> u32 {
        // Only detection constructs Instructions, so this processor supports the call.
        unsafe { update_crc32(sum, bytes) }
    }
}

#[cfg(target_arch = "x86_64")]
impl Instructions {
    pub(crate) fn update_crc32(&self, _: u32, _: &[u8]) -> u32 {
        unreachable!("x86-64 has no instruction for CRC-32")
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "crc")]
fn update_crc32(mut sum: u32, bytes: &[u8]) -> u32 {
    let mut words = bytes.chunks_exact(8);
    for word in &mut words {
        sum = __crc32d(sum, u64::from_le_bytes(word.try_into().unwrap()));
    }
    for &byte in words.remainder() {
        sum = __crc32b(sum, byte);
    }
    sum
}

fn update_selected(sum: &mut Checksum, selected: Option<&Instructions>, bytes: &[u8]) {
    if let Some(instructions) = selected {
        #[cfg(feature = "observe")]
        let _span = crate::observe::write::span(
            crate::observe::write::Cause::Checksum,
            super::work(2, bytes.len()),
        );
        sum.0 = instructions.update(sum.0, bytes);
    } else {
        sum.update(bytes);
    }
}

pub(crate) fn checksum(parts: &[&[u8]]) -> u32 {
    let selected = available();
    let mut sum = Checksum::default();
    for part in parts {
        update_selected(&mut sum, selected.as_ref(), part);
    }
    sum.finish()
}

pub(crate) fn checksum_by(wide: Option<&Wide>, bytes: &[u8]) -> u32 {
    #[cfg(test)]
    crate::checks::summed(wide.is_some(), bytes.len());
    let mut sum = Checksum::default();
    match wide {
        Some(wide) => wide.update(&mut sum, bytes),
        // The format 1 byte-at-a-time test selects None to bypass wide checksums.
        #[cfg(test)]
        None => sum.update(bytes),
        #[cfg(not(test))]
        None => update_selected(&mut sum, available().as_ref(), bytes),
    }
    sum.finish()
}
