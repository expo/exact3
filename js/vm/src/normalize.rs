use super::*;
use core_builtin::range;
use heap::type_error;

#[derive(Clone, Copy)]
pub struct NormalizeForm {
    pub compose: bool,
    pub compatibility: bool,
}

/// Optional UAX #15 implementation. Its data and algorithm link together.
pub trait NormalizeProvider: Sync {
    /// The form of `input`, or `None` when `input` is in the form already.
    fn normalize(
        &self,
        input: &[u16],
        form: NormalizeForm,
        meter: &mut NormalizeMeter<'_>,
    ) -> Run<Option<Vec<u16>>>;
}

pub struct NormalizeMeter<'a>(&'a mut Realm);

impl NormalizeMeter<'_> {
    pub fn pay(&mut self, units: usize) -> Run<()> {
        self.0.pay_work(units)
    }

    pub fn reserve(&mut self, held: &mut usize, bytes: usize) -> Run<()> {
        self.0.scratch_grow(held, bytes)
    }

    /// The fuel schedule of the program that asked, which selects the price.
    pub fn schedule(&self) -> u32 {
        self.0.fuel_version()
    }
}

pub(super) fn unlinked() -> Refusal {
    Refusal::new("builtin.unlinked", "Normalize")
}

impl Realm {
    pub fn with_normalizer(mut self, provider: &'static dyn NormalizeProvider) -> Self {
        self.state.normalizer = Some(provider);
        self
    }

    pub(super) fn normalize_string(&mut self, recv: V, form: V, host: &mut dyn Host) -> Run<V> {
        let provider = self.state.normalizer.ok_or_else(unlinked)?;
        if matches!(recv, V::NULL | V::UNDEFINED) {
            return Err(type_error());
        }
        let text = self.to_string(recv, host)?;
        self.root(text)?;
        let (compose, compatibility) = if form == V::UNDEFINED {
            (true, false)
        } else {
            let name = self.to_string(form, host)?;
            match self.state.heap.bytes(name)? {
                b"NFC" => (true, false),
                b"NFD" => (false, false),
                b"NFKC" => (true, true),
                b"NFKD" => (false, true),
                _ => return Err(range()),
            }
        };
        let input_bytes = (self.str_parts(text)?.1.len as usize)
            .checked_mul(2)
            .ok_or_else(oom)?;
        self.scratch_scope(input_bytes, |r| {
            let units = r.units_of(text)?;
            let form = NormalizeForm {
                compose,
                compatibility,
            };
            match provider.normalize(&units, form, &mut NormalizeMeter(r))? {
                Some(output) => r.from_units(&output),
                None => Ok(text),
            }
        })
    }
}
