use alloc::{string::String, vec::Vec};
use core::iter::Peekable;
use exact_core::{
    codec::WireKind,
    keyed::Scalar,
    CoreFault::{self, MalformedRecord as Bad},
};

pub(super) struct Json<I: Iterator<Item = u8>> {
    input: Peekable<I>,
    token_limit: usize,
    #[cfg(debug_assertions)]
    pub bytes: u64,
    #[cfg(test)]
    pub peak_token_capacity: usize,
    #[cfg(test)]
    pub seed_input_sized_token: bool,
}
impl<I: Iterator<Item = u8>> Json<I> {
    pub fn new(input: I, token_limit: usize) -> Self {
        Self {
            input: input.peekable(),
            token_limit,
            #[cfg(debug_assertions)]
            bytes: 0,
            #[cfg(test)]
            peak_token_capacity: 0,
            #[cfg(test)]
            seed_input_sized_token: false,
        }
    }
    fn next(&mut self) -> Result<u8, CoreFault> {
        let b = self.input.next().ok_or(Bad)?;
        #[cfg(debug_assertions)]
        {
            self.bytes += 1;
        }
        Ok(b)
    }
    pub fn peek(&mut self) -> Option<u8> {
        self.input.peek().copied()
    }
    pub fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\r' | b'\n' | b'\t')) {
            self.input.next();
            #[cfg(debug_assertions)]
            {
                self.bytes += 1;
            }
        }
    }
    pub fn take(&mut self, b: u8) -> bool {
        self.space();
        if self.peek() == Some(b) {
            self.next().unwrap();
            true
        } else {
            false
        }
    }
    pub fn expect(&mut self, b: u8) -> Result<(), CoreFault> {
        self.take(b).then_some(()).ok_or(Bad)
    }
    fn literal(&mut self, tail: &[u8]) -> Result<(), CoreFault> {
        for &b in tail {
            if self.next()? != b {
                return Err(Bad);
            }
        }
        Ok(())
    }
    fn token_byte(&mut self, left: &mut usize) -> Result<u8, CoreFault> {
        *left = left.checked_sub(1).ok_or(CoreFault::BudgetExceeded)?;
        self.next()
    }
    fn hex(&mut self, left: &mut usize) -> Result<u16, CoreFault> {
        let mut n = 0;
        for _ in 0..4 {
            n = n * 16 + char::from(self.token_byte(left)?).to_digit(16).ok_or(Bad)? as u16;
        }
        Ok(n)
    }
    fn unicode_escape(&mut self, left: &mut usize) -> Result<char, CoreFault> {
        let high = self.hex(left)?;
        let cp = if (0xd800..0xdc00).contains(&high) {
            if self.token_byte(left)? != b'\\' || self.token_byte(left)? != b'u' {
                return Err(Bad);
            }
            let low = self.hex(left)?;
            if !(0xdc00..0xe000).contains(&low) {
                return Err(Bad);
            }
            0x10000 + (u32::from(high - 0xd800) << 10) + u32::from(low - 0xdc00)
        } else {
            high.into()
        };
        char::from_u32(cp).ok_or(Bad)
    }
    fn string(
        &mut self,
        mut emit: impl FnMut(&str) -> Result<(), CoreFault>,
    ) -> Result<(), CoreFault> {
        self.expect(b'"')?;
        let mut left = self.token_limit - 1;
        loop {
            let first = self.token_byte(&mut left)?;
            let mut bytes = [0; 4];
            match first {
                b'"' => return Ok(()),
                b'\\' => {
                    let ch = match self.token_byte(&mut left)? {
                        b @ (b'"' | b'/' | b'\\') => char::from(b),
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'b' => '\u{0008}',
                        b'f' => '\u{000c}',
                        b'u' => self.unicode_escape(&mut left)?,
                        _ => return Err(Bad),
                    };
                    emit(ch.encode_utf8(&mut bytes))?;
                }
                0..=31 => return Err(Bad),
                _ => {
                    let width = match first {
                        32..=127 => 1,
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf4 => 4,
                        _ => return Err(Bad),
                    };
                    bytes[0] = first;
                    for b in &mut bytes[1..width] {
                        *b = self.token_byte(&mut left)?;
                    }
                    emit(core::str::from_utf8(&bytes[..width]).map_err(|_| Bad)?)?;
                }
            }
        }
    }
    pub fn name(&mut self, names: &[&str], max: usize) -> Result<Option<usize>, CoreFault> {
        let mut name = String::new();
        let mut fits = true;
        let result = self.string(|part| {
            fits &= part.len() <= max - name.len();
            if fits {
                name.try_reserve(part.len())?;
                name.push_str(part);
            }
            Ok(())
        });
        #[cfg(test)]
        self.observe_token_capacity(name.capacity());
        result?;
        Ok(if fits {
            names.iter().position(|&n| n == name)
        } else {
            None
        })
    }
    fn string_bounded(&mut self, max: usize) -> Result<String, CoreFault> {
        let mut out = String::new();
        let result = self.string(|part| {
            if part.len() > max - out.len() {
                return Err(Bad);
            }
            out.try_reserve(part.len())?;
            out.push_str(part);
            Ok(())
        });
        #[cfg(test)]
        self.observe_token_capacity(out.capacity());
        result?;
        Ok(out)
    }
    fn digits(
        &mut self,
        left: &mut usize,
        mut digit: impl FnMut(u8) -> Result<(), CoreFault>,
    ) -> Result<(), CoreFault> {
        if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
            return Err(Bad);
        }
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            digit(self.token_byte(left)? - b'0')?;
        }
        Ok(())
    }
    /// Scale the decimal mantissa exactly. Integers above 2^53 retain every digit.
    fn number(&mut self, typed: bool) -> Result<i64, CoreFault> {
        let mut digits = Vec::new();
        #[cfg(test)]
        if self.seed_input_sized_token {
            digits.try_reserve_exact(self.input.size_hint().1.unwrap())?;
        }
        let result = self.number_with(typed, &mut digits);
        #[cfg(test)]
        self.observe_token_capacity(digits.capacity());
        result
    }
    #[cfg(test)]
    fn observe_token_capacity(&mut self, allocated: usize) {
        // Each token buffer grows monotonically until the token ends or refuses.
        self.peak_token_capacity = self.peak_token_capacity.max(allocated);
    }
    fn number_with(&mut self, typed: bool, digits: &mut Vec<u8>) -> Result<i64, CoreFault> {
        let mut left = self.token_limit;
        let negative = self.peek() == Some(b'-');
        if negative {
            self.token_byte(&mut left)?;
        }
        let mut push = |digit| {
            if typed {
                digits.try_reserve(1)?;
                digits.push(digit);
            }
            Ok(())
        };
        if self.peek() == Some(b'0') {
            self.token_byte(&mut left)?;
            push(0)?;
        } else {
            self.digits(&mut left, &mut push)?;
        }
        let integer = self.token_limit - left;
        let fraction = if self.peek() == Some(b'.') {
            self.token_byte(&mut left)?;
            self.digits(&mut left, push)?;
            self.token_limit - left - integer - 1
        } else {
            0
        };
        let mut exp = 0i64;
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.token_byte(&mut left)?;
            let minus = self.peek() == Some(b'-');
            if matches!(self.peek(), Some(b'-' | b'+')) {
                self.token_byte(&mut left)?;
            }
            self.digits(&mut left, |digit| {
                if typed {
                    exp = exp.saturating_mul(10).saturating_add(digit.into());
                }
                Ok(())
            })?;
            if minus {
                exp = -exp;
            }
        }
        if !typed || digits.iter().all(|&d| d == 0) {
            return Ok(0);
        }
        let scale = exp.saturating_sub(i64::try_from(fraction).map_err(|_| Bad)?);
        if scale < 0 {
            let keep = digits
                .len()
                .checked_sub(usize::try_from(scale.unsigned_abs()).map_err(|_| Bad)?)
                .ok_or(Bad)?;
            if digits[keep..].iter().any(|&d| d != 0) {
                return Err(Bad);
            }
            digits.truncate(keep);
        }
        if scale > 19 {
            return Err(Bad);
        }
        let mut n = 0i64;
        for d in digits
            .iter()
            .copied()
            .chain(core::iter::repeat_n(0, scale.max(0) as usize))
        {
            let d = i64::from(d);
            n = n
                .checked_mul(10)
                .and_then(|v| v.checked_add(if negative { -d } else { d }))
                .ok_or(Bad)?;
        }
        Ok(n)
    }
    pub fn value(&mut self, kind: WireKind, max_len: u32) -> Result<Scalar, CoreFault> {
        self.space();
        Ok(match kind {
            WireKind::U32 => Scalar::U32(u32::try_from(self.number(true)?).map_err(|_| Bad)?),
            WireKind::I64 => Scalar::I64(self.number(true)?),
            WireKind::Utf8 => Scalar::Utf8(self.string_bounded(max_len as usize)?),
            WireKind::Bool => {
                if self.peek() == Some(b't') {
                    self.literal(b"true")?;
                    Scalar::Bool(true)
                } else {
                    self.literal(b"false")?;
                    Scalar::Bool(false)
                }
            }
            WireKind::Null => {
                self.literal(b"null")?;
                Scalar::Null
            }
            WireKind::Bytes => {
                self.expect(b'[')?;
                let mut bytes = Vec::new();
                if !self.take(b']') {
                    loop {
                        self.space();
                        if bytes.len() >= max_len as usize {
                            return Err(Bad);
                        }
                        let byte = u8::try_from(self.number(true)?).map_err(|_| Bad)?;
                        bytes.try_reserve(1)?;
                        bytes.push(byte);
                        if self.take(b']') {
                            break;
                        }
                        self.expect(b',')?;
                    }
                }
                Scalar::Bytes(bytes)
            }
        })
    }
    pub fn skip(&mut self, depth: u8) -> Result<(), CoreFault> {
        if depth >= 64 {
            return Err(CoreFault::DepthBudgetExceeded);
        }
        self.space();
        match self.peek().ok_or(Bad)? {
            b'"' => {
                self.string(|_| Ok(()))?;
            }
            b'[' | b'{' => {
                let object = self.next()? == b'{';
                let close = if object { b'}' } else { b']' };
                if !self.take(close) {
                    loop {
                        if object {
                            self.string(|_| Ok(()))?;
                            self.expect(b':')?
                        }
                        self.skip(depth + 1)?;
                        if self.take(close) {
                            break;
                        }
                        self.expect(b',')?;
                    }
                }
            }
            b'n' => self.literal(b"null")?,
            b't' => self.literal(b"true")?,
            b'f' => self.literal(b"false")?,
            _ => {
                self.number(false)?;
            }
        }
        Ok(())
    }
}
