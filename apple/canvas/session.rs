//! The selected Apple session owns one engine incarnation and its drawer.
use super::{c_void, ptr, slice, PlatformStyledMeasure, Revision, Session, StyledMeasure};
use exact_engine_api::{
    Acknowledgement, CanvasAcknowledgement, DrawBox, DrawFailure, Draws, Engine, Reply, Verdict,
    Viewport,
};
use exact_engine_carrier::{DrawCarrier, DrawWork};
use exact_engine_interim::{Drawing, DrawingCapability};
use std::{
    collections::VecDeque,
    sync::{
        mpsc::{self, Receiver, TrySendError},
        Arc,
    },
};

#[cfg(all(exact_app_calls, any(exact_canvas_field_events, exact_canvas_seek)))]
pub type InputSource = exact_engine_interim::CapturedAppSources<
    { cfg!(exact_canvas_seek) },
    { cfg!(exact_canvas_field_events) },
>;
#[cfg(all(
    exact_app_calls,
    not(any(exact_canvas_field_events, exact_canvas_seek))
))]
pub type InputSource = exact_engine_interim::AppSources;
#[cfg(all(
    not(exact_app_calls),
    any(exact_canvas_field_events, exact_canvas_seek)
))]
pub(crate) type InputSource = exact_engine_interim::CapturedInputs<
    { cfg!(exact_canvas_seek) },
    { cfg!(exact_canvas_field_events) },
>;
#[cfg(all(
    not(exact_app_calls),
    not(any(exact_canvas_field_events, exact_canvas_seek))
))]
pub(crate) type InputSource = exact_engine_interim::Declared;

#[cfg(exact_app_calls)]
pub type Interim = Drawing<InputSource>;
#[cfg(not(exact_app_calls))]
#[doc(hidden)]
pub type Interim = Drawing<InputSource>;

type WakeCallback = extern "C" fn(usize);
type ReplyChannel = (DrawingCapability, Reply);

struct Wake {
    context: usize,
    signal: WakeCallback,
    release: WakeCallback,
}

impl Drop for Wake {
    fn drop(&mut self) {
        (self.release)(self.context);
    }
}

pub(crate) struct SessionDrawing {
    worker: DrawCarrier<DrawingCapability>,
    replies: Receiver<ReplyChannel>,
    retirements: VecDeque<u64>,
    acknowledgement: Option<(Acknowledgement, CanvasAcknowledgement)>,
    #[cfg(exact_canvas_measure)]
    work: [usize; 5],
}

impl SessionDrawing {
    fn pump(&mut self, engine: &mut Interim) -> Result<(), String> {
        while let Ok((capability, reply)) = self.replies.try_recv() {
            #[cfg(exact_canvas_measure)]
            {
                self.work[1] += 1;
            }
            engine.deliver(&capability, reply);
        }
        self.retirements.extend(engine.take_draw_retirements());
        while let Some(recorder) = self.retirements.pop_front() {
            match self.worker.post(DrawWork::Retire(recorder)) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    self.retirements.push_front(recorder);
                    return Ok(());
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.retirements.clear();
                    break;
                }
            }
        }
        engine.draw_queue_room(self.worker.room());
        for request in engine.take_draws()? {
            #[cfg(exact_canvas_measure)]
            {
                self.work[0] += 1;
            }
            if let Err(TrySendError::Disconnected(DrawWork::Draw(request))) =
                self.worker.post(DrawWork::Draw(request))
            {
                engine.deliver(
                    &request.capability,
                    Reply::Drawn(Err(DrawFailure::Unavailable(
                        "the drawing worker stopped".into(),
                    ))),
                );
            }
        }
        Ok(())
    }

    fn take(&mut self, engine: &mut Interim) -> Result<Option<Frame>, String> {
        self.pump(engine)?;
        let Some(frame) = engine.take_canvas_revision()? else {
            return Ok(None);
        };
        #[cfg(exact_canvas_measure)]
        {
            self.work[2] += frame.drawings.len();
        }
        let drawing_only = frame.scene.header.whole == 0 && engine.drawing_only();
        let mut rows = Vec::with_capacity(frame.drawings.len());
        for drawing in frame.drawings {
            let mut row = Row::blank(
                drawing.identity.node,
                drawing.identity.generation,
                drawing.content,
                String::new(),
            );
            row.meta.reset = u32::from(drawing.reset);
            row.meta.scale = drawing.scale;
            let result = match engine.draw_failure(row.meta.node) {
                Some(DrawFailure::Drawer(error) | DrawFailure::Unavailable(error)) => {
                    Err(error.clone())
                }
                Some(DrawFailure::UnknownSurface(_)) => Err("the drawer is not registered".into()),
                Some(DrawFailure::Full) => unreachable!("queue pressure publishes no row"),
                None => lower(&drawing.list.lists),
            };
            match result {
                Ok(commands) => row.commands = commands,
                Err(error) => {
                    let surface = engine.draw_surface(row.meta.node).unwrap_or("Canvas");
                    row.error = format!("{surface}: {error}");
                    eprintln!("{}", row.error);
                }
            }
            #[cfg(exact_canvas_measure)]
            {
                self.work[3] += row.commands.len();
            }
            rows.push(row);
        }
        let header = frame.scene.header;
        let ack = Acknowledgement::new(header.session, header.revision, header.generation);
        self.acknowledgement = Some((ack, frame.acknowledgement));
        Ok(Some(Frame {
            scene: frame.scene,
            rows,
            drawing_only,
        }))
    }
}

