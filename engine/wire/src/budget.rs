//! Explicit decoding budget shared across wire v2, passthrough frames, and
//! untrusted external decoders (LLP 1192 S1, LLP 1193 D3.3).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeBudget {
    pub max_bytes: usize,
    pub max_text: usize,
    pub max_alloc_bytes: usize,
    pub max_items: usize,
    pub max_depth: usize,
}

/// Cumulative decoding tracker enforcing aggregate bounds across an entire
/// wire decode pass so many small allocations cannot bypass per-call caps
/// (LLP 1210.000 D2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CumulativeBudget {
    limits: DecodeBudget,
    max_strings_bytes: usize,
    bytes_used: usize,
    alloc_used: usize,
    items_used: usize,
    strings_used: usize,
    depth: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetError {
    pub field: &'static str,
    pub value: usize,
    pub limit: usize,
}

impl Default for DecodeBudget {
    fn default() -> Self {
        Self {
            max_bytes: 16_777_216,
            max_text: 4_096,
            max_alloc_bytes: 16_777_216,
            max_items: 67_108_864,
            max_depth: 64,
        }
    }
}

impl DecodeBudget {
    pub fn check_bytes(&self, len: usize) -> Result<(), BudgetError> {
        if len > self.max_bytes {
            return Err(BudgetError {
                field: "max_bytes",
                value: len,
                limit: self.max_bytes,
            });
        }
        Ok(())
    }

    pub fn check_text(&self, len: usize) -> Result<(), BudgetError> {
        if len > self.max_text {
            return Err(BudgetError {
                field: "max_text",
                value: len,
                limit: self.max_text,
            });
        }
        Ok(())
    }

    /// Bounds an allocation against both `max_alloc_bytes` and `remaining_input * 64`
    /// with zero floor so tiny remainders cannot authorize oversized allocations.
    pub fn check_alloc(&self, bytes: usize, remaining_input: usize) -> Result<(), BudgetError> {
        let cap = self.max_alloc_bytes.min(remaining_input.saturating_mul(64));
        if bytes > cap {
            return Err(BudgetError {
                field: "max_alloc_bytes",
                value: bytes,
                limit: cap,
            });
        }
        Ok(())
    }

    pub fn check_items(&self, count: usize, remaining_input: usize) -> Result<(), BudgetError> {
        let cap = self.max_items.min(remaining_input);
        if count > cap {
            return Err(BudgetError {
                field: "max_items",
                value: count,
                limit: cap,
            });
        }
        Ok(())
    }

    pub fn check_depth(&self, depth: usize) -> Result<(), BudgetError> {
        if depth > self.max_depth {
            return Err(BudgetError {
                field: "max_depth",
                value: depth,
                limit: self.max_depth,
            });
        }
        Ok(())
    }

    /// Strict defaults for untrusted `Sandboxed` (`X3WD`) widget documents (LLP 1210.000 D2.2).
    pub const fn sandboxed_widget() -> Self {
        Self {
            max_bytes: 131_072,
            max_text: 1_024,
            max_alloc_bytes: 262_144,
            max_items: 512,
            max_depth: 16,
        }
    }

    /// Defaults for `FirstParty` (`X3RS`) server-driven documents (LLP 1210.000 D1.2).
    pub const fn first_party_remote() -> Self {
        Self {
            max_bytes: 1_048_576,
            max_text: 16_384,
            max_alloc_bytes: 2_097_152,
            max_items: 4_096,
            max_depth: 32,
        }
    }

    /// Begin a stateful cumulative tracking pass under this budget.
    pub const fn track(self) -> CumulativeBudget {
        CumulativeBudget {
            limits: self,
            max_strings_bytes: self.max_alloc_bytes,
            bytes_used: 0,
            alloc_used: 0,
            items_used: 0,
            strings_used: 0,
            depth: 0,
        }
    }

    /// Begin a stateful tracking pass with a tighter aggregate string-byte cap.
    pub const fn track_with_strings(self, max_strings_bytes: usize) -> CumulativeBudget {
        CumulativeBudget {
            limits: self,
            max_strings_bytes,
            bytes_used: 0,
            alloc_used: 0,
            items_used: 0,
            strings_used: 0,
            depth: 0,
        }
    }
}

impl CumulativeBudget {
    /// Preset cumulative tracker for `Sandboxed` (`X3WD`) widgets (64 KiB aggregate strings).
    pub const fn sandboxed_widget() -> Self {
        DecodeBudget::sandboxed_widget().track_with_strings(65_536)
    }

