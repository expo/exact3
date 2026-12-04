//! SIMD-accelerated leaf kernels (x86_64 SSE2/AVX2, aarch64 NEON, portable SWAR fallback)
//! for JSON scanning/escaping, ASCII validation, byte/UTF-16 search, and RegExp prefilters.
//!
//! @ref LLP 0001#3-core-vm-architecture — SIMD leaf functions

// ---------------------------------------------------------------------------
// Portable SWAR helpers (used as fallback on non-SIMD targets and short slices)
// ---------------------------------------------------------------------------

const LO_U8: u64 = 0x0101_0101_0101_0101;
const HI_U8: u64 = 0x8080_8080_8080_8080;
const LO_U16: u64 = 0x0001_0001_0001_0001;
const HI_U16: u64 = 0x8000_8000_8000_8000;

#[inline]
pub(crate) fn find_json_special_swar(bytes: &[u8]) -> usize {
    let len = bytes.len();
    let mut i = 0;
    while i + 8 <= len {
        let w = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        // Unsigned byte < 0x20: (b - 0x20) borrows only when b < 0x20, and !b has bit 7 set iff b < 0x80.
        let lt20 = w.wrapping_sub(0x2020_2020_2020_2020) & !w & HI_U8;
        let xq = w ^ 0x2222_2222_2222_2222;
        let eq_q = xq.wrapping_sub(LO_U8) & !xq & HI_U8;
        let xb = w ^ 0x5c5c_5c5c_5c5c_5c5c;
        let eq_b = xb.wrapping_sub(LO_U8) & !xb & HI_U8;
        let mask = lt20 | eq_q | eq_b;
        if mask != 0 {
            return i + (mask.trailing_zeros() as usize >> 3);
        }
        i += 8;
    }
    while i < len {
        let b = bytes[i];
        if b < 0x20 || b == b'"' || b == b'\\' {
            return i;
        }
        i += 1;
    }
    len
}

#[inline]
pub(crate) fn is_ascii_swar(bytes: &[u8]) -> bool {
    let len = bytes.len();
    if len >= 8 {
        let mut i = 0;
        while i + 8 <= len {
            let w = u64::from_ne_bytes(bytes[i..i + 8].try_into().unwrap());
            if (w & HI_U8) != 0 {
                return false;
            }
            i += 8;
        }
        if i < len {
            let w = u64::from_ne_bytes(bytes[len - 8..len].try_into().unwrap());
            if (w & HI_U8) != 0 {
                return false;
            }
        }
        return true;
    }
    if len >= 4 {
        let a = u32::from_ne_bytes(bytes[0..4].try_into().unwrap());
        let b = u32::from_ne_bytes(bytes[len - 4..len].try_into().unwrap());
        return ((a | b) & 0x8080_8080) == 0;
    }
    for &b in bytes {
        if (b & 0x80) != 0 {
            return false;
        }
    }
    true
}

