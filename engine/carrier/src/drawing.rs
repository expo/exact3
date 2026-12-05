//! The drawer runs on a worker selected by the plan's registered surfaces.
use exact_canvas::{Causes, Frame, Rgba};
use exact_engine_api::host_seams::DataSource;
use exact_engine_api::{DrawCause, DrawFailure, DrawList, DrawRequest, Reply};
use exact_logic_abi::draw::{draw_request, read_draw_reply, Recorders};
use exact_logic_abi::Session;
use exact_plan::Value;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{
    mpsc::{self, SyncSender, TrySendError},
    Arc,
};

const CAPACITY: usize = 16;

/// Ordered work for one session's drawing carrier.
#[derive(Debug)]
pub enum DrawWork<C> {
    Draw(DrawRequest<C>),
    Retire(u64),
}

/// A posting proxy for a data crate's Canvas 2D drawer.
pub struct DrawCarrier<C> {
    send: SyncSender<DrawWork<C>>,
    reply: Arc<dyn Fn(C, Reply) + Send + Sync>,
    stopped: Arc<AtomicBool>,
    room: Arc<AtomicUsize>,
}

impl<C> Drop for DrawCarrier<C> {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

impl<C: Send + 'static> DrawCarrier<C> {
    /// Start a drawer for one engine incarnation. The worker owns the data source.
    /// `reply` must enqueue a later turn without blocking or panicking, even after the
    /// engine closes.
    /// An unwinding panic stops the executor and fails the current and queued draws.
    /// A panic under the release profile aborts the host. Use a separate process, as
    /// for queries, if the carrier must survive a panic.
    ///
    /// Dropping the proxy does not join the worker. It stops new draws and fails queued
    /// ones when the active call returns. The queue holds at most sixteen items. An
    /// active call has no in-process time limit and cannot be interrupted. A deadline
    /// requires a supervised process. The engine rejects late replies after retirement.
    pub fn start<D: DataSource>(
        data: impl FnOnce() -> D + Send + 'static,
        reply: impl Fn(C, Reply) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        Self::start_checked(data, |_| Ok(()), reply, || {})
    }

    /// Validate a completed recording before reporting it. Notify the posting
    /// thread when a dequeue makes room in a full queue.
    pub fn start_checked<D: DataSource>(
        data: impl FnOnce() -> D + Send + 'static,
        check: fn(&DrawList) -> Result<(), String>,
        reply: impl Fn(C, Reply) + Send + Sync + 'static,
        freed: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let (send, receive) = mpsc::sync_channel(CAPACITY);
        let room = Arc::new(AtomicUsize::new(CAPACITY));
        let slots = Arc::clone(&room);
        let stopped = Arc::new(AtomicBool::new(false));
        let worker = Arc::clone(&stopped);
        let reply = Arc::new(reply);
        let settled = Arc::clone(&reply);
        std::thread::Builder::new()
            .name("exact.draw".into())
            .spawn(move || {
                let mut executor = catch_unwind(AssertUnwindSafe(|| {
                    let data = data();
                    let roster = data.canvas_surfaces().into_iter().collect();
                    (Session::new(data), roster)
                }))
                .ok();
                if executor.is_none() {
                    worker.store(true, Ordering::Release);
                }
                let mut recorders = BTreeMap::new();
                for work in receive {
                    if slots.fetch_add(1, Ordering::Release) == 0 {
                        freed();
                    }
                    match work {
                        DrawWork::Draw(request) => {
                            let failure = |why| {
                                Err(DrawFailure::Unavailable(format!(
                                    "{}: {why}",
                                    request.surface
                                )))
                            };
                            let result = match executor.as_mut() {
                                Some((session, roster)) if !worker.load(Ordering::Acquire) => {
                                    catch_unwind(AssertUnwindSafe(|| {
                                        let drawing =
                                            record(session, &mut recorders, roster, &request)?;
                                        if let Err(error) = check(&drawing) {
                                            recorders.remove(&request.recorder);
                                            return Err(DrawFailure::Drawer(error));
                                        }
                                        Ok(drawing)
                                    }))
                                    .unwrap_or_else(|_| {
                                        worker.store(true, Ordering::Release);
                                        failure("drawer panicked")
                                    })
                                }
                                _ => failure("drawing executor stopped"),
                            };
                            settled(request.capability, Reply::Drawn(result));
                        }
                        DrawWork::Retire(recorder) => {
                            recorders.remove(&recorder);
                        }
                    }
                }
            })
            .map_err(|e| format!("the drawing worker did not start: {e}"))?;
        Ok(Self {
            send,
            reply,
            stopped,
            room,
        })
    }

