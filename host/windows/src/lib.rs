//! Windows CPU comparison arm (LLP 1197 D1 and D4). One engine per window.
pub use display::{Frame, Held, Host};

pub enum Input {
    Size(u32, u32),
    Down(i32, i32),
    Up(i32, i32),
    Cancel,
    Wheel(i32, i32, f32),
    Stroke(&'static str, Held, bool),
    Expose,
    Tick,
    Close,
}

pub fn dispatch(
    host: &mut Host,
    input: Input,
    mut show: impl FnMut(Frame) -> Result<Frame, String>,
) -> Result<bool, String> {
    let expose = matches!(input, Input::Expose);
    match input {
        Input::Size(w, h) => {
            if w != 0 && h != 0 && (w, h) != host.size() {
                host.resize((w, h))?;
            }
        }
        Input::Down(x, y) => host.pointer_down(x as f32, y as f32)?,
        Input::Up(x, y) => host.pointer_up(x as f32, y as f32)?,
        Input::Cancel => host.pointer_leave(),
        Input::Wheel(x, y, dy) => host.wheel(x as f32, y as f32, dy)?,
        Input::Stroke(key, held, repeat) => {
            if host.stroke(key, held, repeat)? != display::After::Stay {
                return Ok(false);
            }
        }
        Input::Close => return Ok(false),
        Input::Expose | Input::Tick => (),
    }
    if expose && !host.stale() {
        if let Some(previous) = host.presented() {
            show(previous.frame.clone())?;
        }
    }
    // Acknowledging a frame can release a queued revision. Show that one
    // before sleeping for the next input, too.
    while host.stale() {
        let mut painted = host.stage();
        if painted.controls.iter().any(|control| {
            host.snapshot()
                .item(control.node)
                .is_some_and(|item| item.node.flags & exact_scene::flag::EDITABLE != 0)
        }) {
            return Err(
                "this Windows trial has no text services yet; use a page without fields".into(),
            );
        }
        painted.frame = show(painted.frame)?;
        host.present(painted)?;
    }
    Ok(true)
}