#[inline]
pub(crate) fn find_byte_swar(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    let splat = u64::from_le_bytes([needle; 8]);
    let mut i = 0;
    while i + 8 <= len {
        let w = u64::from_le_bytes(haystack[i..i + 8].try_into().unwrap());
        let x = w ^ splat;
        let m = x.wrapping_sub(LO_U8) & !x & HI_U8;
        if m != 0 {
            return Some(i + (m.trailing_zeros() as usize >> 3));
        }
        i += 8;
    }
    while i < len {
        if haystack[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub(crate) fn find_byte2_swar(haystack: &[u8], b1: u8, b2: u8) -> Option<usize> {
    let len = haystack.len();
    let s1 = u64::from_le_bytes([b1; 8]);
    let s2 = u64::from_le_bytes([b2; 8]);
    let mut i = 0;
    while i + 8 <= len {
        let w = u64::from_le_bytes(haystack[i..i + 8].try_into().unwrap());
        let x1 = w ^ s1;
        let m1 = x1.wrapping_sub(LO_U8) & !x1 & HI_U8;
        let x2 = w ^ s2;
        let m2 = x2.wrapping_sub(LO_U8) & !x2 & HI_U8;
        let m = m1 | m2;
        if m != 0 {
            return Some(i + (m.trailing_zeros() as usize >> 3));
        }
        i += 8;
    }
    while i < len {
        let b = haystack[i];
        if b == b1 || b == b2 {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub(crate) fn find_u16_swar(haystack: &[u16], needle: u16) -> Option<usize> {
    let len = haystack.len();
    let splat = (needle as u64).wrapping_mul(LO_U16);
    let mut i = 0;
    while i + 4 <= len {
        let w = (haystack[i] as u64)
            | ((haystack[i + 1] as u64) << 16)
            | ((haystack[i + 2] as u64) << 32)
            | ((haystack[i + 3] as u64) << 48);
        let x = w ^ splat;
        let m = x.wrapping_sub(LO_U16) & !x & HI_U16;
        if m != 0 {
            return Some(i + (m.trailing_zeros() as usize >> 4));
        }
        i += 4;
    }
    while i < len {
        if haystack[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
fn find_u16_le_bytes_swar(bytes: &[u8], needle: u16) -> Option<usize> {
    let units = bytes.len() / 2;
    let splat = (needle as u64).wrapping_mul(LO_U16);
    let mut i = 0;
    while i + 4 <= units {
        let off = i * 2;
        let w = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
        let x = w ^ splat;
        let m = x.wrapping_sub(LO_U16) & !x & HI_U16;
        if m != 0 {
            return Some(i + (m.trailing_zeros() as usize >> 4));
        }
        i += 4;
    }
    while i < units {
        let off = i * 2;
        if u16::from_le_bytes([bytes[off], bytes[off + 1]]) == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
fn find_u16_line_term_le_bytes_scalar(bytes: &[u8]) -> Option<usize> {
    let units = bytes.len() / 2;
    let mut i = 0;
    while i < units {
        let off = i * 2;
        let u = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
        if u == 0x000A || u == 0x000D || u == 0x2028 || u == 0x2029 {
            return Some(i);
        }
        i += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// x86_64: unconditional SSE2 (baseline) + runtime-dispatched AVX2 (>= 32 B)
// ---------------------------------------------------------------------------

#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::*;

    #[inline]
    pub(crate) unsafe fn find_json_special_sse2(bytes: &[u8]) -> usize {
        let len = bytes.len();
        if len < 16 {
            return super::find_json_special_swar(bytes);
        }
        unsafe {
            let ptr = bytes.as_ptr();
            let v1f = _mm_set1_epi8(0x1f);
            let vquote = _mm_set1_epi8(b'"' as i8);
            let vbslash = _mm_set1_epi8(b'\\' as i8);

            let mut i = 0;
            while i + 16 <= len {
                let v = _mm_loadu_si128(ptr.add(i) as *const __m128i);
                let lt20 = _mm_cmpeq_epi8(_mm_min_epu8(v, v1f), v);
                let eq_q = _mm_cmpeq_epi8(v, vquote);
                let eq_b = _mm_cmpeq_epi8(v, vbslash);
                let any = _mm_or_si128(lt20, _mm_or_si128(eq_q, eq_b));
                let mask = _mm_movemask_epi8(any) as u32;
                if mask != 0 {
                    return i + mask.trailing_zeros() as usize;
                }
                i += 16;
            }
            if i < len {
                let tail = len - 16;
                let v = _mm_loadu_si128(ptr.add(tail) as *const __m128i);
                let lt20 = _mm_cmpeq_epi8(_mm_min_epu8(v, v1f), v);
                let eq_q = _mm_cmpeq_epi8(v, vquote);
                let eq_b = _mm_cmpeq_epi8(v, vbslash);
                let any = _mm_or_si128(lt20, _mm_or_si128(eq_q, eq_b));
                let mask = _mm_movemask_epi8(any) as u32;
                if mask != 0 {
                    return tail + mask.trailing_zeros() as usize;
                }
            }
            len
        }
    }

    #[target_feature(enable = "avx2")]
    pub(crate) unsafe fn find_json_special_avx2(bytes: &[u8]) -> usize {
        let len = bytes.len();
        debug_assert!(len >= 32);
        unsafe {
            let ptr = bytes.as_ptr();
            let v1f = _mm256_set1_epi8(0x1f);
            let vquote = _mm256_set1_epi8(b'"' as i8);
            let vbslash = _mm256_set1_epi8(b'\\' as i8);

            let mut i = 0;
            while i + 32 <= len {
                let v = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
                let lt20 = _mm256_cmpeq_epi8(_mm256_min_epu8(v, v1f), v);
                let eq_q = _mm256_cmpeq_epi8(v, vquote);
                let eq_b = _mm256_cmpeq_epi8(v, vbslash);
                let any = _mm256_or_si256(lt20, _mm256_or_si256(eq_q, eq_b));
                let mask = _mm256_movemask_epi8(any) as u32;
                if mask != 0 {
                    return i + mask.trailing_zeros() as usize;
                }
                i += 32;
            }
            if i < len {
                let tail = len - 32;
                let v = _mm256_loadu_si256(ptr.add(tail) as *const __m256i);
                let lt20 = _mm256_cmpeq_epi8(_mm256_min_epu8(v, v1f), v);
                let eq_q = _mm256_cmpeq_epi8(v, vquote);
                let eq_b = _mm256_cmpeq_epi8(v, vbslash);
                let any = _mm256_or_si256(lt20, _mm256_or_si256(eq_q, eq_b));
                let mask = _mm256_movemask_epi8(any) as u32;
                if mask != 0 {
                    return tail + mask.trailing_zeros() as usize;
                }
            }
            len
        }
    }

    #[inline]
    pub(crate) unsafe fn is_ascii_sse2(bytes: &[u8]) -> bool {
        let len = bytes.len();
        if len < 16 {
            return super::is_ascii_swar(bytes);
        }
        unsafe {
            let ptr = bytes.as_ptr();
            let mut i = 0;
            while i + 16 <= len {
                let v = _mm_loadu_si128(ptr.add(i) as *const __m128i);
                if _mm_movemask_epi8(v) != 0 {
                    return false;
                }
                i += 16;
            }
            if i < len {
                let v = _mm_loadu_si128(ptr.add(len - 16) as *const __m128i);
                if _mm_movemask_epi8(v) != 0 {
                    return false;
                }
            }
            true
        }
    }

    #[target_feature(enable = "avx2")]
    pub(crate) unsafe fn is_ascii_avx2(bytes: &[u8]) -> bool {
        let len = bytes.len();
        debug_assert!(len >= 32);
        unsafe {
            let ptr = bytes.as_ptr();
            let mut i = 0;
            while i + 32 <= len {
                let v = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
                if _mm256_movemask_epi8(v) != 0 {
                    return false;
                }
                i += 32;
            }
            if i < len {
                let v = _mm256_loadu_si256(ptr.add(len - 32) as *const __m256i);
                if _mm256_movemask_epi8(v) != 0 {
                    return false;
                }
            }
            true
        }
    }

    #[inline]
    pub(crate) unsafe fn find_byte_sse2(haystack: &[u8], needle: u8) -> Option<usize> {
        let len = haystack.len();
        if len < 16 {
            return super::find_byte_swar(haystack, needle);
        }
        unsafe {
            let ptr = haystack.as_ptr();
            let vn = _mm_set1_epi8(needle as i8);
            let mut i = 0;
            while i + 16 <= len {
                let v = _mm_loadu_si128(ptr.add(i) as *const __m128i);
                let mask = _mm_movemask_epi8(_mm_cmpeq_epi8(v, vn)) as u32;
                if mask != 0 {
                    return Some(i + mask.trailing_zeros() as usize);
                }
                i += 16;
            }
            if i < len {
                let tail = len - 16;
                let v = _mm_loadu_si128(ptr.add(tail) as *const __m128i);
                let mask = _mm_movemask_epi8(_mm_cmpeq_epi8(v, vn)) as u32;
                if mask != 0 {
                    return Some(tail + mask.trailing_zeros() as usize);
                }
            }
            None
        }
    }

    #[target_feature(enable = "avx2")]
    pub(crate) unsafe fn find_byte_avx2(haystack: &[u8], needle: u8) -> Option<usize> {
        let len = haystack.len();
        debug_assert!(len >= 32);
        unsafe {
            let ptr = haystack.as_ptr();
            let vn = _mm256_set1_epi8(needle as i8);
            let mut i = 0;
            while i + 32 <= len {
                let v = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
                let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, vn)) as u32;
                if mask != 0 {
                    return Some(i + mask.trailing_zeros() as usize);
                }
                i += 32;
            }
            if i < len {
                let tail = len - 32;
                let v = _mm256_loadu_si256(ptr.add(tail) as *const __m256i);
                let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, vn)) as u32;
                if mask != 0 {
                    return Some(tail + mask.trailing_zeros() as usize);
                }
            }
            None
        }
    }

    #[inline]
    pub(crate) unsafe fn find_byte2_sse2(haystack: &[u8], b1: u8, b2: u8) -> Option<usize> {
        let len = haystack.len();
        if len < 16 {
            return super::find_byte2_swar(haystack, b1, b2);
        }
        unsafe {
            let ptr = haystack.as_ptr();
            let v1 = _mm_set1_epi8(b1 as i8);
            let v2 = _mm_set1_epi8(b2 as i8);
            let mut i = 0;
            while i + 16 <= len {
                let v = _mm_loadu_si128(ptr.add(i) as *const __m128i);
                let eq = _mm_or_si128(_mm_cmpeq_epi8(v, v1), _mm_cmpeq_epi8(v, v2));
                let mask = _mm_movemask_epi8(eq) as u32;
                if mask != 0 {
                    return Some(i + mask.trailing_zeros() as usize);
                }
                i += 16;
            }
            if i < len {
                let tail = len - 16;
                let v = _mm_loadu_si128(ptr.add(tail) as *const __m128i);
                let eq = _mm_or_si128(_mm_cmpeq_epi8(v, v1), _mm_cmpeq_epi8(v, v2));
                let mask = _mm_movemask_epi8(eq) as u32;
                if mask != 0 {
                    return Some(tail + mask.trailing_zeros() as usize);
                }
            }
            None
        }
    }

    #[target_feature(enable = "avx2")]
    pub(crate) unsafe fn find_byte2_avx2(haystack: &[u8], b1: u8, b2: u8) -> Option<usize> {
        let len = haystack.len();
        debug_assert!(len >= 32);
        unsafe {
            let ptr = haystack.as_ptr();
            let v1 = _mm256_set1_epi8(b1 as i8);
            let v2 = _mm256_set1_epi8(b2 as i8);
            let mut i = 0;
            while i + 32 <= len {
                let v = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
                let eq = _mm256_or_si256(_mm256_cmpeq_epi8(v, v1), _mm256_cmpeq_epi8(v, v2));
                let mask = _mm256_movemask_epi8(eq) as u32;
                if mask != 0 {
                    return Some(i + mask.trailing_zeros() as usize);
                }
                i += 32;
            }
            if i < len {
                let tail = len - 32;
                let v = _mm256_loadu_si256(ptr.add(tail) as *const __m256i);
                let eq = _mm256_or_si256(_mm256_cmpeq_epi8(v, v1), _mm256_cmpeq_epi8(v, v2));
                let mask = _mm256_movemask_epi8(eq) as u32;
                if mask != 0 {
                    return Some(tail + mask.trailing_zeros() as usize);
                }
            }
            None
        }
    }

    #[inline]
    pub(crate) unsafe fn find_u16_ptr_sse2(
        ptr: *const u8,
        units: usize,
        needle: u16,
    ) -> Option<usize> {
        debug_assert!(units >= 8);
        unsafe {
            let vn = _mm_set1_epi16(needle as i16);
            let mut i = 0;
            while i + 8 <= units {
                let v = _mm_loadu_si128(ptr.add(i * 2) as *const __m128i);
                let mask = _mm_movemask_epi8(_mm_cmpeq_epi16(v, vn)) as u32;
                if mask != 0 {
                    return Some(i + (mask.trailing_zeros() as usize >> 1));
                }
                i += 8;
            }
            if i < units {
                let tail = units - 8;
                let v = _mm_loadu_si128(ptr.add(tail * 2) as *const __m128i);
                let mask = _mm_movemask_epi8(_mm_cmpeq_epi16(v, vn)) as u32;
                if mask != 0 {
                    return Some(tail + (mask.trailing_zeros() as usize >> 1));
                }
            }
            None
        }
    }

    #[target_feature(enable = "avx2")]
    pub(crate) unsafe fn find_u16_ptr_avx2(
        ptr: *const u8,
        units: usize,
        needle: u16,
    ) -> Option<usize> {
        debug_assert!(units >= 16);
        unsafe {
            let vn = _mm256_set1_epi16(needle as i16);
            let mut i = 0;
            while i + 16 <= units {
                let v = _mm256_loadu_si256(ptr.add(i * 2) as *const __m256i);
                let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi16(v, vn)) as u32;
                if mask != 0 {
                    return Some(i + (mask.trailing_zeros() as usize >> 1));
                }
                i += 16;
            }
            if i < units {
                let tail = units - 16;
                let v = _mm256_loadu_si256(ptr.add(tail * 2) as *const __m256i);
                let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi16(v, vn)) as u32;
                if mask != 0 {
                    return Some(tail + (mask.trailing_zeros() as usize >> 1));
                }
            }
            None
        }
    }

    #[inline]
    pub(crate) unsafe fn find_u16_line_term_sse2(ptr: *const u8, units: usize) -> Option<usize> {
        debug_assert!(units >= 8);
        unsafe {
            let v_lf = _mm_set1_epi16(0x000A);
            let v_cr = _mm_set1_epi16(0x000D);
            let v_ls = _mm_set1_epi16(0x2028);
            let v_ps = _mm_set1_epi16(0x2029);
            let mut i = 0;
            while i + 8 <= units {
                let v = _mm_loadu_si128(ptr.add(i * 2) as *const __m128i);
                let m1 = _mm_or_si128(_mm_cmpeq_epi16(v, v_lf), _mm_cmpeq_epi16(v, v_cr));
                let m2 = _mm_or_si128(_mm_cmpeq_epi16(v, v_ls), _mm_cmpeq_epi16(v, v_ps));
                let mask = _mm_movemask_epi8(_mm_or_si128(m1, m2)) as u32;
                if mask != 0 {
                    return Some(i + (mask.trailing_zeros() as usize >> 1));
                }
                i += 8;
            }
            if i < units {
                let tail = units - 8;
                let v = _mm_loadu_si128(ptr.add(tail * 2) as *const __m128i);
                let m1 = _mm_or_si128(_mm_cmpeq_epi16(v, v_lf), _mm_cmpeq_epi16(v, v_cr));
                let m2 = _mm_or_si128(_mm_cmpeq_epi16(v, v_ls), _mm_cmpeq_epi16(v, v_ps));
                let mask = _mm_movemask_epi8(_mm_or_si128(m1, m2)) as u32;
                if mask != 0 {
                    return Some(tail + (mask.trailing_zeros() as usize >> 1));
                }
            }
            None
        }
    }

    #[target_feature(enable = "avx2")]
    pub(crate) unsafe fn find_u16_line_term_avx2(ptr: *const u8, units: usize) -> Option<usize> {
        debug_assert!(units >= 16);
        unsafe {
            let v_lf = _mm256_set1_epi16(0x000A);
            let v_cr = _mm256_set1_epi16(0x000D);
            let v_ls = _mm256_set1_epi16(0x2028);
            let v_ps = _mm256_set1_epi16(0x2029);
            let mut i = 0;
            while i + 16 <= units {
                let v = _mm256_loadu_si256(ptr.add(i * 2) as *const __m256i);
                let m1 = _mm256_or_si256(_mm256_cmpeq_epi16(v, v_lf), _mm256_cmpeq_epi16(v, v_cr));
                let m2 = _mm256_or_si256(_mm256_cmpeq_epi16(v, v_ls), _mm256_cmpeq_epi16(v, v_ps));
                let mask = _mm256_movemask_epi8(_mm256_or_si256(m1, m2)) as u32;
                if mask != 0 {
                    return Some(i + (mask.trailing_zeros() as usize >> 1));
                }
                i += 16;
            }
            if i < units {
                let tail = units - 16;
                let v = _mm256_loadu_si256(ptr.add(tail * 2) as *const __m256i);
                let m1 = _mm256_or_si256(_mm256_cmpeq_epi16(v, v_lf), _mm256_cmpeq_epi16(v, v_cr));
                let m2 = _mm256_or_si256(_mm256_cmpeq_epi16(v, v_ls), _mm256_cmpeq_epi16(v, v_ps));
                let mask = _mm256_movemask_epi8(_mm256_or_si256(m1, m2)) as u32;
                if mask != 0 {
                    return Some(tail + (mask.trailing_zeros() as usize >> 1));
                }
            }
            None
        }
    }
    #[inline]
    pub(crate) unsafe fn equal_u8_u16_le_sse2(one: &[u8], two_le: &[u8]) -> bool {
        let len = one.len();
        debug_assert_eq!(two_le.len(), len * 2);
        unsafe {
            let p1 = one.as_ptr();
            let p2 = two_le.as_ptr();
            let zero = _mm_setzero_si128();
            let mut i = 0;
            while i + 16 <= len {
                let b = _mm_loadu_si128(p1.add(i) as *const __m128i);
                let lo = _mm_unpacklo_epi8(b, zero);
                let hi = _mm_unpackhi_epi8(b, zero);
                let u_lo = _mm_loadu_si128(p2.add(i * 2) as *const __m128i);
                let u_hi = _mm_loadu_si128(p2.add(i * 2 + 16) as *const __m128i);
                let eq = _mm_and_si128(_mm_cmpeq_epi16(lo, u_lo), _mm_cmpeq_epi16(hi, u_hi));
                if _mm_movemask_epi8(eq) != 0xFFFF {
                    return false;
                }
                i += 16;
            }
            if i < len {
                let tail = len - 16;
                let b = _mm_loadu_si128(p1.add(tail) as *const __m128i);
                let lo = _mm_unpacklo_epi8(b, zero);
                let hi = _mm_unpackhi_epi8(b, zero);
                let u_lo = _mm_loadu_si128(p2.add(tail * 2) as *const __m128i);
                let u_hi = _mm_loadu_si128(p2.add(tail * 2 + 16) as *const __m128i);
                let eq = _mm_and_si128(_mm_cmpeq_epi16(lo, u_lo), _mm_cmpeq_epi16(hi, u_hi));
                if _mm_movemask_epi8(eq) != 0xFFFF {
                    return false;
                }
            }
            true
        }
    }
}

// ---------------------------------------------------------------------------
// aarch64: unconditional NEON (baseline)
// ---------------------------------------------------------------------------

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::*;

    #[inline(always)]
    unsafe fn first_nonzero_u8(v: uint8x16_t) -> usize {
        unsafe {
            let nibbles = vshrn_n_u16(vreinterpretq_u16_u8(v), 4);
            let bits = vget_lane_u64(vreinterpret_u64_u8(nibbles), 0);
            (bits.trailing_zeros() as usize) >> 2
        }
    }

    #[inline(always)]
    unsafe fn first_nonzero_u16(v: uint16x8_t) -> usize {
        unsafe {
            let bytes = vmovn_u16(v);
            let bits = vget_lane_u64(vreinterpret_u64_u8(bytes), 0);
            (bits.trailing_zeros() as usize) >> 3
        }
    }

    #[inline]
    pub(crate) unsafe fn find_json_special_neon(bytes: &[u8]) -> usize {
        let len = bytes.len();
        if len < 16 {
            return super::find_json_special_swar(bytes);
        }
        unsafe {
            let ptr = bytes.as_ptr();
            let v20 = vdupq_n_u8(0x20);
            let vquote = vdupq_n_u8(b'"');
            let vbslash = vdupq_n_u8(b'\\');
            let mut i = 0;
            while i + 16 <= len {
                let v = vld1q_u8(ptr.add(i));
                let any = vorrq_u8(
                    vcltq_u8(v, v20),
                    vorrq_u8(vceqq_u8(v, vquote), vceqq_u8(v, vbslash)),
                );
                if vmaxvq_u8(any) != 0 {
                    return i + first_nonzero_u8(any);
                }
                i += 16;
            }
            if i < len {
                let tail = len - 16;
                let v = vld1q_u8(ptr.add(tail));
                let any = vorrq_u8(
                    vcltq_u8(v, v20),
                    vorrq_u8(vceqq_u8(v, vquote), vceqq_u8(v, vbslash)),
                );
                if vmaxvq_u8(any) != 0 {
                    return tail + first_nonzero_u8(any);
                }
            }
            len
        }
    }

    #[inline]
    pub(crate) unsafe fn is_ascii_neon(bytes: &[u8]) -> bool {
        let len = bytes.len();
        if len < 16 {
            return super::is_ascii_swar(bytes);
        }
        unsafe {
            let ptr = bytes.as_ptr();
            let mut acc = vdupq_n_u8(0);
            let mut i = 0;
            while i + 64 <= len {
                let v0 = vld1q_u8(ptr.add(i));
                let v1 = vld1q_u8(ptr.add(i + 16));
                let v2 = vld1q_u8(ptr.add(i + 32));
                let v3 = vld1q_u8(ptr.add(i + 48));
                let or01 = vorrq_u8(v0, v1);
                let or23 = vorrq_u8(v2, v3);
                if (vmaxvq_u8(vorrq_u8(or01, or23)) & 0x80) != 0 {
                    return false;
                }
                i += 64;
            }
            while i + 16 <= len {
                acc = vorrq_u8(acc, vld1q_u8(ptr.add(i)));
                i += 16;
            }
            if i < len {
                acc = vorrq_u8(acc, vld1q_u8(ptr.add(len - 16)));
            }
            (vmaxvq_u8(acc) & 0x80) == 0
        }
    }

    #[inline]
    pub(crate) unsafe fn find_byte_neon(haystack: &[u8], needle: u8) -> Option<usize> {
        let len = haystack.len();
        if len < 16 {
            return super::find_byte_swar(haystack, needle);
        }
        unsafe {
            let ptr = haystack.as_ptr();
            let vn = vdupq_n_u8(needle);
            let mut i = 0;
            while i + 16 <= len {
                let eq = vceqq_u8(vld1q_u8(ptr.add(i)), vn);
                if vmaxvq_u8(eq) != 0 {
                    return Some(i + first_nonzero_u8(eq));
                }
                i += 16;
            }
            if i < len {
                let tail = len - 16;
                let eq = vceqq_u8(vld1q_u8(ptr.add(tail)), vn);
                if vmaxvq_u8(eq) != 0 {
                    return Some(tail + first_nonzero_u8(eq));
                }
            }
            None
        }
    }

    #[inline]
    pub(crate) unsafe fn find_byte2_neon(haystack: &[u8], b1: u8, b2: u8) -> Option<usize> {
        let len = haystack.len();
        if len < 16 {
            return super::find_byte2_swar(haystack, b1, b2);
        }
        unsafe {
            let ptr = haystack.as_ptr();
            let v1 = vdupq_n_u8(b1);
            let v2 = vdupq_n_u8(b2);
            let mut i = 0;
            while i + 16 <= len {
                let v = vld1q_u8(ptr.add(i));
                let eq = vorrq_u8(vceqq_u8(v, v1), vceqq_u8(v, v2));
                if vmaxvq_u8(eq) != 0 {
                    return Some(i + first_nonzero_u8(eq));
                }
                i += 16;
            }
            if i < len {
                let tail = len - 16;
                let v = vld1q_u8(ptr.add(tail));
                let eq = vorrq_u8(vceqq_u8(v, v1), vceqq_u8(v, v2));
                if vmaxvq_u8(eq) != 0 {
                    return Some(tail + first_nonzero_u8(eq));
                }
            }
            None
        }
    }

    #[inline]
    pub(crate) unsafe fn find_u16_ptr_neon(
        ptr: *const u8,
        units: usize,
        needle: u16,
    ) -> Option<usize> {
        debug_assert!(units >= 8);
        unsafe {
            let vn = vdupq_n_u16(needle);
            let mut i = 0;
            while i + 8 <= units {
                let v = vreinterpretq_u16_u8(vld1q_u8(ptr.add(i * 2)));
                let eq = vceqq_u16(v, vn);
                if vmaxvq_u16(eq) != 0 {
                    return Some(i + first_nonzero_u16(eq));
                }
                i += 8;
            }
            if i < units {
                let tail = units - 8;
                let v = vreinterpretq_u16_u8(vld1q_u8(ptr.add(tail * 2)));
                let eq = vceqq_u16(v, vn);
                if vmaxvq_u16(eq) != 0 {
                    return Some(tail + first_nonzero_u16(eq));
                }
            }
            None
        }
    }

    #[inline]
    pub(crate) unsafe fn find_u16_line_term_neon(ptr: *const u8, units: usize) -> Option<usize> {
        debug_assert!(units >= 8);
        unsafe {
            let v_lf = vdupq_n_u16(0x000A);
            let v_cr = vdupq_n_u16(0x000D);
            let v_ls = vdupq_n_u16(0x2028);
            let v_ps = vdupq_n_u16(0x2029);
            let mut i = 0;
            while i + 8 <= units {
                let v = vreinterpretq_u16_u8(vld1q_u8(ptr.add(i * 2)));
                let m1 = vorrq_u16(vceqq_u16(v, v_lf), vceqq_u16(v, v_cr));
                let m2 = vorrq_u16(vceqq_u16(v, v_ls), vceqq_u16(v, v_ps));
                let any = vorrq_u16(m1, m2);
                if vmaxvq_u16(any) != 0 {
                    return Some(i + first_nonzero_u16(any));
                }
                i += 8;
            }
            if i < units {
                let tail = units - 8;
                let v = vreinterpretq_u16_u8(vld1q_u8(ptr.add(tail * 2)));
                let m1 = vorrq_u16(vceqq_u16(v, v_lf), vceqq_u16(v, v_cr));
                let m2 = vorrq_u16(vceqq_u16(v, v_ls), vceqq_u16(v, v_ps));
                let any = vorrq_u16(m1, m2);
                if vmaxvq_u16(any) != 0 {
                    return Some(tail + first_nonzero_u16(any));
                }
            }
            None
        }
    }
    #[inline]
    pub(crate) unsafe fn equal_u8_u16_le_neon(one: &[u8], two_le: &[u8]) -> bool {
        let len = one.len();
        debug_assert_eq!(two_le.len(), len * 2);
        unsafe {
            let p1 = one.as_ptr();
            let p2 = two_le.as_ptr();
            let mut i = 0;
            while i + 16 <= len {
                let b = vld1q_u8(p1.add(i));
                let lo = vmovl_u8(vget_low_u8(b));
                let hi = vmovl_u8(vget_high_u8(b));
                let u_lo = vreinterpretq_u16_u8(vld1q_u8(p2.add(i * 2)));
                let u_hi = vreinterpretq_u16_u8(vld1q_u8(p2.add(i * 2 + 16)));
                let eq = vandq_u16(vceqq_u16(lo, u_lo), vceqq_u16(hi, u_hi));
                if vminvq_u16(eq) != 0xFFFF {
                    return false;
                }
                i += 16;
            }
            if i < len {
                let tail = len - 16;
                let b = vld1q_u8(p1.add(tail));
                let lo = vmovl_u8(vget_low_u8(b));
                let hi = vmovl_u8(vget_high_u8(b));
                let u_lo = vreinterpretq_u16_u8(vld1q_u8(p2.add(tail * 2)));
                let u_hi = vreinterpretq_u16_u8(vld1q_u8(p2.add(tail * 2 + 16)));
                let eq = vandq_u16(vceqq_u16(lo, u_lo), vceqq_u16(hi, u_hi));
                if vminvq_u16(eq) != 0xFFFF {
                    return false;
                }
            }
            true
        }
    }
}

// ---------------------------------------------------------------------------
// Public dispatch API
// ---------------------------------------------------------------------------

/// Find the index of the first byte in `bytes` that is `< 0x20`, `b'"'`, or `b'\\'`.
/// Returns `bytes.len()` if no such byte is present.
#[inline]
pub fn find_json_special(bytes: &[u8]) -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        if bytes.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            return unsafe { x86::find_json_special_avx2(bytes) };
        }
        unsafe { x86::find_json_special_sse2(bytes) }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        unsafe { neon::find_json_special_neon(bytes) }
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )))]
    {
        find_json_special_swar(bytes)
    }
}

