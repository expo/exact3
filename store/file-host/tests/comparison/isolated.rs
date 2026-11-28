//! Strict replies at fixed arrival times with the worker free to serve between requests.

use super::{
    session::Session,
    split::{emit_windows, Batches, ServiceWindow, STRICT_BATCHES},
    values::Revisions,
    workload::{edit_batch, shape, Reading},
};
use exact_store_api::Store;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) struct Schedule {
    pub width: u32,
    pub count: u32,
    pub interval_ms: u64,
}

fn work_until(store: &mut Session<'_, impl Store>, arrival: Instant) -> ServiceWindow {
    let mut window = ServiceWindow::default();
    while Instant::now() < arrival {
        let (more, end, call) = store.maintain_counted_at().unwrap();
        window.background_wait = end.saturating_duration_since(arrival).min(call.time());
        window.calls.push(call);
        if !more {
            window.idle = end <= arrival;
            break;
        }
    }
    std::thread::sleep(arrival.saturating_duration_since(Instant::now()));
    window
}

pub(super) fn measure(
    reading: Reading<'_>,
    store: &mut Session<'_, impl Store>,
    schedule: Schedule,
    mut revisions: Revisions,
) {
    let Schedule {
        width,
        count,
        interval_ms,
    } = schedule;
    let phase = format!("isolated-{width}");
    let period = Duration::from_millis(interval_ms);
    let shape = shape(reading.shape);
    let mut next = None;
    let mut batches = Batches::default();
    let mut windows = Vec::new();
    for n in 0..count {
        let revision = STRICT_BATCHES + n + 1;
        let batch = edit_batch(shape, &mut revisions, reading.edits, width, n, revision);
        let (arrival, background_wait) = match next {
            Some(arrival) => {
                let window = work_until(store, arrival);
                let wait = window.background_wait;
                windows.push(window);
                (arrival, wait)
            }
            None => (Instant::now(), Duration::ZERO),
        };
        batches
            .0
            .push(store.commit_counted_since(&batch, arrival, background_wait));
        if n + 1 < count {
            next = Some(
                arrival
                    .checked_add(period)
                    .expect("choose a shorter interval"),
            );
        }
    }
    assert_eq!(windows.len(), count as usize - 1);
    reading.detail(
        &format!("{phase}-schedule"),
        format_args!(r#""rows_per_batch":{width},"interval_ms":{interval_ms}"#),
    );
    batches.emit(reading, &phase, u64::from(width), count as usize);
    emit_windows(reading, &format!("{phase}-between"), &windows);
}