use super::canvas_commands::{lower, records, validate, Command};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RowInfo {
    node: u32,
    generation: u32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    scale: f64,
    reset: u32,
}

struct Row {
    meta: RowInfo,
    commands: Vec<Command>,
    error: String,
}

impl Row {
    fn blank(node: u32, generation: u32, box_: DrawBox, error: String) -> Self {
        Self {
            meta: RowInfo {
                node,
                generation,
                x: box_.x,
                y: box_.y,
                width: box_.width,
                height: box_.height,
                scale: 0.,
                reset: 1,
            },
            commands: Vec::new(),
            error,
        }
    }
}

struct Frame {
    scene: Revision,
    rows: Vec<Row>,
    drawing_only: bool,
}

/// # Safety
/// The caller transfers links and one retained wake context. Bytes and measure follow
/// the styled session constructor's contract. The wake callbacks may run on the worker.
pub unsafe fn create<D: exact_engine_carrier::DrawingSource>(
    data: impl FnOnce() -> D + Send + 'static,
    (bytes, len): (*const u8, usize),
    id: u64,
    viewport: Viewport,
    measure: StyledMeasure,
    links: *mut c_void,
    scale: f64,
    (context, signal, release): (usize, WakeCallback, WakeCallback),
    has_undrawn: bool,
) -> *mut c_void {
    let wake = Wake {
        context,
        signal,
        release,
    };
    let links = crate::links::Registry::<InputSource>::take(links).selected();
    let bytes = slice::from_raw_parts(bytes, len);
    let made = (|| -> Result<Session, String> {
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let bundle = executable
            .parent()
            .ok_or("the canvas host needs an app bundle")?;
        let roster = std::fs::read(bundle.join("canvas-drawers.json"))
            .map_err(|error| format!("read canvas-drawers.json: {error}; rebuild the app"))?;
        let drawers: Vec<String> =
            serde_json::from_slice(&roster).map_err(|error| error.to_string())?;
        let drawers: Vec<_> = drawers.iter().map(String::as_str).collect();
        let worlds: Vec<String> = std::fs::read(bundle.join("worlds.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
            .unwrap_or_default();
        let worlds: Vec<_> = worlds.iter().map(String::as_str).collect();
        let plan = exact_plan::Plan::decode(bytes).map_err(|error| error.to_string())?;
        for canvas in plan
            .nodes
            .iter()
            .filter(|node| node.node_type == exact_kernel::NodeType::Canvas as u8)
        {
            let name = canvas
                .surface
                .map(|surface| plan.str(plan.surface(surface).name))
                .unwrap_or("");
            if !drawers.contains(&name)
                && !worlds.contains(&name)
                && (!has_undrawn || name.is_empty())
            {
                return Err(format!(
                    "UIKit cannot present Canvas surface `{name}`; register its 2D drawer and rebuild"
                ));
            }
        }
        let core = exact_engine_interim::Calling::from_styled_plan_selected::<true>(
            bytes,
            id,
            Box::new(PlatformStyledMeasure(measure)),
            viewport,
            links,
        )?;
        let incarnation = exact_engine_api::DrawSession::new(id).advance();
        let engine = Drawing::new(core, incarnation, &drawers, scale)?;
        let (send, replies) = mpsc::channel();
        let wake = Arc::new(wake);
        let freed = Arc::clone(&wake);
        let worker = DrawCarrier::start_checked(
            data,
            |drawing| {
                for list in &drawing.lists {
                    records(list)?.iter().try_for_each(validate)?;
                }
                Ok(())
            },
            move |capability, reply| {
                if send.send((capability, reply)).is_ok() {
                    wake.signal();
                }
            },
            move || freed.signal(),
        )?;
        let mut session = Session::prepared::<false>(engine)?;
        session.canvas = Some(SessionDrawing {
            worker,
            replies,
            retirements: VecDeque::new(),
            acknowledgement: None,
            #[cfg(exact_canvas_measure)]
            work: [0; 5],
        });
        Ok(session)
    })();
    match made {
        Ok(session) => Box::into_raw(Box::new(session)).cast(),
        Err(error) => {
            eprintln!("canvas host refused: {error}");
            ptr::null_mut()
        }
    }
}

impl Wake {
    fn signal(&self) {
        (self.signal)(self.context);
    }
}

/// # Safety
/// Session is live and exclusive. Each returned frame is released once.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_take(raw: *mut c_void) -> *mut c_void {
    let session = &mut *raw.cast::<Session>();
    match session
        .canvas
        .as_mut()
        .unwrap()
        .take(&mut session.engine.as_mut().unwrap().engine)
    {
        Ok(frame) => frame.map_or(ptr::null_mut(), |frame| {
            Box::into_raw(Box::new(frame)).cast()
        }),
        Err(error) => {
            session.error = error;
            ptr::null_mut()
        }
    }
}

/// # Safety
/// Frame is live and the output count is writable.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_scene(
    raw: *const c_void,
    count: *mut usize,
    drawing_only: *mut bool,
) -> *const c_void {
    let frame = &*raw.cast::<Frame>();
    *count = frame.rows.len();
    *drawing_only = frame.drawing_only;
    ptr::from_ref(&frame.scene).cast()
}