/// Vectorized check that no byte in `bytes` has bit 7 (`0x80`) set.
#[inline]
pub fn is_ascii_simd(bytes: &[u8]) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        if bytes.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            return unsafe { x86::is_ascii_avx2(bytes) };
        }
        unsafe { x86::is_ascii_sse2(bytes) }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        unsafe { neon::is_ascii_neon(bytes) }
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )))]
    {
        is_ascii_swar(bytes)
    }
}

/// Vectorized `memchr`: returns the first index in `haystack` equal to `needle`.
#[inline]
pub fn find_byte_simd(haystack: &[u8], needle: u8) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    {
        if haystack.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            return unsafe { x86::find_byte_avx2(haystack, needle) };
        }
        unsafe { x86::find_byte_sse2(haystack, needle) }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        unsafe { neon::find_byte_neon(haystack, needle) }
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )))]
    {
        find_byte_swar(haystack, needle)
    }
}

/// Vectorized two-byte search: returns the first index in `haystack` equal to `b1` or `b2`.
#[inline]
pub fn find_byte2_simd(haystack: &[u8], b1: u8, b2: u8) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    {
        if haystack.len() >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            return unsafe { x86::find_byte2_avx2(haystack, b1, b2) };
        }
        unsafe { x86::find_byte2_sse2(haystack, b1, b2) }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        unsafe { neon::find_byte2_neon(haystack, b1, b2) }
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )))]
    {
        find_byte2_swar(haystack, b1, b2)
    }
}

