//! BigInts: a value tagged as text whose record is of its own kind, holding
//! the encoding the BigInt provider reads and writes; the arithmetic is the
//! provider's, through the trait `js/vm` already calls it by, metered on the
//! floor's fuel. Coercion, comparison and equality are the floor's.
use crate::heap::*;
use crate::value::*;
use exact_js_bigint::BigInts;
use exact_js_vm::{BigIntOp, BigIntProvider};
use exact_js_vm_api::bytecode::Op;
use exact_js_vm_api::Failure;

type Run<T> = Result<T, V>;

/// The most words a result may take.
const MAXIMUM: usize = 1 << 16;

#[inline]
pub unsafe fn is_big(v: V) -> bool {
    is_str(v) && kind_of(ptr(v)) == K_BIG
}

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}

impl Vm {
    pub unsafe fn new_big(&mut self, bytes: &[u8]) -> Run<V> {
        self.make_room(4 + bytes.len() / 8)?;
        let words = 2 + bytes.len().div_ceil(8);
        let p = self.alloc(words);
        *p = header(0, K_BIG, 0, 0);
        *p.add(1) = bytes.len() as u64;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(2) as *mut u8, bytes.len());
        Ok(strv(p))
    }
    /// Runs a provider call metered on the floor's fuel.
    pub(crate) unsafe fn provided<T>(
        &mut self,
        f: impl FnOnce(&mut dyn FnMut(u64) -> Result<(), Failure>) -> Result<T, Failure>,
    ) -> Run<T> {
        let mut fuel = self.fuel;
        let out = f(&mut |n: u64| {
            fuel -= n.div_ceil(4) as i64;
            if fuel < 0 {
                return Err(Failure::Limit(exact_js_vm_api::LimitKind::Fuel));
            }
            Ok(())
        });
        self.fuel = fuel;
        out.map_err(|e| self.failure(e))
    }
    pub unsafe fn big_text(&mut self, v: V, radix: u32) -> Run<Vec<u8>> {
        let bytes = self.bytes(v).to_vec();
        self.provided(|m| BigInts.format(&bytes, radix, m))
    }
    pub unsafe fn big_number(&mut self, v: V) -> Run<f64> {
        let bytes = self.bytes(v).to_vec();
        self.provided(|m| BigInts.to_number(&bytes, m))
    }
    pub unsafe fn big_from_number(&mut self, n: f64) -> Run<V> {
        if n.fract() != 0.0 || !n.is_finite() {
            return Err(self.type_error("RangeError: a number that is not an integer"));
        }
        let bytes = self.provided(|m| BigInts.from_number(n, m))?;
        self.new_big(&bytes)
    }
    pub unsafe fn big_parse(&mut self, text: &[u8]) -> Run<Option<V>> {
        let parsed = self.provided(|m| BigInts.parse(text, m))?;
        match parsed {
            Some(b) => self.new_big(&b).map(Some),
            None => Ok(None),
        }
    }
    /// Whether a BigInt is zero: its limbs, after the sign word, are.
    pub unsafe fn big_zero(&self, v: V) -> bool {
        self.bytes(v).iter().skip(4).all(|&b| b == 0)
    }
    pub unsafe fn big_negative(&self, v: V) -> bool {
        self.bytes(v).iter().take(4).any(|&b| b != 0) && !self.big_zero(v)
    }
    /// An arithmetic or bitwise instruction on two BigInts.
    pub unsafe fn big_binary(&mut self, op: Op, x: V, y: V) -> Run<V> {
        if !(is_big(x) && is_big(y)) {
            return Err(self.type_error("mixing a BigInt and another type"));
        }
        let which = match op {
            Op::Add | Op::Increment => BigIntOp::Add,
            Op::Sub | Op::Decrement => BigIntOp::Subtract,
            Op::Mul => BigIntOp::Multiply,
            Op::Div => BigIntOp::Divide,
            Op::Mod => BigIntOp::Remainder,
            Op::BitAnd => BigIntOp::And,
            Op::BitOr => BigIntOp::Or,
            Op::BitXor => BigIntOp::Xor,
            Op::Shl => BigIntOp::LeftShift,
            Op::Shr => BigIntOp::RightShift,
            _ => return Err(self.type_error("an operation BigInts do not have")),
        };
        let (a, b) = (self.bytes(x).to_vec(), self.bytes(y).to_vec());
        if matches!(which, BigIntOp::Divide | BigIntOp::Remainder) && self.big_zero(y) {
            return Err(self.type_error("RangeError: division by zero"));
        }
        let out = self.provided(|m| BigInts.binary(which, &a, &b, MAXIMUM, m))?;
        self.new_big(&out)
    }
    /// The order of two values at least one of which is a BigInt.
    pub unsafe fn big_order(&mut self, x: V, y: V) -> Run<Option<std::cmp::Ordering>> {
        if is_big(x) && is_big(y) {
            let d = self.big_binary(Op::Sub, x, y)?;
            return Ok(Some(if self.big_zero(d) {
                std::cmp::Ordering::Equal
            } else if self.big_negative(d) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }));
        }
        let a = if is_big(x) {
            self.big_number(x)?
        } else {
            self.to_number(x)?
        };
        let b = if is_big(y) {
            self.big_number(y)?
        } else {
            self.to_number(y)?
        };
        if a.abs() >= 9007199254740992.0 || b.abs() >= 9007199254740992.0 {
            return Err(self.leaves_out("comparing a large BigInt with a number is left out"));
        }
        Ok(a.partial_cmp(&b))
    }
}

