use super::*;
use conversions::Hint;
use core_builtin::{arg, range};
use exact_js_builtins_core::Operation as Builtin;
use exact_js_vm_api::bytecode::Op;
use heap::type_error;
use std::cmp::Ordering;

pub(crate) fn unlinked() -> Refusal {
    Refusal::new("builtin.unlinked", "BigInt")
}

impl Realm {
    pub fn with_bigint_provider(mut self, provider: &'static dyn BigIntProvider) -> Self {
        self.state.bigint = Some(provider);
        self
    }

    fn bigint_provider(&self) -> Run<&'static dyn BigIntProvider> {
        self.state.bigint.ok_or_else(|| unlinked().into())
    }

    fn bigint_bytes(&self, value: V) -> Run<&[u8]> {
        self.kind(value, K::BigInt)?;
        self.state.heap.bytes(value)
    }

    fn publish_bigint(&mut self, bytes: &[u8]) -> Run<V> {
        if !snapshot::packed_bigint(bytes) {
            return Err(Refusal::new("BigInt", "provider returned noncanonical limbs").into());
        }
        self.spend((bytes.len() / 4) as u64)?;
        self.ensure(|r| r.state.heap.additional(bytes.len(), false, None))?;
        self.state.heap.put(K::BigInt, Payload::Bytes(bytes), None)
    }

    pub(super) fn bigint_nonzero(&self, value: V) -> bool {
        self.bigint_bytes(value).is_ok_and(|bytes| bytes.len() > 4)
    }

    pub(super) fn bigint_primitive_equal(&self, x: V, y: V) -> bool {
        self.bigint_bytes(x).ok() == self.bigint_bytes(y).ok()
    }

    pub(super) fn bigint_equal(&mut self, x: V, y: V) -> Run<bool> {
        if x == y {
            return Ok(true);
        }
        let common = self.bigint_bytes(x)?.len().min(self.bigint_bytes(y)?.len());
        self.spend((common / 4) as u64)?;
        Ok(self.bigint_primitive_equal(x, y))
    }

    fn numeric_bigint(&mut self, n: f64) -> Run<V> {
        let provider = self.bigint_provider()?;
        let bytes = provider.from_number(n, &mut |amount| self.spend(amount))?;
        self.publish_bigint(&bytes)
    }

    pub(super) fn bigint_to_number(&mut self, value: V) -> Run<f64> {
        let provider = self.bigint_provider()?;
        let bytes = self.state.heap.bytes(value)?;
        let fuel = &mut self.state.fuel;
        let remaining = &mut self.remaining;
        provider.to_number(bytes, &mut |amount| debit(remaining, fuel, amount))
    }

    pub(super) fn bigint_string(&mut self, value: V, radix: u32) -> Run<V> {
        let provider = self.bigint_provider()?;
        let bytes = self.state.heap.bytes(value)?;
        let fuel = &mut self.state.fuel;
        let remaining = &mut self.remaining;
        let text = provider.format(bytes, radix, &mut |amount| debit(remaining, fuel, amount))?;
        self.text(&text)
    }

    fn parse_bigint(&mut self, value: V) -> Run<Option<V>> {
        let provider = self.bigint_provider()?;
        let text = self.state.heap.bytes(value)?;
        let fuel = &mut self.state.fuel;
        let remaining = &mut self.remaining;
        let bytes = provider.parse(text, &mut |amount| debit(remaining, fuel, amount))?;
        bytes
            .as_deref()
            .map(|bytes| self.publish_bigint(bytes))
            .transpose()
    }

    pub(super) fn bigint_constructor(&mut self, value: V, host: &mut dyn Host) -> Run<V> {
        let value = self.to_primitive(value, Hint::Number, host)?;
        if let Some(number) = value.as_number() {
            return self.numeric_bigint(number);
        }
        self.bigint_convert(value)
    }

    fn bigint_convert(&mut self, value: V) -> Run<V> {
        if value.handle_id(K::BigInt).is_some() {
            Ok(value)
        } else if let Some(value) = value.as_bool() {
            self.numeric_bigint(u8::from(value).into())
        } else if value.handle_id(K::String).is_some() {
            self.parse_bigint(value)?
                .ok_or_else(|| Failure::Thrown("SyntaxError".into()))
        } else {
            Err(type_error())
        }
    }

    pub(super) fn bigint_static(&mut self, op: Builtin, args: &[V], host: &mut dyn Host) -> Run<V> {
        let bits = self.to_integer_or_infinity(arg(args, 0), host)?;
        if !(0. ..=9_007_199_254_740_991.).contains(&bits) {
            return Err(range());
        }
        let value = self.to_primitive(arg(args, 1), Hint::Number, host)?;
        let value = self.bigint_convert(value)?;
        let provider = self.bigint_provider()?;
        let maximum = self.bigint_scratch(&[value])?;
        let fuel = &mut self.state.fuel;
        let remaining = &mut self.remaining;
        let bytes = provider.truncate(
            bits as u64,
            op == Builtin::AsIntN,
            self.state.heap.bytes(value)?,
            maximum,
            &mut |amount| debit(remaining, fuel, amount),
        )?;
        self.publish_bigint(&bytes)
    }

    pub(super) fn bigint_proto(
        &mut self,
        op: Builtin,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let value = self.primitive_value(receiver)?;
        self.kind(value, K::BigInt)?;
        match op {
            Builtin::ValueOf => Ok(value),
            Builtin::ToLocaleString if self.intl_selected() => {
                self.locale_primitive(IntlPrimitive::Number, value, args, host)
            }
            Builtin::ToLocaleString => self.bigint_string(value, 10),
            Builtin::ToString => {
                let radix = arg(args, 0);
                let radix = if radix == V::UNDEFINED {
                    10.
                } else {
                    self.to_integer_or_infinity(radix, host)?
                };
                if !(2. ..=36.).contains(&radix) {
                    return Err(range());
                }
                self.bigint_string(value, radix as u32)
            }
            _ => Err(type_error()),
        }
    }

    /// Reserves the operand copies the provider makes before it runs, and
    /// returns the limbs its result may take within what the realm has left.
    fn bigint_scratch(&mut self, operands: &[V]) -> Run<usize> {
        let mut bytes = 0usize;
        for &v in operands {
            self.root(v)?;
            bytes = bytes
                .checked_add(self.bigint_bytes(v)?.len())
                .ok_or_else(oom)?;
        }
        self.reserve(bytes)?;
        let free = self
            .state
            .limits
            .heap_bytes
            .saturating_sub(self.charged())
            .saturating_sub(bytes);
        Ok(free / 4)
    }

    pub(super) fn bigint_negate(&mut self, value: V) -> Run<V> {
        let size = self.bigint_bytes(value)?.len();
        if size == 4 {
            return Ok(value);
        }
        self.spend((size / 4) as u64)?;
        let mut bytes = self.bigint_bytes(value)?.to_vec();
        bytes[0] ^= 1;
        self.publish_bigint(&bytes)
    }

    pub(super) fn bigint_binary(&mut self, op: BigIntOp, x: V, y: V) -> Run<V> {
        if x.handle_id(K::BigInt).is_none() || y.handle_id(K::BigInt).is_none() {
            return Err(type_error());
        }
        let provider = self.bigint_provider()?;
        let maximum = self.bigint_scratch(&[x, y])?;
        let fuel = &mut self.state.fuel;
        let remaining = &mut self.remaining;
        let bytes = provider.binary(
            op,
            self.state.heap.bytes(x)?,
            self.state.heap.bytes(y)?,
            maximum,
            &mut |amount| debit(remaining, fuel, amount),
        )?;
        self.publish_bigint(&bytes)
    }

    /// `x op c` for a BigInt `x` and a canonical constant `c`.
    fn bigint_constant(&mut self, op: BigIntOp, x: V, constant: &[u8]) -> Run<V> {
        let provider = self.bigint_provider()?;
        let maximum = self
            .bigint_scratch(&[x])?
            .saturating_sub(constant.len() / 4);
        let fuel = &mut self.state.fuel;
        let remaining = &mut self.remaining;
        let bytes = provider.binary(
            op,
            self.state.heap.bytes(x)?,
            constant,
            maximum,
            &mut |amount| debit(remaining, fuel, amount),
        )?;
        self.publish_bigint(&bytes)
    }

    /// `ToNumeric`, then `++`, `--` or `~` in the operand's own type
    /// (ECMA-262 13.4.2.1, 13.4.4.1 and 13.5.6.1). `Increment` and
    /// `Decrement` add or subtract the Number `step`, as a BigInt when the
    /// operand is one.
    pub(super) fn numeric_update(
        &mut self,
        op: Op,
        value: V,
        step: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        const ONE: [u8; 8] = [0, 0, 0, 0, 1, 0, 0, 0];
        const MINUS_ONE: [u8; 8] = [1, 0, 0, 0, 1, 0, 0, 0];
        let value = self.numeric_operand(value, host)?;
        if op == Op::ToNumeric {
            return Ok(value);
        }
        let add = if op == Op::Increment {
            BigIntOp::Add
        } else {
            BigIntOp::Subtract
        };
        if value.handle_id(K::BigInt).is_some() {
            if op == Op::BitNot {
                return self.bigint_constant(BigIntOp::Xor, value, &MINUS_ONE);
            }
            if step == V::int(1) {
                return self.bigint_constant(add, value, &ONE);
            }
            self.root(value)?;
            let step = step.as_number().ok_or_else(type_error)?;
            let step = self.numeric_bigint(step)?;
            return self.bigint_binary(add, value, step);
        }
        let n = value.as_number().ok_or_else(type_error)?;
        if op == Op::BitNot {
            return Ok(V::int(!((n.trunc() % 4294967296.) as i64 as i32)));
        }
        let step = step.as_number().ok_or_else(type_error)?;
        let add = if op == Op::Increment {
            Op::Add
        } else {
            Op::Sub
        };
        Ok(dispatch::number_binary(add, n, step))
    }

    /// A BigInt literal: the compiler stores its magnitude as hexadecimal
    /// digits, so evaluation decodes limbs and parses no decimal text.
    pub(super) fn bigint_literal(&mut self, hex: &[u8]) -> Run<V> {
        self.bigint_provider()?;
        let invalid = || Refusal::new("BigInt", "literal is not hexadecimal digits");
        let limbs = hex.len().div_ceil(8);
        self.spend(limbs as u64)?;
        self.reserve(
            limbs
                .checked_add(1)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(oom)?,
        )?;
        let mut bytes = Vec::with_capacity((limbs + 1) * 4);
        bytes.extend([0; 4]);
        for chunk in hex.rchunks(8) {
            let digits = std::str::from_utf8(chunk).map_err(|_| invalid())?;
            if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(invalid().into());
            }
            let limb = u32::from_str_radix(digits, 16).map_err(|_| invalid())?;
            bytes.extend(limb.to_le_bytes());
        }
        while bytes.len() > 4 && bytes.ends_with(&[0; 4]) {
            bytes.truncate(bytes.len() - 4);
        }
        self.publish_bigint(&bytes)
    }

    /// Both operands as numbers or BigInts, each kept rooted. From fuel
    /// schedule 7 a number, which no collection can move, takes no root, so
    /// the general path reserves what the span loop does for two numbers.
    pub(super) fn numeric_operands(&mut self, x: V, y: V, host: &mut dyn Host) -> Run<(V, V)> {
        let plain = |r: &Self, v: V| v.as_number().is_some() && r.fuel_version() >= 7;
        let left = self.numeric_operand(x, host)?;
        if !plain(self, left) {
            self.root(left)?;
        }
        let right = self.numeric_operand(y, host)?;
        if !plain(self, right) {
            self.root(right)?;
        }
        Ok((left, right))
    }

    fn numeric_operand(&mut self, value: V, host: &mut dyn Host) -> Run<V> {
        let value = self.to_primitive(value, Hint::Number, host)?;
        if value.handle_id(K::BigInt).is_some() {
            Ok(value)
        } else {
            self.to_number(value, host).map(V::number)
        }
    }

    pub(super) fn numeric_binary(&mut self, op: Op, x: V, y: V, host: &mut dyn Host) -> Run<V> {
        let (x, y) = self.numeric_operands(x, y, host)?;
        if x.handle_id(K::BigInt).is_some() || y.handle_id(K::BigInt).is_some() {
            let op = match op {
                Op::Sub => BigIntOp::Subtract,
                Op::Mul => BigIntOp::Multiply,
                Op::Div => BigIntOp::Divide,
                Op::Mod => BigIntOp::Remainder,
                Op::BitAnd => BigIntOp::And,
                Op::BitOr => BigIntOp::Or,
                Op::BitXor => BigIntOp::Xor,
                Op::Shl => BigIntOp::LeftShift,
                Op::Shr => BigIntOp::RightShift,
                _ => return Err(type_error()),
            };
            return self.bigint_binary(op, x, y);
        }
        let x = self.to_number(x, host)?;
        let y = self.to_number(y, host)?;
        Ok(match op {
            #[cfg(all(test, debug_assertions))]
            Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr | Op::UShr
                if self.general_loop =>
            {
                super::loop_differential::reference::bitwise(op, x, y)
            }
            Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr | Op::UShr => {
                dispatch::bitwise(op as u8, x, y)
            }
            _ => dispatch::number_binary(op, x, y),
        })
    }

    fn order_limbs(&mut self, x: V, y: V) -> Run<Ordering> {
        let common = self.bigint_bytes(x)?.len().min(self.bigint_bytes(y)?.len());
        self.spend((common / 4) as u64)?;
        let a = self.bigint_bytes(x)?;
        let b = self.bigint_bytes(y)?;
        if a[0] != b[0] {
            return Ok(b[0].cmp(&a[0]));
        }
        fn limbs(bytes: &[u8]) -> impl Iterator<Item = u32> + '_ {
            bytes[4..]
                .as_chunks::<4>()
                .0
                .iter()
                .rev()
                .map(|word| u32::from_le_bytes(*word))
        }
        let order = a.len().cmp(&b.len()).then_with(|| limbs(a).cmp(limbs(b)));
        Ok(if a[0] == 0 { order } else { order.reverse() })
    }

    pub(super) fn bigint_order(
        &mut self,
        left: V,
        right: V,
        compare_string: bool,
        host: &mut dyn Host,
    ) -> Run<Option<Ordering>> {
        if left.handle_id(K::BigInt).is_none() {
            return Ok(self
                .bigint_order(right, left, compare_string, host)?
                .map(Ordering::reverse));
        }
        if right.handle_id(K::BigInt).is_some() {
            return self.order_limbs(left, right).map(Some);
        }
        if right.handle_id(K::String).is_some() && compare_string {
            return match self.parse_bigint(right)? {
                Some(value) => self.order_limbs(left, value).map(Some),
                None => Ok(None),
            };
        }
        let number = self.to_number(right, host)?;
        if number.is_nan() {
            Ok(None)
        } else if number == f64::INFINITY {
            Ok(Some(Ordering::Less))
        } else if number == f64::NEG_INFINITY {
            Ok(Some(Ordering::Greater))
        } else {
            let rounded = self.numeric_bigint(number.trunc())?;
            let order = self.order_limbs(left, rounded)?;
            Ok(Some(order.then_with(|| {
                0_f64
                    .partial_cmp(&number.fract())
                    .unwrap_or(Ordering::Equal)
            })))
        }
    }
}