/// # Safety
/// Frame is live. Outputs are writable. Row index is less than the count from exact_canvas_scene.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_row(
    raw: *const c_void,
    index: usize,
    meta: *mut RowInfo,
    count: *mut usize,
) -> *const Command {
    let row = &(&*raw.cast::<Frame>()).rows[index];
    *meta = row.meta;
    *count = row.commands.len();
    row.commands.as_ptr()
}

/// # Safety
/// Frame is live. Index is in range and count writable.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_row_error(
    raw: *const c_void,
    index: usize,
    count: *mut usize,
) -> *const u8 {
    let error = &(&*raw.cast::<Frame>()).rows[index].error;
    *count = error.len();
    error.as_ptr()
}

/// # Safety
/// Frame is an unfreed result from exact_canvas_take.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_free(raw: *mut c_void) {
    drop(Box::from_raw(raw.cast::<Frame>()));
}

/// # Safety
/// Session is live and exclusive and the acknowledgement is readable.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_settle(
    raw: *mut c_void,
    shown: *const Acknowledgement,
    refused: bool,
) -> bool {
    let session = &mut *raw.cast::<Session>();
    let drawing = session.canvas.as_mut().unwrap();
    let Some((ack, scoped)) = &drawing.acknowledgement else {
        return session.record(Err("no Canvas publication awaits presentation".into()));
    };
    if *ack != *shown {
        return session.record(Err(
            "the Canvas acknowledgement names a different scene".into()
        ));
    }
    let engine = &mut session.engine.as_mut().unwrap().engine;
    let verdict = if refused {
        engine.refuse_canvas(scoped)
    } else {
        engine.acknowledge_canvas(scoped)
    };
    if verdict != Verdict::Accepted {
        return session.record(Err(format!(
            "Canvas presentation {verdict:?}; settle the current frame"
        )));
    }
    drawing.acknowledgement = None;
    true
}

/// # Safety
/// Session is live and exclusive.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_appearance(raw: *mut c_void, dark: bool) -> bool {
    let session = &mut *raw.cast::<Session>();
    match session
        .engine()
        .and_then(|engine| engine.engine.set_platform_dark(dark))
    {
        Ok(changed) => changed,
        Err(error) => {
            session.error = error;
            true
        }
    }
}

/// # Safety
/// Session is live and exclusive. Bytes contain a UTF-8 test id.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_test_node(
    raw: *mut c_void,
    bytes: *const u8,
    len: usize,
) -> u32 {
    let session = &mut *raw.cast::<Session>();
    let id = match std::str::from_utf8(slice::from_raw_parts(bytes, len)) {
        Ok(id) => id.to_owned(),
        Err(_) => return 0,
    };
    let result = session.engine().ok().and_then(|engine| {
        engine
            .sync(exact_engine_api::Question::Find { test_id: id })
            .ok()
    });
    match result {
        Some(exact_engine_api::Answered::Node(Some(node))) => node,
        _ => 0,
    }
}

