use crate::*;
pub(crate) const FRAME_MAGIC: &[u8; 4] = b"EGPU";
pub(crate) const FRAME_VERSION: u32 = 5;
const LIVE: u32 = 1 << 31;

/// A malformed wire record; the context names the field type to repair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError(pub &'static str);
pub(crate) struct Reader<'a>(pub &'a [u8]);
impl Reader<'_> {
    pub(crate) fn take(&mut self, n: usize) -> Result<&[u8], DecodeError> {
        let part = self.0.get(..n).ok_or(DecodeError("truncated field"))?;
        self.0 = &self.0[n..];
        Ok(part)
    }
}
pub(crate) trait Wire: Sized {
    fn put(&self, out: &mut Vec<u8>);
    fn get(input: &mut Reader<'_>) -> Result<Self, DecodeError>;
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn examples_for(browser: bool) -> Vec<Self>;
    #[cfg(test)]
    fn examples() -> Vec<Self> {
        Self::examples_for(false)
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn schema() -> String;
}
macro_rules! number {
    ($($t:ty),*) => {$ (
        impl Wire for $t {
            fn put(&self, out: &mut Vec<u8>) { out.extend(self.to_le_bytes()); }
            fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
                Ok(Self::from_le_bytes(r.take(size_of::<Self>())?.try_into().map_err(|_| DecodeError("number"))?))
            }
            #[cfg(any(test, not(target_arch = "wasm32")))]
            fn examples_for(_browser: bool) -> Vec<Self> { vec![0, 1, Self::MAX] }
            #[cfg(any(test, not(target_arch = "wasm32")))]
            fn schema() -> String { format!("{:?}", stringify!($t)) }
        }
    )*};
}
number!(u8, u32, i32, u64);
impl Wire for bool {
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn schema() -> String {
        "\"bool\"".into()
    }
    fn put(&self, out: &mut Vec<u8>) {
        u8::from(*self).put(out);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match u8::get(r)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError("bool")),
        }
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn examples_for(_browser: bool) -> Vec<Self> {
        vec![false, true]
    }
}
impl<T: Wire> Wire for Vec<T> {
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn schema() -> String {
        format!("{{\"vec\":{}}}", T::schema())
    }
    fn put(&self, out: &mut Vec<u8>) {
        (self.len() as u64).put(out);
        for value in self {
            value.put(out);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let n = usize::try_from(u64::get(r)?).map_err(|_| DecodeError("length overflow"))?;
        if n > r.0.len() {
            return Err(DecodeError("length exceeds input"));
        }
        (0..n).map(|_| T::get(r)).collect()
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn examples_for(_browser: bool) -> Vec<Self> {
        vec![vec![], T::examples_for(_browser)]
    }
}
impl<T: Wire> Wire for Option<T> {
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn schema() -> String {
        format!("{{\"option\":{}}}", T::schema())
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.is_some().put(out);
        if let Some(v) = self {
            v.put(out);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        if bool::get(r)? {
            Ok(Some(T::get(r)?))
        } else {
            Ok(None)
        }
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn examples_for(_browser: bool) -> Vec<Self> {
        std::iter::once(None)
            .chain(T::examples_for(_browser).into_iter().map(Some))
            .collect()
    }
}
impl<T: Wire, const N: usize> Wire for [T; N] {
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn schema() -> String {
        format!("{{\"array\":[{},{}]}}", N, T::schema())
    }
    fn put(&self, out: &mut Vec<u8>) {
        for v in self {
            v.put(out);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        (0..N)
            .map(|_| T::get(r))
            .collect::<Result<Vec<_>, _>>()?
            .try_into()
            .map_err(|_| DecodeError("array"))
    }
    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn examples_for(_browser: bool) -> Vec<Self> {
        let mut out = vec![std::array::from_fn(|_| T::examples_for(_browser).remove(0))];
        for field in 0..N {
            for value in 0..T::examples_for(_browser).len() {
                out.push(std::array::from_fn(|i| {
                    T::examples_for(_browser).swap_remove(if i == field { value } else { 0 })
                }));
            }
        }
        out
    }
}
macro_rules! record {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[doc = concat!(stringify!($name), " is a wire record; invalid uses are refused by validate.")]
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct $name { $(pub $field: $ty),* }
        impl crate::wire::Wire for $name {
            #[cfg(any(test, not(target_arch = "wasm32")))]
            fn schema() -> String {
                format!("{{\"record\":[{}]}}", [$(format!("[{:?},{}]", stringify!($field), <$ty as crate::wire::Wire>::schema())),*].join(","))
            }
            fn put(&self, out: &mut Vec<u8>) { let Self { $($field),* } = self; $($field.put(out);)* }
            fn get(r: &mut crate::wire::Reader<'_>) -> Result<Self, DecodeError> { Ok(Self { $($field: <$ty as crate::wire::Wire>::get(r)?),* }) }
            #[cfg(any(test, not(target_arch = "wasm32")))]
            fn examples_for(_browser: bool) -> Vec<Self> {
                let base = Self { $($field: <$ty as crate::wire::Wire>::examples_for(_browser).remove(0)),* };
                let mut all = vec![base.clone()];
                $(for value in <$ty as crate::wire::Wire>::examples_for(_browser) { let mut next = base.clone(); next.$field = value; all.push(next); })*
                all
            }
        }
    };
}
#[cfg(any(test, not(target_arch = "wasm32")))]
macro_rules! variant_cases {
    ($out:ident, $name:ident, $variant:ident, $browser:ident, [$($field:ident:$ty:ty),*];) => {};
    ($out:ident, $name:ident, $variant:ident, $browser:ident, [$($field:ident:$ty:ty),*]; $next:ident:$next_ty:ty $(,$rest:ident:$rest_ty:ty)*) => {
        for value in <$next_ty as crate::wire::Wire>::examples_for($browser) {
            $(let $field=<$ty as crate::wire::Wire>::examples_for($browser).remove(0); let _=&$field;)*
            let $next=value;
            $out.push($name::$variant($($field),*));
        }
        crate::wire::variant_cases!($out,$name,$variant,$browser,[$($field:$ty),*];$($rest:$rest_ty),*);
    };
}
#[cfg(any(test, not(target_arch = "wasm32")))]
macro_rules! named_cases {
    ($out:ident, $name:ident, $variant:ident, $browser:ident, [$($field:ident:$ty:ty),*];) => {};
    ($out:ident, $name:ident, $variant:ident, $browser:ident, [$($field:ident:$ty:ty),*]; $next:ident:$next_ty:ty $(,$rest:ident:$rest_ty:ty)*) => {
        for value in <$next_ty as crate::wire::Wire>::examples_for($browser) {
            $(let $field=<$ty as crate::wire::Wire>::examples_for($browser).remove(0); let _=&$field;)*
            let $next=value;
            $out.push($name::$variant {$($field),*});
        }
        crate::wire::named_cases!($out,$name,$variant,$browser,[$($field:$ty),*];$($rest:$rest_ty),*);
    };
}
macro_rules! variants {
    (@ignore $field:ident) => { _ };
    (@web [] $entry:expr) => { Some($entry) };
    (@web [$target:literal] $entry:expr) => { None };
    (@include [] $browser:ident) => { true };
    (@include [$target:literal] $browser:ident) => { !$browser };
    ($(#[doc = $doc:literal])* $name:ident { $($(#[native_only = $target:literal])? $variant:ident $(($($field:ident : $ty:ty),*))? $({$($key:ident : $kind:ty),*})? = $tag:literal),* $(,)? }) => {
        $(#[doc = $doc])*
        #[doc = concat!(stringify!($name), " is a closed wire choice; unknown tags are refused by decode.")]
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub enum $name { $($(#[cfg(not(target_arch = $target))])? $variant $(($($ty),*))? $({$($key:$kind),*})?),* }
        impl crate::wire::Wire for $name {
            #[cfg(any(test, not(target_arch = "wasm32")))]
            fn schema() -> String {
                format!("{{\"variants\":[{}]}}", [$(crate::wire::variants!(@web [$($target)?] {
                    let fields: Vec<String> = vec![$($(format!("[{:?},{}]", stringify!($field), <$ty as crate::wire::Wire>::schema())),*)? $($(format!("[{:?},{}]", stringify!($key), <$kind as crate::wire::Wire>::schema())),*)?];
                    format!("[{}, {:?}, [{}]]", $tag, stringify!($variant), fields.join(","))
                })),*].into_iter().flatten().collect::<Vec<_>>().join(","))
            }
            fn put(&self, out: &mut Vec<u8>) {
                let tag: u32 = match self { $($(#[cfg(not(target_arch = $target))])? Self::$variant $(( $(crate::wire::variants!(@ignore $field)),* ))? $({$($key: _),*})? => $tag),* };
                tag.put(out);
                match self { $($(#[cfg(not(target_arch = $target))])? Self::$variant $(($($field),*))? $({$($key),*})? => { $($($field.put(out);)*)? $($($key.put(out);)*)? }),* }
            }
            fn get(r: &mut crate::wire::Reader<'_>) -> Result<Self, DecodeError> {
                match <u32 as crate::wire::Wire>::get(r)? { $($(#[cfg(not(target_arch = $target))])? $tag => Ok(Self::$variant $(( $(<$ty as crate::wire::Wire>::get(r)?),* ))? $({$($key:<$kind as crate::wire::Wire>::get(r)?),*})?)),*, _ => Err(DecodeError(stringify!($name))) }
            }
            #[cfg(any(test, not(target_arch = "wasm32")))]
            fn examples_for(_browser: bool) -> Vec<Self> {
                let mut all = Vec::new();
                $(
                    $(#[cfg(not(target_arch = $target))])?
                    if crate::wire::variants!(@include [$($target)?] _browser) {
                        all.push(Self::$variant $(($(<$ty as crate::wire::Wire>::examples_for(_browser).remove(0)),*))? $({$($key:<$kind as crate::wire::Wire>::examples_for(_browser).remove(0)),*})?);
                    }
                )*
                $(
                    $(#[cfg(not(target_arch = $target))])?
                    if crate::wire::variants!(@include [$($target)?] _browser) {
                        $(crate::wire::variant_cases!(all,Self,$variant,_browser,[$($field:$ty),*];$($field:$ty),*);)?
                        $(crate::wire::named_cases!(all,Self,$variant,_browser,[$($key:$kind),*];$($key:$kind),*);)?
                    }
                )*
                all
            }
        }
    };
}
#[cfg(any(test, not(target_arch = "wasm32")))]
pub(crate) use {named_cases, variant_cases};
pub(crate) use {record, variants};

/// Encodes every bit, including floating point payloads; schema version is five.
pub fn encode(frame: &Frame) -> Vec<u8> {
    encode_inner(
        frame,
        #[cfg(test)]
        0,
    )
}
pub(crate) fn encode_inner(frame: &Frame, #[cfg(test)] fault: u8) -> Vec<u8> {
    #[cfg(test)]
    let mutated;
    #[cfg(test)]
    let frame = if fault != 0 {
        mutated = Frame {
            commands: if fault == 1 {
                vec![]
            } else {
                frame.commands.clone()
            },
            bytes: if fault == 2 {
                vec![]
            } else {
                frame.bytes.clone()
            },
        };
        &mutated
    } else {
        frame
    };
    let mut out = Vec::new();
    encode_into(
        frame,
        &mut out,
        false,
        #[cfg(all(test, debug_assertions))]
        false,
    );
    out
}

fn encode_into(
    frame: &Frame,
    out: &mut Vec<u8>,
    live: bool,
    #[cfg(all(test, debug_assertions))] excess: bool,
) -> usize {
    out.clear();
    out.extend_from_slice(FRAME_MAGIC);
    (FRAME_VERSION | if live { LIVE } else { 0 }).put(out);
    frame.commands.put(out);
    (frame.bytes.len() as u64).put(out);
    let headers = out.len();
    out.reserve(frame.bytes.len() + size_of::<u64>());
    out.extend_from_slice(&frame.bytes);
    let checked = if live { headers } else { out.len() };
    #[cfg(all(test, debug_assertions))]
    let scanned = if live && excess { out.len() } else { checked };
    #[cfg(not(all(test, debug_assertions)))]
    let scanned = checked;
    #[cfg(debug_assertions)]
    let mut visited = 0;
    checksum_evaluated(
        &out[..scanned],
        #[cfg(debug_assertions)]
        &mut visited,
    )
    .put(out);
    #[cfg(debug_assertions)]
    return visited;
    #[cfg(not(debug_assertions))]
    return checked;
}
/// Refuses unknown versions, tags, overflow, truncation and trailing bytes.
pub fn decode(bytes: &[u8]) -> Result<Frame, DecodeError> {
    let end = bytes
        .len()
        .checked_sub(8)
        .ok_or(DecodeError("truncated checksum"))?;
    let mut footer = Reader(&bytes[end..]);
    if u64::get(&mut footer)? != checksum(&bytes[..end]) {
        return Err(DecodeError("checksum mismatch"));
    }
    let mut r = Reader(&bytes[..end]);
    if r.take(4)? != FRAME_MAGIC || u32::get(&mut r)? != FRAME_VERSION {
        return Err(DecodeError("magic or version"));
    }
    let frame = Frame::get(&mut r)?;
    if !r.0.is_empty() {
        return Err(DecodeError("trailing bytes"));
    }
    Ok(frame)
}
pub(crate) fn checksum(bytes: &[u8]) -> u64 {
    checksum_evaluated(
        bytes,
        #[cfg(debug_assertions)]
        &mut 0,
    )
}
fn checksum_evaluated(bytes: &[u8], #[cfg(debug_assertions)] visited: &mut usize) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |sum, byte| {
        #[cfg(debug_assertions)]
        {
            *visited += 1;
        }
        (sum ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

impl Frame {
    /// Encodes an immediate handoff within one worker's memory, reusing `out`.
    /// The high version bit marks a checksum of commands and lengths only.
    /// The arena is copied once as a slice. Use `encode` for a recording or transfer.
    pub fn encode_live(&self, out: &mut Vec<u8>) {
        encode_into(
            self,
            out,
            true,
            #[cfg(all(test, debug_assertions))]
            false,
        );
    }

    /// Reads a local handoff, refusing malformed commands, lengths and headers.
    /// Payload corruption is outside this checksum; transported data uses `decode`.
    pub fn decode_live(bytes: &[u8]) -> Result<Self, DecodeError> {
        let end = bytes
            .len()
            .checked_sub(8)
            .ok_or(DecodeError("truncated checksum"))?;
        let mut r = Reader(&bytes[..end]);
        if r.take(4)? != FRAME_MAGIC || u32::get(&mut r)? != FRAME_VERSION | LIVE {
            return Err(DecodeError("magic or version"));
        }
        let commands = Vec::<Command>::get(&mut r)?;
        let n = usize::try_from(u64::get(&mut r)?).map_err(|_| DecodeError("length overflow"))?;
        let headers = end - r.0.len();
        let arena = r.take(n)?.to_vec();
        if !r.0.is_empty() {
            return Err(DecodeError("trailing bytes"));
        }
        if u64::get(&mut Reader(&bytes[end..]))? != checksum(&bytes[..headers]) {
            return Err(DecodeError("checksum mismatch"));
        }
        let frame = Frame {
            commands,
            bytes: arena,
        };
        let check = |range| {
            crate::validate::arena(&frame, range)
                .map(|_| ())
                .map_err(|_| {
                    DecodeError("byte range outside arena; append bytes before naming them")
                })
        };
        for command in &frame.commands {
            match command {
                Command::WriteBuffer { bytes, .. }
                | Command::WriteTexture(_, _, bytes, _, _)
                | Command::WriteTextureMip(_, _, bytes, _, _, _)
                | Command::CreateShaderModule(_, bytes, _) => check(*bytes)?,
                Command::CreateRenderPipeline(_, desc) => {
                    check(desc.vertex_entry)?;
                    if let Some(range) = desc.fragment_entry {
                        check(range)?;
                    }
                }
                Command::CreateComputePipeline(_, desc) => {
                    check(desc.entry)?;
                }
                _ => {}
            }
        }
        Ok(frame)
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    fn local(frame: &Frame) -> Vec<u8> {
        let mut out = vec![];
        frame.encode_live(&mut out);
        out
    }

    #[test]
    fn seeded_late_checksum_grows_a_large_frame() {
        let frame = Frame {
            commands: vec![Command::EndRenderPass],
            bytes: vec![7; 64 * 1024 + 37],
        };
        let mut live = local(&frame);
        let recorded = encode(&frame);
        for wire in [&live, &recorded] {
            // Reproduce filling the allocation with the arena, then adding the checksum.
            let (body, footer) = wire.split_at(wire.len() - size_of::<u64>());
            let mut late = body.to_vec();
            late.extend_from_slice(footer);
            assert_eq!(&late, wire);
            assert!(wire.capacity() < late.capacity(), "checksum grew the frame");
        }
        assert_eq!(decode(&recorded).unwrap(), frame);
        let allocation = (live.as_ptr(), live.capacity());
        frame.encode_live(&mut live);
        assert_eq!((live.as_ptr(), live.capacity()), allocation);
        assert_eq!(Frame::decode_live(&live).unwrap(), frame);
    }

    fn ranges(command: &mut Command) -> Vec<&mut ByteRange> {
        match command {
            Command::WriteBuffer { bytes, .. }
            | Command::WriteTexture(_, _, bytes, _, _)
            | Command::WriteTextureMip(_, _, bytes, _, _, _)
            | Command::CreateShaderModule(_, bytes, _) => vec![bytes],
            Command::CreateRenderPipeline(_, desc) => {
                let mut ranges = vec![&mut desc.vertex_entry];
                ranges.extend(desc.fragment_entry.as_mut());
                ranges
            }
            Command::CreateComputePipeline(_, desc) => vec![&mut desc.entry],
            _ => vec![],
        }
    }

    #[test]
    fn live_commands_and_arena_equal_every_recorded_case() {
        for mut command in Command::examples() {
            let valid = ranges(&mut command)
                .iter()
                .all(|r| r.offset <= 3 && r.length <= 3 - r.offset);
            let frame = Frame {
                commands: vec![command],
                bytes: vec![0, 1, 255],
            };
            let mut bytes = local(&frame);
            let decoded = Frame::decode_live(&bytes);
            if valid {
                assert_eq!(decoded.unwrap(), frame);
            } else {
                assert!(
                    decoded.is_err(),
                    "recorded corpus has an out-of-arena range"
                );
            }
            assert!(decode(&bytes).is_err(), "a live handoff is not a recording");
            bytes[4..8].copy_from_slice(&FRAME_VERSION.to_le_bytes());
            let end = bytes.len() - 8;
            let sum = checksum(&bytes[..end]);
            bytes[end..].copy_from_slice(&sum.to_le_bytes());
            assert_eq!(bytes, encode(&frame), "only the mark and checksum differ");
        }
    }

    #[test]
    fn live_headers_lengths_tags_and_truncations_are_checked() {
        let frame = Frame {
            commands: vec![Command::EndRenderPass],
            bytes: vec![1; 64],
        };
        let bytes = local(&frame);
        for end in 0..bytes.len() {
            assert!(Frame::decode_live(&bytes[..end]).is_err());
        }
        for at in 0..28 {
            let mut bad = bytes.clone();
            bad[at] ^= 1;
            assert!(Frame::decode_live(&bad).is_err());
        }
        let mut bad = bytes.clone();
        bad[20..28].copy_from_slice(&65u64.to_le_bytes());
        let sum = checksum(&bad[..28]);
        bad[92..].copy_from_slice(&sum.to_le_bytes());
        assert!(
            Frame::decode_live(&bad).is_err(),
            "payload length past input"
        );
        let mut changed = bytes;
        changed[28] ^= 1;
        assert!(
            Frame::decode_live(&changed).is_ok(),
            "live payload is not checksummed"
        );
        assert!(decode(&changed).is_err(), "transport refuses the live mark");
    }

    #[test]
    #[cfg(debug_assertions)]
    fn live_checksum_work_is_commands_and_lengths_only() {
        // One payload-free command: 8-byte identity, count, tag, arena length.
        let bound = 28;
        for size in [8_000, 64_000] {
            let frame = Frame {
                commands: vec![Command::EndRenderPass],
                bytes: vec![7; size],
            };
            let mut out = vec![];
            let checked = encode_into(&frame, &mut out, true, false);
            assert_eq!(checked, bound);
            assert_eq!(out.len(), bound + size + 8);
            let excess = encode_into(&frame, &mut out, true, true);
            assert!(excess > bound, "whole-payload checksum seed is refused");
            println!("payload={size} visited={checked} bound={bound} seeded={excess}");
        }
    }

    #[test]
    fn live_hostile_command_ranges_are_refused() {
        let mut cases = 0;
        for mut command in Command::examples() {
            let count = ranges(&mut command).len();
            for range in ranges(&mut command) {
                *range = ByteRange {
                    offset: 64,
                    length: 0,
                };
            }
            let frame = Frame {
                commands: vec![command],
                bytes: vec![0; 64],
            };
            assert_eq!(Frame::decode_live(&local(&frame)).unwrap(), frame);
            for index in 0..count {
                for (offset, length) in [(0, 65), (65, 0), (64, 1), (u32::MAX, 1), (1, u32::MAX)] {
                    let mut bad = frame.clone();
                    *ranges(&mut bad.commands[0])[index] = ByteRange { offset, length };
                    assert!(
                        Frame::decode_live(&local(&bad)).is_err(),
                        "hostile command range: {:?}",
                        bad.commands
                    );
                    cases += 1;
                }
            }
        }
        assert!(cases > 10);
        println!("hostile command ranges refused={cases}");
    }
}
