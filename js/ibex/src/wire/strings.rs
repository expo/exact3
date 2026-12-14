use super::{ReplyDecodeErr, ReplyWriter, RuntimeFault, MAX_COUNT};

impl ReplyWriter {
    fn reserve_string(&mut self, len: usize) -> Result<(), ReplyDecodeErr> {
        if len > MAX_COUNT {
            return Err(ReplyDecodeErr::Fault(RuntimeFault::MemoryLimitExceeded {
                limit_bytes: self.limit_bytes,
            }));
        }
        self.make_room(5 + len)
    }

    pub(super) fn write_latin1(&mut self, bytes: &[u8]) -> Result<(), ReplyDecodeErr> {
        let ascii = bytes.is_ascii();
        let extra = if ascii {
            0
        } else {
            bytes.iter().filter(|&&b| b >= 128).count()
        };
        let len = bytes.len().saturating_add(extra);
        self.reserve_string(len)?;
        self.out.push(2);
        self.out.extend_from_slice(&(len as u32).to_le_bytes());
        if ascii {
            self.out.extend_from_slice(bytes);
        } else {
            append_chars(bytes.iter().copied().map(char::from), &mut self.out);
        }
        Ok(())
    }

    pub(super) fn write_utf16(&mut self, bytes: &[u8]) -> Result<(), ReplyDecodeErr> {
        let units = bytes.as_chunks::<2>().0;
        if units.len() > MAX_COUNT {
            return Err(ReplyDecodeErr::Fault(RuntimeFault::MemoryLimitExceeded {
                limit_bytes: self.limit_bytes,
            }));
        }
        let plain = units
            .as_chunks::<8>()
            .0
            .iter()
            .filter(|chunk| ascii(chunk))
            .count()
            * 8;
        // One byte per known ASCII unit, at most three per other unit. Count
        // exactly if the upper bound would exclude a reply that might fit.
        let bound = units.len() + (units.len() - plain) * 2;
        let size = if bound > MAX_COUNT || self.check_additional(5 + bound).is_err() {
            decoded(units).map(char::len_utf8).sum()
        } else {
            bound
        };
        self.reserve_string(size)?;
        let start = self.out.len();
        self.out.extend_from_slice(&[2, 0, 0, 0, 0]);
        if plain * 2 >= units.len() {
            append_mostly_ascii(units, &mut self.out);
        } else {
            append_dense(units, &mut self.out);
        }
        let len = (self.out.len() - start - 5) as u32;
        self.out[start + 1..start + 5].copy_from_slice(&len.to_le_bytes());
        Ok(())
    }
}

fn decoded(units: &[[u8; 2]]) -> impl Iterator<Item = char> + '_ {
    char::decode_utf16(units.iter().copied().map(u16::from_le_bytes))
        .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER))
}

fn ascii(block: &[[u8; 2]; 8]) -> bool {
    let word = u128::from_le_bytes(block.as_flattened().try_into().unwrap());
    word & 0xff80_ff80_ff80_ff80_ff80_ff80_ff80_ff80 == 0
}

fn append_mostly_ascii(mut units: &[[u8; 2]], out: &mut Vec<u8>) {
    while !units.is_empty() {
        if let Some(block) = units.first_chunk::<8>() {
            if ascii(block) {
                out.extend_from_slice(&block.map(|v| v[0]));
                units = &units[8..];
                continue;
            }
        }
        let ch = decoded(units).next().unwrap();
        if ch.is_ascii() {
            out.push(ch as u8);
        } else {
            out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
        }
        units = &units[ch.len_utf16()..];
    }
}

fn append_dense(units: &[[u8; 2]], out: &mut Vec<u8>) {
    let mut start = 0;
    for (i, block) in units.as_chunks::<32>().0.iter().enumerate() {
        // U+0800 and above, excluding surrogates. Both boundaries are safe
        // for the ordinary decoder even when a pair straddles another block.
        if !block.iter().all(|&[_, hi]| hi >= 8 && hi & 0xf8 != 0xd8) {
            continue;
        }
        append_chars(decoded(&units[start..i * 32]), out);
        let mut buf = [[0; 3]; 32];
        for (&[lo, hi], dest) in block.iter().zip(&mut buf) {
            dest[0] = 0xe0 | (hi >> 4);
            dest[1] = 0x80 | ((hi & 15) << 2) | (lo >> 6);
            dest[2] = 0x80 | (lo & 63);
        }
        out.extend_from_slice(buf.as_flattened());
        start = (i + 1) * 32;
    }
    append_chars(decoded(&units[start..]), out);
}

fn append_chars(chars: impl Iterator<Item = char>, out: &mut Vec<u8>) {
    for ch in chars {
        // Keep the copies fixed-size even in text that alternates scripts.
        let mut buf = [0; 4];
        match ch.encode_utf8(&mut buf).len() {
            1 => out.push(buf[0]),
            2 => out.extend_from_slice(&buf[..2]),
            3 => out.extend_from_slice(&buf[..3]),
            _ => out.extend_from_slice(&buf),
        }
    }
}
