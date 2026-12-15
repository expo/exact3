//! Failure boundaries for the optional Win32 tally presenter (LLP 1197 D4).
#[path = "../src/win32/retained.rs"]
mod retained;
use exact_windows::Animation;
use retained::{pitch, submit};
use std::cell::Cell;

#[test]
fn seeded_invalid_surface_cannot_reach_an_upload() {
    assert_eq!(pitch(641, 3, 1923).unwrap(), 2564);
    for (w, h, n) in [
        (0, 1, 0),
        (1, 0, 0),
        (1, 2, 1),
        (1, 2, 3),
        (1 << 30, 1, 1 << 30),
    ] {
        assert!(pitch(w, h, n).is_err());
    }
}

#[test]
fn seeded_lost_target_is_released_before_replacement() {
    struct Active<'a>(&'a Cell<bool>);
    impl Drop for Active<'_> {
        fn drop(&mut self) {
            assert!(self.0.replace(false));
        }
    }
    let active = Cell::new(true);
    let mut slot = Some(Active(&active));
    let mut attempts = 0;
    submit(
        &mut slot,
        || {
            assert!(!active.replace(true));
            Ok(Active(&active))
        },
        |_| {
            attempts += 1;
            if attempts == 1 {
                Err("lost")
            } else {
                Ok(())
            }
        },
        |error| *error == "lost",
    )
    .unwrap();
    assert_eq!(attempts, 2);
    assert!(active.get());
}

#[test]
fn seeded_persistent_loss_and_other_errors_stop_the_frame() {
    for (failure, expected) in [("lost", 2), ("bad data", 1)] {
        let mut slot = None;
        let mut attempts = 0;
        let result = submit(
            &mut slot,
            || Ok(()),
            |_| {
                attempts += 1;
                Err(failure)
            },
            |error| *error == "lost",
        );
        assert_eq!(result, Err(failure));
        assert_eq!(attempts, expected);
        assert!(slot.is_none());
    }
    let mut slot = None;
    let result = submit(
        &mut slot,
        || Err("no device"),
        |_: &mut ()| panic!("paint without a target"),
        |_| false,
    );
    assert_eq!(result, Err("no device"));
}

#[test]
fn seeded_buffer_cannot_be_too_small_or_retain_an_oversized_window() {
    use retained::fits;
    let capacity = (1280, 800);
    assert!(fits(capacity, (801, 601)));
    assert!(fits(capacity, capacity));
    assert!(!fits(capacity, (1281, 800)));
    assert!(!fits(capacity, (1279, 801)));
    assert!(!fits(capacity, (639, 800)));
    assert!(!fits(capacity, (1280, 399)));
    assert!(!fits((4096, 2160), (2048, 1080)));
    assert!(fits((100, 100), (50, 50)));
}

#[test]
fn seeded_edges_and_holes_survive_a_solid_backdrop() {
    use retained::content;
    let (w, h) = (67usize, 41usize);
    let mut pixels = vec![0xff12_3456; w * h];
    for i in [
        None,
        Some(32 + 18 * w),
        Some(31 + 23 * w),
        Some(w * 15),
        Some(w * 29 - 1),
        Some(w * h - 1),
        Some(0),
    ] {
        if let Some(i) = i {
            pixels[i] ^= 1;
        }
        let (x, y, width, height) = content(w as u32, h as u32, &pixels);
        assert!(width > 0 && height > 0);
        assert!(x + width <= w as u32 && y + height <= h as u32);
        if i == Some(31 + 23 * w) {
            assert!(width * height < (w * h / 2) as u32);
        }
        let background = pixels[y as usize * w + x as usize];
        if (width * height) < (w * h) as u32 {
            let start = y as usize * w + x as usize;
            assert!(width >= 2 && height >= 2);
            for offset in [1, w, w + 1] {
                assert_eq!(pixels[start + offset], background);
            }
        }
        for (offset, &pixel) in pixels.iter().enumerate() {
            let in_x = (x..x + width).contains(&((offset % w) as u32));
            let in_y = (y..y + height).contains(&((offset / w) as u32));
            if !(in_x && in_y) {
                assert_eq!(pixel, background);
            }
        }
    }
}

#[test]
fn seeded_animation_and_timer_keep_clocked_presentation() {
    let boot = |source| {
        let plan = contract::compile(source).unwrap();
        let mut host = exact_windows::Host::boot(plan, "/", (), (), (64, 64)).unwrap();
        host.lend_clock(Box::new(|| 0.)).unwrap();
        host
    };
    let mut still = boot(include_str!("tally.contract"));
    let animation = Animation::new(|_, _, _| Ok(None));
    assert!(!retained::input_driven(&mut still, Some(&animation)));
    assert!(retained::input_driven(&mut still, None));

    let mut ticking = boot(
        r#"component App:
  state n = 0
  task count mount:
    every(8, tick)
  action tick():
    n = n + 1
  view:
    text(`Tick ${n}`)
"#,
    );
    let deadline = ticking.deadline().unwrap();
    assert!(!retained::input_driven(&mut ticking, None));
    assert_eq!(ticking.deadline(), Some(deadline));
}
