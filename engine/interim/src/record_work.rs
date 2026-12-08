use super::*;
use std::collections::HashSet;

fn vector_bytes<T>(capacity: usize) -> usize {
    capacity * size_of::<T>()
}

fn event_bytes(event: &Event) -> usize {
    match event {
        Event::Text { text, .. } => text.capacity(),
        Event::Observed { value, .. } => value.capacity(),
        Event::Shown { input, .. } => size_of::<Event>() + event_bytes(input),
        Event::Press { .. }
        | Event::Back
        | Event::DismissModal { .. }
        | Event::Scroll { .. }
        | Event::Clock { .. } => 0,
        #[cfg(exact_native)]
        Event::Native { value, .. } => value.capacity(),
        #[cfg(exact_native)]
        Event::Submit { .. } => 0,
    }
}

#[derive(Default)]
pub(crate) struct SharedBytes {
    seen: HashSet<usize>,
    bytes: usize,
}

impl SharedBytes {
    fn visit(&mut self, value: &Value) {
        // A reference count and a length for slices, and two counts for Rc.
        let header = 2 * size_of::<usize>();
        match value {
            Value::List(items) | Value::Record(items) => {
                if self.seen.insert(items.addr()) {
                    self.bytes += header + size_of_val(items.as_slice());
                    for item in items.iter() {
                        self.visit(item);
                    }
                }
            }
            Value::Option(Some(item)) => {
                if self.seen.insert(std::rc::Rc::as_ptr(item) as usize) {
                    self.bytes += header + size_of::<Value>();
                    self.visit(item);
                }
            }
            exact_plan::str_value!() => {
                if let Value::HeapStr(_) = value {
                    if self.seen.insert(value.as_str().unwrap().as_ptr() as usize) {
                        self.bytes += header + value.as_str().unwrap().len();
                    }
                }
            }
            Value::Number(_)
            | Value::Int(_)
            | Value::Float(_)
            | Value::Bool(_)
            | Value::Unit
            | Value::Option(None) => {}
        }
    }

    fn value(&mut self, value: &KeptValue) -> usize {
        match value {
            KeptValue::Value(value) => {
                self.visit(value);
                0
            }
            KeptValue::Text(text) => text.capacity(),
        }
    }
}

impl<S: Answering<Clock = Clockless>> Interim<S> {
    /// Read the journal's allocation capacities and the backing bytes its values hold.
    /// The last field counts each shared allocation once, including values still live.
    #[doc(hidden)]
    pub fn retained_record_storage(&self) -> [usize; 4] {
        let mut shared = SharedBytes::default();
        let turns = vector_bytes::<Option<RetainedTurn<S>>>(self.turns.capacity())
            + self
                .turns
                .iter()
                .flatten()
                .map(|turn| {
                    let cause = match &turn.cause {
                        Cause::Open(text) | Cause::Edit(text) => text.capacity(),
                        Cause::Event(event) => event_bytes(event),
                        Cause::Deliver(_) => 0,
                        Cause::ClockFired(firing) => match *firing {},
                    };
                    cause
                        + turn.url.capacity()
                        + vector_bytes::<Ticket>(
                            turn.released.capacity() + turn.cancelled.capacity(),
                        )
                        + vector_bytes::<KeptWrite>(turn.writes.capacity())
                        + turn
                            .writes
                            .iter()
                            .map(|w| w.slot.capacity() + shared.value(&w.value))
                            .sum::<usize>()
                })
                .sum::<usize>();
        #[cfg(any(debug_assertions, exact_slot_tests))]
        let details = self
            .turns
            .iter()
            .flatten()
            .filter_map(|turn| turn.detail.as_ref())
            .map(|detail| detail.storage(&mut shared))
            .sum();
        #[cfg(not(any(debug_assertions, exact_slot_tests)))]
        let details = {
            assert!(
                self.map.is_none(),
                "mapped detail storage requires a development engine"
            );
            0
        };
        [
            self.turns.len() - self.forgotten_prefix,
            turns,
            details,
            shared.bytes,
        ]
    }
}

#[cfg(any(debug_assertions, exact_slot_tests))]
pub(super) fn detail_bytes(kept: &KeptDetail, shared: &mut SharedBytes) -> usize {
    fn text_bytes(detail: &Detail) -> usize {
        [&detail.target, &detail.handler, &detail.refusal]
            .into_iter()
            .flatten()
            .map(String::capacity)
            .sum::<usize>()
            + vector_bytes::<Option<String>>(detail.old.capacity())
            + detail
                .old
                .iter()
                .flatten()
                .map(String::capacity)
                .sum::<usize>()
    }
    size_of::<KeptDetail>()
        + text_bytes(&kept.detail)
        + vector_bytes::<Option<KeptValue>>(kept.old.capacity())
        + kept
            .old
            .iter()
            .flatten()
            .map(|old| shared.value(old))
            .sum::<usize>()
        + kept.text.get().map_or(0, text_bytes)
}