impl Realm {
    pub fn bigint_from_bits64(&mut self, bits: u64, signed: bool) -> Run<V> {
        self.bigint_provider()?;
        let negative = signed && (bits as i64) < 0;
        let magnitude = if negative { bits.wrapping_neg() } else { bits };
        let mut bytes = [0; 12];
        bytes[0] = u8::from(negative);
        bytes[4..].copy_from_slice(&magnitude.to_le_bytes());
        let len = if magnitude == 0 {
            4
        } else if magnitude <= u64::from(u32::MAX) {
            8
        } else {
            12
        };
        self.publish_bigint(&bytes[..len])
    }

    pub fn bigint_to_bits64(&mut self, value: V, host: &mut dyn Host) -> Run<u64> {
        let value = self.to_primitive(value, Hint::Number, host)?;
        let value = self.bigint_convert(value)?;
        let len = self.bigint_bytes(value)?.len().min(12);
        self.spend((len / 4) as u64)?;
        let bytes = self.bigint_bytes(value)?;
        let mut raw = [0; 8];
        raw[..len - 4].copy_from_slice(&bytes[4..len]);
        let magnitude = u64::from_le_bytes(raw);
        Ok(if bytes[0] == 0 {
            magnitude
        } else {
            magnitude.wrapping_neg()
        })
    }
}