/// Vectorized 16-bit code-unit search: returns the first index in `haystack` equal to `needle`.
#[inline]
pub fn find_u16_simd(haystack: &[u16], needle: u16) -> Option<usize> {
    let units = haystack.len();
    #[cfg(target_arch = "x86_64")]
    {
        if units >= 16 && std::arch::is_x86_feature_detected!("avx2") {
            return unsafe {
                x86::find_u16_ptr_avx2(haystack.as_ptr() as *const u8, units, needle)
            };
        }
        if units >= 8 {
            return unsafe {
                x86::find_u16_ptr_sse2(haystack.as_ptr() as *const u8, units, needle)
            };
        }
        find_u16_swar(haystack, needle)
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if units >= 8 {
            return unsafe {
                neon::find_u16_ptr_neon(haystack.as_ptr() as *const u8, units, needle)
            };
        }
        find_u16_swar(haystack, needle)
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )))]
    {
        find_u16_swar(haystack, needle)
    }
}

/// Vectorized search for little-endian `u16` `needle` inside raw UTF-16LE `bytes`.
/// Returns the `u16` code-unit index (`0..bytes.len() / 2`).
#[inline]
pub fn find_u16_le_bytes_simd(bytes: &[u8], needle: u16) -> Option<usize> {
    let units = bytes.len() / 2;
    #[cfg(target_arch = "x86_64")]
    {
        if units >= 16 && std::arch::is_x86_feature_detected!("avx2") {
            return unsafe { x86::find_u16_ptr_avx2(bytes.as_ptr(), units, needle) };
        }
        if units >= 8 {
            return unsafe { x86::find_u16_ptr_sse2(bytes.as_ptr(), units, needle) };
        }
        find_u16_le_bytes_swar(bytes, needle)
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if units >= 8 {
            return unsafe { neon::find_u16_ptr_neon(bytes.as_ptr(), units, needle) };
        }
        find_u16_le_bytes_swar(bytes, needle)
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )))]
    {
        find_u16_le_bytes_swar(bytes, needle)
    }
}

