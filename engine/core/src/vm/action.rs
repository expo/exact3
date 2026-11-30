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
