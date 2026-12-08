//! Action boundary failures retain the action, event and instruction identities
//! supplied by the selected evaluator.
use alloc::string::String;
#[derive(Clone, Copy)]
pub enum ValueError {
    Type,
    NonFinite,
    StringTooLong,
}

#[derive(Debug, PartialEq)]
pub enum ActionFault<A, E, T> {
    UnknownAction(A),
    Event(E),
    Trap(T),
    Core(crate::CoreVerdict),
    Arity {
        action: String,
        expected: usize,
        actual: usize,
    },
    ArgumentType {
        action: String,
        param: String,
    },
    NonFiniteValue {
        name: String,
    },
    /// A derive evaluated to a number that is not finite; the state boundary refuses it.
    NonFiniteDerive {
        name: String,
    },
    SlotType {
        slot: String,
    },
    StringTooLong {
        name: String,
    },
    NonFiniteClock,
    ClockOutOfRange,
    MissingRouter,
    /// The route link refuses the router the turn would commit.
    RouterRefused,
    /// A mutating turn was attempted while a within-session origin `ReconcileBarrier` is active (`LLP 1229.002` D5.3).
    BlockedByReconcile,
}

impl<A, E, T> ActionFault<A, E, T> {
    pub fn argument(err: ValueError, action: &str, name: &str) -> Self {
        Self::boundary(err, name, || Self::ArgumentType {
            action: action.into(),
            param: name.into(),
        })
    }
    pub fn write(err: ValueError, name: &str) -> Self {
        Self::boundary(err, name, || Self::SlotType { slot: name.into() })
    }
    fn boundary(err: ValueError, name: &str, wrong_type: impl FnOnce() -> Self) -> Self {
        match err {
            ValueError::Type => wrong_type(),
            ValueError::NonFinite => Self::NonFiniteValue { name: name.into() },
            ValueError::StringTooLong => Self::StringTooLong { name: name.into() },
        }
    }
}

/// The core's one NaN: quiet, with a clear sign and no payload, as the reference has one
/// (LLP 1190 C10). The processor and the compiler choose the bits of a NaN a step
/// computes; a number is made this where it is retained or encoded, not by the step.
pub const ONE_NAN: u64 = 0x7ff8_0000_0000_0000;

/// A number's bits as the core retains and encodes them.
pub fn held_bits(n: f64) -> u64 {
    if n.is_nan() {
        ONE_NAN
    } else {
        n.to_bits()
    }
}
