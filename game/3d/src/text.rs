//! Shader text as a page carries it: each line of the source without its
//! comment and the spaces around it, and no empty line. The source keeps its
//! comments; a page pays for none of them.

/// Copies `text` as kept into `out` while it fits; the bytes kept.
#[cfg(any(not(exact_baked_shaders), test))]
const fn keep(text: &[u8], out: &mut [u8]) -> usize {
    let (mut at, mut n) = (0, 0);
    while at < text.len() {
        let mut end = at;
        while end < text.len() && text[end] != b'\n' {
            end += 1;
        }
        let mut code = at;
        while code < end && !(text[code] == b'/' && code + 1 < end && text[code + 1] == b'/') {
            code += 1;
        }
        let (mut first, mut last) = (at, code);
        while first < last && text[first] == b' ' {
            first += 1;
        }
        while last > first && text[last - 1] == b' ' {
            last -= 1;
        }
        if first < last {
            while first < last {
                if n < out.len() {
                    out[n] = text[first];
                }
                (n, first) = (n + 1, first + 1);
            }
            if n < out.len() {
                out[n] = b'\n';
            }
            n += 1;
        }
        at = end + 1;
    }
    n
}

/// How many bytes of `text` are kept.
#[cfg(any(not(exact_baked_shaders), test))]
pub(crate) const fn kept_len(text: &str) -> usize {
    keep(text.as_bytes(), &mut [])
}

/// `text` as kept, in its `kept_len` bytes.
#[cfg(any(not(exact_baked_shaders), test))]
pub(crate) const fn kept<const N: usize>(text: &str) -> [u8; N] {
    let mut out = [0; N];
    keep(text.as_bytes(), &mut out);
    out
}

/// A shader source file of this directory as kept, as a constant `&str`.
#[cfg(not(exact_baked_shaders))]
macro_rules! shader {
    ($path:literal) => {{
        const SOURCE: &str = include_str!($path);
        const BYTES: [u8; crate::text::kept_len(SOURCE)] = crate::text::kept(SOURCE);
        match core::str::from_utf8(&BYTES) {
            Ok(text) => text,
            Err(_) => panic!("a shader's text is UTF-8"),
        }
    }};
}
#[cfg(exact_baked_shaders)]
macro_rules! shader {
    ($path:literal) => {
        ""
    };
}
pub(crate) use shader;

#[cfg(not(exact_baked_shaders))]
pub(crate) fn baked_or(build: impl FnOnce() -> String) -> String {
    build()
}

#[cfg(exact_baked_shaders)]
pub(crate) fn baked_or(_build: impl FnOnce() -> String) -> String {
    String::new()
}