    /// Space for retries on the sole posting thread. A stopped worker can
    /// settle every waiting draw immediately with a terminal failure.
    pub fn room(&self) -> usize {
        if self.stopped.load(Ordering::Acquire) {
            usize::MAX
        } else {
            self.room.load(Ordering::Acquire)
        }
    }

    /// Post without waiting. A full queue reports draw backpressure through the
    /// reply callback, or returns a retirement to be retried in order.
    pub fn post(&self, work: DrawWork<C>) -> Result<(), TrySendError<DrawWork<C>>> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(TrySendError::Disconnected(work));
        }
        if self
            .room
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |room| {
                room.checked_sub(1)
            })
            .is_err()
        {
            return match work {
                DrawWork::Draw(request) => {
                    (self.reply)(request.capability, Reply::Drawn(Err(DrawFailure::Full)));
                    Ok(())
                }
                work => Err(TrySendError::Full(work)),
            };
        }
        let result = self.send.try_send(work);
        if result.is_err() {
            self.room.fetch_add(1, Ordering::Release);
        }
        result
    }
}

fn record<D: DataSource, C>(
    session: &mut Session<D>,
    recorders: &mut BTreeMap<u64, Recorders>,
    roster: &BTreeMap<String, usize>,
    request: &DrawRequest<C>,
) -> Result<DrawList, DrawFailure> {
    let arity = roster
        .get(&request.surface)
        .ok_or_else(|| DrawFailure::UnknownSurface(request.surface.clone()))?;
    let Ok(Value::List(args)) = Value::from_bytes(&request.args) else {
        return Err(DrawFailure::Unavailable(
            "draw arguments are not a list".into(),
        ));
    };
    if args.len() != *arity || (!request.names.is_empty() && request.names.len() != args.len()) {
        return Err(DrawFailure::Drawer(format!(
            "{} expects {arity} arguments, received {}",
            request.surface,
            args.len()
        )));
    }
    let (width, height, scale) = (
        f64::from(request.content.width),
        f64::from(request.content.height),
        request.scale,
    );
    let frame = Frame {
        time: request.time_ms,
        mounted: request.mounted_ms,
        cause: match request.cause {
            DrawCause::Mount => Causes::MOUNT,
            DrawCause::Arguments => Causes::ARGS,
            DrawCause::Geometry => Causes::SIZE,
            DrawCause::Style => Causes::STYLE,
        },
        width,
        height,
        scale,
        pixel_width: (width * scale).round() as u32,
        pixel_height: (height * scale).round() as u32,
    };
    let bytes = draw_request(&exact_engine_api::host_seams::DrawRequest {
        canvas: request.recorder,
        generation: request.identity.generation,
        seq: request.identity.version,
        surface: &request.surface,
        args: &args,
        names: &request.names,
        frame,
        current_color: request.environment.current_color.map(|[r, g, b, a]| Rgba {
            r,
            g,
            b,
            a: f64::from(a) / 255.,
        }),
        rtl: request.environment.rtl,
        p3: request.environment.p3,
    })
    .map_err(DrawFailure::Unavailable)?;
    session
        .draw(recorders.entry(request.recorder).or_default(), &bytes)
        .map_err(DrawFailure::Unavailable)?;
    let reply = read_draw_reply(session.output()).map_err(DrawFailure::Unavailable)?;
    if let Some(error) = reply.error {
        recorders.remove(&request.recorder);
        return Err(DrawFailure::Drawer(error));
    }
    Ok(DrawList {
        lists: reply.lists,
        wants_frame: reply.wants_frame,
    })
}