/// `BigInt(v)`.
pub unsafe fn bigint_call(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let v = vm.primitive(arg(args, argc, 0), false)?;
    if is_big(v) {
        return Ok(v);
    }
    if is_num(v) {
        return vm.big_from_number(to_f64(v));
    }
    if v == TRUE || v == FALSE {
        return vm.big_from_number(if v == TRUE { 1.0 } else { 0.0 });
    }
    if is_str(v) && kind_of(ptr(v)) == K_STR {
        let text = String::from_utf8_lossy(vm.bytes(v)).trim().to_string();
        if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
            if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                let s = vm.intern(hex.as_bytes());
                return literal(vm, s);
            }
            return Err(vm.type_error("SyntaxError: a string that is not a BigInt"));
        }
        if text.starts_with("0o")
            || text.starts_with("0b")
            || text.starts_with("0O")
            || text.starts_with("0B")
        {
            return Err(vm.leaves_out("an octal or binary BigInt text is left out"));
        }
        let text = text.into_bytes();
        return match vm.big_parse(&text)? {
            Some(b) => Ok(b),
            None => Err(vm.type_error("SyntaxError: a string that is not a BigInt")),
        };
    }
    Err(vm.type_error("a value that cannot become a BigInt"))
}
/// `BigIntLiteral`: the compiler gives the magnitude in hexadecimal; the
/// encoding is a sign word, then 32-bit limbs, least significant first,
/// with no high zero limbs, as the provider reads it.
pub unsafe fn literal(vm: &mut Vm, text: V) -> Run<V> {
    let hex = vm.bytes(text).to_vec();
    let mut bytes = vec![0u8; 4];
    for chunk in hex.rchunks(8) {
        let digits = std::str::from_utf8(chunk).unwrap_or("");
        let Ok(limb) = u32::from_str_radix(digits, 16) else {
            return Err(vm.leaves_out("a BigInt literal that is not hexadecimal digits"));
        };
        bytes.extend(limb.to_le_bytes());
    }
    while bytes.len() > 4 && bytes.ends_with(&[0; 4]) {
        bytes.truncate(bytes.len() - 4);
    }
    vm.new_big(&bytes)
}
/// `bigint.toString(radix)` and `valueOf`.
pub unsafe fn to_string(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if !is_big(this) {
        return Err(vm.type_error("BigInt.prototype.toString of a value that is not a BigInt"));
    }
    let radix = match arg(args, argc, 0) {
        UNDEF => 10,
        r => vm.to_int32(r)? as u32,
    };
    if !(2..=36).contains(&radix) {
        return Err(vm.type_error("RangeError: a radix out of range"));
    }
    let t = vm.big_text(this, radix)?;
    vm.make_room(4 + t.len() / 8)?;
    Ok(vm.new_string(&t))
}
pub unsafe fn value_of(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let this = vm.unwrapped(this);
    if !is_big(this) {
        return Err(vm.type_error("BigInt.prototype.valueOf of a value that is not a BigInt"));
    }
    Ok(this)
}

/// `\0power(x, y)`: `x ** y`, of numbers by the core's arithmetic and of
/// BigInts by the provider's.
pub unsafe fn power(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (x, y) = (
        vm.primitive(arg(args, argc, 0), false)?,
        vm.primitive(arg(args, argc, 1), false)?,
    );
    if is_big(x) || is_big(y) {
        if !(is_big(x) && is_big(y)) {
            return Err(vm.type_error("mixing a BigInt and another type"));
        }
        if vm.big_negative(y) {
            return Err(vm.type_error("RangeError: a negative BigInt exponent"));
        }
        let (a, b) = (vm.bytes(x).to_vec(), vm.bytes(y).to_vec());
        let out = vm.provided(|m| BigInts.binary(BigIntOp::Power, &a, &b, MAXIMUM, m))?;
        return vm.new_big(&out);
    }
    let (a, b) = (vm.to_number(x)?, vm.to_number(y)?);
    let op =
        exact_js_builtins_core::resolve("Math", b"pow").and_then(exact_js_builtins_core::identity);
    let Some((_, op)) = op else {
        return Err(vm.leaves_out("the core's power is missing"));
    };
    Ok(num(
        exact_js_builtins_core::math(op, &[a, b]).unwrap_or(f64::NAN)
    ))
}