    /// Preset cumulative tracker for `FirstParty` (`X3RS`) documents.
    pub const fn first_party_remote() -> Self {
        DecodeBudget::first_party_remote().track_with_strings(524_288)
    }

    pub fn charge_bytes(&mut self, len: usize) -> Result<(), BudgetError> {
        let next = self.bytes_used.saturating_add(len);
        self.limits.check_bytes(next)?;
        self.bytes_used = next;
        Ok(())
    }

    pub fn charge_alloc(
        &mut self,
        bytes: usize,
        remaining_input: usize,
    ) -> Result<(), BudgetError> {
        self.limits.check_alloc(bytes, remaining_input)?;
        let next = self.alloc_used.saturating_add(bytes);
        if next > self.limits.max_alloc_bytes {
            return Err(BudgetError {
                field: "max_alloc_bytes",
                value: next,
                limit: self.limits.max_alloc_bytes,
            });
        }
        self.alloc_used = next;
        Ok(())
    }

    pub fn charge_items(
        &mut self,
        count: usize,
        remaining_input: usize,
    ) -> Result<(), BudgetError> {
        self.limits.check_items(count, remaining_input)?;
        let next = self.items_used.saturating_add(count);
        if next > self.limits.max_items {
            return Err(BudgetError {
                field: "max_items",
                value: next,
                limit: self.limits.max_items,
            });
        }
        self.items_used = next;
        Ok(())
    }

    pub fn charge_string(&mut self, len: usize, remaining_input: usize) -> Result<(), BudgetError> {
        self.limits.check_text(len)?;
        let next_strings = self.strings_used.saturating_add(len);
        if next_strings > self.max_strings_bytes {
            return Err(BudgetError {
                field: "max_strings_bytes",
                value: next_strings,
                limit: self.max_strings_bytes,
            });
        }
        self.charge_alloc(len, remaining_input)?;
        self.strings_used = next_strings;
        Ok(())
    }

    pub fn enter_depth(&mut self) -> Result<(), BudgetError> {
        let next = self.depth.saturating_add(1);
        self.limits.check_depth(next)?;
        self.depth = next;
        Ok(())
    }

    pub fn exit_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    pub const fn alloc_used(&self) -> usize {
        self.alloc_used
    }

    pub const fn items_used(&self) -> usize {
        self.items_used
    }

    pub const fn strings_used(&self) -> usize {
        self.strings_used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_one_gib_prefix_refused_before_allocation() {
        let budget = DecodeBudget::default();
        assert!(budget.check_items(1 << 30, 64).is_err());
        assert!(budget.check_alloc(1 << 30, 64).is_err());
        // 1 remaining byte cannot authorize 4096 bytes.
        assert!(budget.check_alloc(4096, 1).is_err());
        assert!(budget.check_alloc(64, 1).is_ok());
        assert!(budget.check_depth(65).is_err());
        assert!(budget.check_text(4097).is_err());
        assert!(budget.check_bytes(16_777_217).is_err());
    }

    #[test]
    fn seeded_cumulative_alloc_and_string_blowup_refused() {
        let mut tracker = CumulativeBudget::sandboxed_widget();
        // Many individually small allocations must still hit the 256 KiB aggregate cap.
        for _ in 0..256 {
            tracker.charge_alloc(1_024, 1_024).unwrap();
        }
        let err = tracker.charge_alloc(1, 1_024).unwrap_err();
        assert_eq!(err.field, "max_alloc_bytes");

        let mut strings = CumulativeBudget::sandboxed_widget();
        for _ in 0..64 {
            strings.charge_string(1_024, 1_024).unwrap();
        }
        let err = strings.charge_string(1, 1_024).unwrap_err();
        assert_eq!(err.field, "max_strings_bytes");
    }

    #[test]
    fn seeded_cumulative_items_and_depth_enforced() {
        let mut tracker = CumulativeBudget::sandboxed_widget();
        for _ in 0..16 {
            tracker.enter_depth().unwrap();
        }
        assert_eq!(tracker.enter_depth().unwrap_err().field, "max_depth");
        tracker.exit_depth();
        tracker.enter_depth().unwrap();

        for _ in 0..512 {
            tracker.charge_items(1, 64).unwrap();
        }
        assert_eq!(tracker.charge_items(1, 64).unwrap_err().field, "max_items");
    }
}