/// # Safety
/// Session is live and output is writable for five counters.
#[cfg(exact_canvas_measure)]
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_work(raw: *const c_void, out: *mut usize) {
    let session = &*raw.cast::<Session>();
    let work = &session
        .canvas
        .as_ref()
        .expect("Canvas measurement needs its selected session")
        .work;
    ptr::copy_nonoverlapping(work.as_ptr(), out, work.len());
}

/// # Safety
/// Session, snapshot and revision are live and exclusive. Revision is the scene
/// of a drawing-only frame.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_apply_drawing(
    _session: *mut c_void,
    held: *mut c_void,
    revision: *const c_void,
) -> bool {
    let held = &mut *held.cast::<super::Held>();
    #[cfg(exact_canvas_measure)]
    let before = held.scene.copied_side_rows;
    let accepted = held.apply_drawing(&*revision.cast::<Revision>());
    #[cfg(exact_canvas_measure)]
    {
        let session = &mut *_session.cast::<Session>();
        session.canvas.as_mut().unwrap().work[4] += held.scene.copied_side_rows - before;
    }
    accepted
}

/// Check a new pair of backing bitmaps against the runner's native canvas policy.
#[no_mangle]
pub extern "C" fn exact_canvas_backing_limit(
    width: u64,
    height: u64,
    charged: u64,
    physical: u64,
) -> u32 {
    let limits = exact_runner::Limits::native(physical, true);
    if width.max(height) > u64::from(limits.max_side) {
        1
    } else if width * height > limits.max_area {
        2
    } else if charged.saturating_add(8 * width * height) > limits.budget {
        3
    } else {
        0
    }
}

/// # Safety
/// The session is live.
#[cfg(exact_canvas_images)]
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_waiting_on_mount(raw: *const c_void) -> bool {
    let session = &*raw.cast::<Session>();
    session
        .engine
        .as_ref()
        .is_some_and(|loaded| loaded.engine.waiting_on_canvas_mount())
}

/// # Safety
/// The session and snapshot are live, and the records and their arena are readable.
#[cfg(exact_canvas_images)]
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_image_sizes(
    raw: *mut c_void,
    snapshot: *const c_void,
    records: *const exact_scene::NaturalImageSize,
    count: usize,
    arena: *const u8,
    bytes: usize,
) -> bool {
    let session = &mut *raw.cast::<Session>();
    if count == 0 {
        return true;
    }
    if snapshot.is_null() || records.is_null() || (arena.is_null() && bytes != 0) {
        return session.record(Err(
            "image sizes need the shown snapshot and their source arena".into(),
        ));
    }
    let held = &*snapshot.cast::<super::snapshot::Held>();
    let records = slice::from_raw_parts(records, count);
    let arena = if bytes == 0 {
        &[]
    } else {
        slice::from_raw_parts(arena, bytes)
    };
    let result = session.engine().and_then(|loaded| {
        match loaded.engine.image_sizes(&held.scene, records, arena) {
            Verdict::Accepted | Verdict::Idle | Verdict::Dropped => Ok(()),
            reason => Err(format!(
                "image size {reason:?}; report dimensions for the shown source"
            )),
        }
    });
    session.record(result)
}

#[cfg(exact_canvas_field_events)]
mod shown_native {
    use super::*;
    use exact_engine_api::{Event, ShownIdentity, ShownInput, ShownInputs};
    use exact_scene::Target;