/// Vectorized search for ES2024 UTF-16 line terminators (`\n`, `\r`, U+2028, U+2029)
/// inside raw UTF-16LE `bytes`. Returns the `u16` code-unit index.
#[inline]
pub fn find_u16_line_term_le_bytes_simd(bytes: &[u8]) -> Option<usize> {
    let units = bytes.len() / 2;
    #[cfg(target_arch = "x86_64")]
    {
        if units >= 16 && std::arch::is_x86_feature_detected!("avx2") {
            return unsafe { x86::find_u16_line_term_avx2(bytes.as_ptr(), units) };
        }
        if units >= 8 {
            return unsafe { x86::find_u16_line_term_sse2(bytes.as_ptr(), units) };
        }
        find_u16_line_term_le_bytes_scalar(bytes)
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if units >= 8 {
            return unsafe { neon::find_u16_line_term_neon(bytes.as_ptr(), units) };
        }
        find_u16_line_term_le_bytes_scalar(bytes)
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )))]
    {
        find_u16_line_term_le_bytes_scalar(bytes)
    }
}

/// Vectorized cross-width equality between a 1-byte Latin-1/ASCII slice `one`
/// and a little-endian UTF-16 byte slice `two_le` (`two_le.len() == one.len() * 2`).
#[inline]
pub fn equal_u8_u16_le_simd(one: &[u8], two_le: &[u8]) -> bool {
    if two_le.len() != one.len() * 2 {
        return false;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if one.len() >= 16 {
            return unsafe { x86::equal_u8_u16_le_sse2(one, two_le) };
        }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if one.len() >= 16 {
            return unsafe { neon::equal_u8_u16_le_neon(one, two_le) };
        }
    }
    for (i, &b) in one.iter().enumerate() {
        let u = u16::from_le_bytes([two_le[i * 2], two_le[i * 2 + 1]]);
        if (b as u16) != u {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// ECMAScript ToInt32 (ARMv8.3-A FEAT_JSCVT `fjcvtzs` + fast int64 fallback)
// ---------------------------------------------------------------------------

/// Reports whether the running CPU supports ARMv8.3-A `FEAT_JSCVT` (`FJCVTZS`).
///
/// Always `true` on Apple Silicon macOS (`aarch64-apple-darwin`) and A12+ iOS /
/// ARMv8.3-A+ Android; `false` on ARMv8.0/8.2 Android devices (e.g. Pixel 5, Note 9)
/// and non-AArch64 targets.
#[inline]
pub fn has_hw_jscvt() -> bool {
    #[cfg(all(target_arch = "aarch64", target_feature = "jsconv"))]
    {
        true
    }
    #[cfg(all(target_arch = "aarch64", not(target_feature = "jsconv")))]
    {
        std::arch::is_aarch64_feature_detected!("jsconv")
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        false
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "jsconv")]
#[inline]
unsafe fn to_int32_fjcvtzs(n: f64) -> i32 {
    let out: i32;
    unsafe {
        core::arch::asm!(
            "fjcvtzs {out:w}, {n:d}",
            out = out(reg) out,
            n = in(vreg) n,
            options(pure, nomem, nostack),
        );
    }
    out
}

#[cfg(not(all(target_arch = "aarch64", target_feature = "jsconv")))]
#[cold]
#[inline(never)]
fn to_int32_slow(n: f64) -> i32 {
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("jsconv") {
            return unsafe { to_int32_fjcvtzs(n) };
        }
    }
    // For !finite or |n| >= 2^84, the IEEE-754 mantissa LSB is >= 2^32, so trunc(n) mod 2^32 == 0.
    if !n.is_finite() || n.abs() >= 19_342_813_113_834_066_795_298_816.0 {
        return 0;
    }
    let t = n.trunc();
    let m = t.rem_euclid(4_294_967_296.0);
    (m as u32) as i32
}

/// Exact ECMAScript `ToInt32(n)`.
///
/// - On Apple Silicon / ARMv8.3-A+ (`target_feature = "jsconv"`): single `fjcvtzs` instruction.
/// - On x86-64 and ARMv8.0/8.2 Android/iOS: single range-guarded `fcvtzs`/`cvttsd2si` (`i64` cast)
///   for all finite `|n| < 2^63` (zero `fmod`/`rem_euclid` calls), with runtime-detected `fjcvtzs`
///   or exact `rem_euclid` fallback only for `|n| >= 2^63` or non-finite values.
#[inline(always)]
pub fn to_int32(n: f64) -> i32 {
    #[cfg(all(target_arch = "aarch64", target_feature = "jsconv"))]
    {
        unsafe { to_int32_fjcvtzs(n) }
    }
    #[cfg(not(all(target_arch = "aarch64", target_feature = "jsconv")))]
    {
        if n.abs() < 9_223_372_036_854_775_808.0 {
            return (n as i64) as i32;
        }
        to_int32_slow(n)
    }
}

#[cfg(test)]
#[path = "simd_tests.rs"]
mod tests;
