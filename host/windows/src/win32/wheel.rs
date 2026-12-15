//! Sample queued wheel motion against a single displayed frame (LLP 1197 D1).
use crate::{Host, Input};

pub(super) fn sample(
    host: &mut Host,
    input: Input,
    pending: &mut Option<Input>,
    mut poll: impl FnMut() -> Option<Input>,
) -> Result<Input, String> {
    let Input::Wheel(x, y, dy) = input else {
        return Ok(input);
    };
    if host.stale() || host.deadline().is_some() {
        return Ok(input);
    }
    // Never wait to fill a sample. A busy wheel must yield to the next turn.
    let more = std::iter::from_fn(|| match poll()? {
        Input::Wheel(u, v, d) if (x, y) == (u, v) && d.signum() == dy.signum() && d != 0. => {
            Some(d)
        }
        other => {
            *pending = Some(other);
            None
        }
    });
    host.wheel_series(x as f32, y as f32, dy, more.take(63))?;
    Ok(Input::Tick)
}
