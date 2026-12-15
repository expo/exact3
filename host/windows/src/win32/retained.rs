//! A checked source for the native upload and a single retry on device loss.
pub(super) fn pitch(width: u32, height: u32, pixels: usize) -> Result<u32, String> {
    let count = (width as usize).checked_mul(height as usize);
    if pixels == 0 || count != Some(pixels) {
        return Err("frame dimensions do not match the pixel buffer".into());
    }
    width
        .checked_mul(4)
        .ok_or_else(|| "frame row exceeds the upload limit".into())
}

pub(super) fn submit<S, E>(
    slot: &mut Option<S>,
    mut open: impl FnMut() -> Result<S, E>,
    mut show: impl FnMut(&mut S) -> Result<(), E>,
    lost: impl Fn(&E) -> bool,
) -> Result<(), E> {
    let mut retried = false;
    loop {
        let surface = match slot {
            Some(s) => s,
            None => slot.insert(open()?),
        };
        let Err(error) = show(surface) else {
            return Ok(());
        };
        // A window can own only one composition target on this layer.
        *slot = None;
        if retried || !lost(&error) {
            return Err(error);
        }
        retried = true;
    }
}

/// Retain at most two extra half-size margins and eight MiB of spare
/// pixels across the two BGRA buffers.
pub(super) fn fits(capacity: (u32, u32), size: (u32, u32)) -> bool {
    let within = |have: u32, want: u32| want <= have && have - want <= want;
    let area = |(w, h): (u32, u32)| u64::from(w) * u64::from(h);
    within(capacity.0, size.0)
        && within(capacity.1, size.1)
        && area(capacity) - area(size) <= 1024 * 1024
}

/// Origin and extent of the image to upload. If cropped, its first pixel
/// also supplies the solid backdrop below it.
pub(super) fn content(width: u32, height: u32, pixels: &[u32]) -> (u32, u32, u32, u32) {
    let whole = (0, 0, width, height);
    let w = width as usize;
    let color = pixels[0];
    let block = [color; 16];
    let plain = |row: &&[u32]| {
        let mut groups = row.chunks_exact(block.len());
        groups.all(|part| part == block) && groups.remainder().iter().all(|&v| v == color)
    };
    let rows = pixels.chunks_exact(w);
    let top = rows.clone().take_while(plain).count();
    if top < 2 || width < 2 {
        return whole;
    }
    if top == height as usize {
        return (0, 0, 2, 2);
    }
    let bottom = height as usize - rows.rev().take_while(plain).count();
    let (mut left, mut right) = (w, 0);
    for row in pixels[top * w..bottom * w].chunks_exact(w) {
        if let Some(i) = row[..left].iter().position(|&v| v != color) {
            left = i;
        }
        if let Some(i) = row[right..].iter().rposition(|&v| v != color) {
            right += i + 1;
        }
        if left == 0 && right == w {
            break;
        }
    }
    // A scaled pixel can sample a neighbour along the far edge. Keep
    // the whole 2 by 2 footprint solid, including at odd window sizes.
    // Leave a complete final source stride even
    // when the last changed pixel is on the bottom edge.
    if bottom == height as usize {
        left = 0;
    }
    if right - left < 2 {
        left = left.saturating_sub(1);
        right = right.max(left + 2);
    }
    let y = top - 2;
    let size = (right - left, bottom - y);
    if size.0 * size.1 > pixels.len() / 2 {
        return whole;
    }
    (left as u32, y as u32, size.0 as u32, size.1 as u32)
}

pub(super) fn input_driven(host: &mut display::Host, animation: Option<&super::Animation>) -> bool {
    animation.is_none() && host.deadline().is_none()
}