    /// # Safety
    /// The session is live and exclusive. Release the returned identity once.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_shown_identity(raw: *mut c_void) -> *mut ShownIdentity {
        let session = &mut *raw.cast::<Session>();
        session.engine().map_or(ptr::null_mut(), |engine| {
            Box::into_raw(Box::new(engine.engine.shown_identity()))
        })
    }

    /// # Safety
    /// Both identities refer to live records.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_shown_identity_same(
        first: *const ShownIdentity,
        second: *const ShownIdentity,
    ) -> bool {
        *first == *second
    }

    /// # Safety
    /// The identity was returned by exact_canvas_shown_identity and has not been released.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_shown_identity_release(raw: *mut ShownIdentity) {
        drop(Box::from_raw(raw));
    }

    /// # Safety
    /// Session is exclusive. Target and identity are live and queued is writable.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_post_press(
        raw: *mut c_void,
        target: *const Target,
        identity: *const ShownIdentity,
        queued: *mut bool,
    ) -> bool {
        post_input(
            raw,
            *target,
            *identity,
            Ok(Event::Press {
                node: (*target).node,
            }),
            &mut *queued,
        )
    }

    /// # Safety
    /// As for exact_canvas_post_press, and value contains len readable bytes.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_post_text(
        raw: *mut c_void,
        target: *const Target,
        identity: *const ShownIdentity,
        value: *const u8,
        len: usize,
        queued: *mut bool,
    ) -> bool {
        let target = *target;
        let event = crate::captured_session::read(value, len).map(|text| Event::Text {
            node: target.node,
            text: text.into(),
        });
        post_input(raw, target, *identity, event, &mut *queued)
    }

    /// # Safety
    /// Session is exclusive. Target and identity are live and queued is writable.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_post_submit(
        raw: *mut c_void,
        target: *const Target,
        identity: *const ShownIdentity,
        queued: *mut bool,
    ) -> bool {
        let target = *target;
        post_input(
            raw,
            target,
            *identity,
            Ok(Event::Submit { target }),
            &mut *queued,
        )
    }

    /// # Safety
    /// Session is exclusive. Target and identity are live, value is readable for len, and queued is writable.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_post_native(
        raw: *mut c_void,
        target: *const Target,
        identity: *const ShownIdentity,
        kind: u32,
        request: u64,
        value: *const u8,
        len: usize,
        queued: *mut bool,
    ) -> bool {
        let target = *target;
        let session = &mut *raw.cast::<Session>();
        let input = session.engine().and_then(|loaded| {
            crate::captured_session::native_input(
                target,
                kind,
                request,
                value,
                len,
                loaded.engine.key_payload_bound(),
            )
        });
        post_input(raw, target, *identity, input, &mut *queued)
    }

    unsafe fn post_input(
        raw: *mut c_void,
        target: Target,
        identity: ShownIdentity,
        input: Result<impl Into<ShownInput>, String>,
        queued: &mut bool,
    ) -> bool {
        let session = &mut *raw.cast::<Session>();
        *queued = false;
        let result = input.and_then(|event| {
            Ok(session.engine()?.engine.post_shown(
                identity,
                target.revision,
                target.generation,
                event,
            ))
        });
        match result {
            Ok(Verdict::Queued) => {
                *queued = true;
                true
            }
            Ok(Verdict::WrongSession | Verdict::StaleGeneration) => true,
            Ok(verdict) => session.record(Err(format!(
                "shown input {verdict:?}; inspect the event record"
            ))),
            Err(error) => session.record(Err(error)),
        }
    }

    /// # Safety
    /// Session is exclusive and ran is writable.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_run_native(raw: *mut c_void, ran: *mut bool) -> bool {
        let session = &mut *raw.cast::<Session>();
        *ran = false;
        let settle = session.settler();
        let result = session.engine().map(|engine| {
            let verdict = engine.run();
            *ran = verdict == Verdict::Accepted;
            if *ran || verdict == Verdict::CommitRefused {
                settle(engine);
            }
            verdict
        });
        match result {
            Ok(Verdict::Dropped | Verdict::WrongSession | Verdict::StaleGeneration) => true,
            Ok(Verdict::Accepted | Verdict::Idle) => session.record(Ok(())),
            Ok(verdict) => {
                session.record(Err(format!("turn {verdict:?}; inspect the engine record")))
            }
            Err(error) => session.record(Err(error)),
        }
    }

    /// # Safety
    /// As for exact_canvas_post_press, and value contains len readable bytes.
    #[no_mangle]
    pub unsafe extern "C" fn exact_canvas_post_text_with_capture(
        raw: *mut c_void,
        target: *const Target,
        identity: *const ShownIdentity,
        value: *const u8,
        len: usize,
        secure_at_capture: bool,
        queued: *mut bool,
    ) -> bool {
        let target = *target;
        let input = crate::captured_session::read(value, len)
            .map(|text| ShownInput::text(target.node, text.into(), secure_at_capture));
        post_input(raw, target, *identity, input, &mut *queued)
    }
}

#[cfg(all(test, exact_canvas_field_events))]
#[path = "session_inputs_tests.rs"]
mod session_inputs_tests;

#[cfg(exact_native)]
crate::native_input_installers!(
    "exact_canvas_",
    Session,
    install_field_policy,
    install_field_submit,
    install_key_receiver,
    install_hover_receiver,
);

/// # Safety
/// Session is live and exclusive. This asks about the queue after the frame was taken.
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_field_edit_queued(
    raw: *mut c_void,
    node: u32,
    generation: u32,
) -> bool {
    (*raw.cast::<Session>()).field_edit_queued(node, generation)
}
