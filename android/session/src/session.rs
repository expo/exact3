use crate::boot::{Boot, Measured};
use crate::{App, RevisionView};
use exact_core_plan::Links;
use exact_engine_api::{Acknowledgement, Event, Verdict, Viewport};
use exact_engine_worker::{Notification, Published, Sequence, Worker};
use exact_scene::{Header, Revision, Snapshot};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

// Reserve one worker queue slot for settling the only outstanding revision.
const INPUT_CAPACITY: usize = 64;

pub struct Session {
    owner: ThreadId,
    state: Option<State>,
}

struct State {
    closed: Arc<Mutex<bool>>,
    live: Option<Revision>,
    ticket_key: u128,
    awaiting_whole: bool,
    snapshot: Snapshot,
    worker: Worker<Boot>,
    #[cfg(test)]
    work: tests::Work,
}

impl Drop for State {
    fn drop(&mut self) {
        *self.closed.lock().unwrap() = true;
        // The live ranges and snapshot drop before the worker requests its detached stop.
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Loan {
    pub ticket: u128,
    pub header: Header,
}

pub struct Drain {
    pub revision: Result<Option<Loan>, String>,
    pub notifications: Vec<Notification>,
}

impl Session {
    fn start(
        construct: impl FnOnce() -> Boot + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let mut key = [0; 16];
        getrandom::fill(&mut key).map_err(|why| format!("create a revision ticket key: {why}"))?;
        let closed = Arc::new(Mutex::new(false));
        let gate = closed.clone();
        let worker = Worker::start(INPUT_CAPACITY + 1, construct, move || {
            let closed = gate.lock().unwrap();
            if !*closed {
                wake();
            }
        })
        .map_err(|e| format!("start the session's engine thread: {e}"))?;
        Ok(Self {
            owner: thread::current().id(),
            state: Some(State {
                closed,
                live: None,
                ticket_key: u128::from_le_bytes(key),
                awaiting_whole: false,
                snapshot: Snapshot::default(),
                worker,
                #[cfg(test)]
                work: tests::Work::default(),
            }),
        })
    }

    fn check_thread(&self) -> Result<(), String> {
        (thread::current().id() == self.owner)
            .then_some(())
            .ok_or_else(|| "use the session on its creating thread".into())
    }

    fn open(&mut self) -> Result<&mut State, String> {
        self.check_thread()?;
        self.state.as_mut().ok_or_else(closed)
    }
}

fn closed() -> String {
    "create a new session; this session is closed".into()
}

/// Width and height are physical pixels. Density converts them to points.
/// The palette is reserved for Android colour resolution. Wake schedules a host
/// turn and must return promptly without waiting for or calling into the session.
#[allow(clippy::too_many_arguments)]
pub fn session_create(
    app: &Arc<App>,
    links: Links,
    id: u64,
    width: f32,
    height: f32,
    density: f32,
    font_scale: f32,
    palette: [u32; 24],
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<Session, String> {
    session_create_product::<true, true, { u32::MAX }>(
        app, links, id, width, height, density, font_scale, palette, wake,
    )
}

#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn session_create_product<const EDITS: bool, const ROUTES: bool, const SELECT: u32>(
    app: &Arc<App>,
    links: Links,
    id: u64,
    width: f32,
    height: f32,
    density: f32,
    font_scale: f32,
    _palette: [u32; 24],
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<Session, String> {
    let viewport = Viewport {
        width: width / density,
        height: height / density,
        font: 17. * font_scale,
    };
    if ![density, viewport.width, viewport.height, viewport.font]
        .into_iter()
        .all(|n| n.is_finite() && n > 0.)
    {
        return Err("supply positive finite viewport, density and font scale".into());
    }
    let app = app.clone();
    Session::start(
        move || Boot::from_product::<EDITS, ROUTES, SELECT>(&app, links, id, viewport, Measured),
        wake,
    )
}

pub fn session_destroy(session: &mut Session) -> Result<(), String> {
    session.check_thread()?;
    session.state.take().map(drop).ok_or_else(closed)
}

pub fn session_drain(session: &mut Session) -> Result<Drain, String> {
    let state = session.open()?;
    #[cfg(test)]
    tests::count(&mut state.work.drains);
    let published = state.worker.drain();
    Ok(state.receive(published))
}

impl State {
    fn receive(&mut self, published: Published<exact_core_engine::Capability>) -> Drain {
        let revision = if !published.work.is_empty() || !published.cancelled.is_empty() {
            Err("this Android session cannot deliver capability replies".into())
        } else {
            published
                .revision
                .and_then(|r| r.map(|r| self.present(r)).transpose())
        };
        Drain {
            revision,
            notifications: published.notifications,
        }
    }

    fn present(&mut self, revision: Revision) -> Result<Loan, String> {
        if self.live.is_some() {
            return Err("acknowledge the live revision before taking another".into());
        }
        let header = revision.header;
        #[cfg(test)]
        tests::count(&mut self.work.applies);
        if let Err(why) = self.snapshot.apply(&revision) {
            self.post_settlement(header, false)
                .map_err(|error| format!("{why}; could not request a whole revision: {error}"))?;
            return Err(why);
        }
        self.live = Some(revision);
        Ok(Loan {
            header,
            ticket: self.ticket(header.revision),
        })
    }

    fn post_settlement(&mut self, header: Header, ok: bool) -> Result<Sequence, String> {
        #[cfg(test)]
        tests::count(&mut self.work.settlements);
        let ack = Acknowledgement::new(header.session, header.revision, header.generation);
        let posted = if ok {
            self.worker.acknowledge(ack)
        } else {
            self.worker.refuse(ack)
        };
        let sequence = posted.map_err(post_error)?;
        if !ok || header.whole != 0 {
            self.awaiting_whole = !ok;
        }
        Ok(sequence)
    }

    fn ticket(&self, revision: u64) -> u128 {
        self.ticket_key ^ u128::from(revision)
    }

    fn revision(&self, ticket: u128) -> Result<&Revision, String> {
        self.live
            .as_ref()
            .filter(|r| self.ticket(r.header.revision) == ticket)
            .ok_or_else(|| "use the live revision handle returned by this session's drain".into())
    }
}

pub fn session_revision(session: &Session, ticket: u128) -> Result<RevisionView<'_>, String> {
    session.check_thread()?;
    let state = session.state.as_ref().ok_or_else(closed)?;
    state.revision(ticket).map(RevisionView)
}

/// Acknowledgements currently carry scene identity only. Apply duration is
/// accepted here for hosts that measure it.
pub fn session_acknowledge(
    session: &mut Session,
    ticket: u128,
    revision: u64,
    generation: u32,
    _apply_micros: u64,
    ok: bool,
) -> Result<Sequence, String> {
    let state = session.open()?;
    let header = state.revision(ticket)?.header;
    if (header.revision, header.generation) != (revision, generation) {
        return Err("acknowledge the live revision and generation returned by drain".into());
    }
    let sequence = state.post_settlement(header, ok)?;
    state.live = None;
    Ok(sequence)
}

impl Drain {
    /// Packed little-endian drain control record returned in a read-only direct buffer.
    /// A u8 presence tag (0 or 1) precedes the optional u128 ticket, low word first.
    /// Next come u64 diagnostic byte length and u64 notification count, then the
    /// diagnostic's UTF-8 bytes and the notifications in worker order.
    ///
    /// Each notification starts with a u8 tag. Tag 0 is a verdict: u64 sequence,
    /// u8 code in `Verdict::ALL` order, and a length-prefixed UTF-8 repair.
    /// Tag 1 is an open result: u64 sequence, u8 success (1 or 0), then the
    /// length-prefixed URL on success, or u8 location reason in enum order and
    /// length-prefixed detail and repair on refusal. Tag 2 is a stop: u8 panic
    /// flag, u64 unrun count and that many u64 sequences. Length prefixes are u64.
    pub fn control_record(&self) -> Vec<u8> {
        let loan = self.revision.as_ref().ok().and_then(Option::as_ref);
        let mut bytes = vec![u8::from(loan.is_some())];
        if let Some(loan) = loan {
            bytes.extend(loan.ticket.to_le_bytes());
        }
        let diagnostic = self.revision.as_ref().err().map_or("", String::as_str);
        count(&mut bytes, diagnostic.len());
        count(&mut bytes, self.notifications.len());
        bytes.extend(diagnostic.as_bytes());
        for notification in &self.notifications {
            match notification {
                Notification::Verdict { sequence, verdict } => {
                    bytes.push(0);
                    bytes.extend(sequence.to_le_bytes());
                    bytes.push(*verdict as u8);
                    text(&mut bytes, verdict.fix());
                }
                Notification::Opened { sequence, result } => {
                    bytes.push(1);
                    bytes.extend(sequence.to_le_bytes());
                    bytes.push(u8::from(result.is_ok()));
                    match result {
                        Ok(url) => text(&mut bytes, url),
                        Err(refusal) => {
                            bytes.push(refusal.reason as u8);
                            text(&mut bytes, &refusal.detail);
                            text(&mut bytes, refusal.fix);
                        }
                    }
                }
                Notification::Stopped { unrun, panicked } => {
                    bytes.push(2);
                    bytes.push(u8::from(*panicked));
                    count(&mut bytes, unrun.len());
                    for sequence in unrun {
                        bytes.extend(sequence.to_le_bytes());
                    }
                }
            }
        }
        bytes
    }
}

fn count(bytes: &mut Vec<u8>, n: usize) {
    bytes.extend((n as u64).to_le_bytes());
}

fn text(bytes: &mut Vec<u8>, text: &str) {
    count(bytes, text.len());
    bytes.extend(text.as_bytes());
}

/// One kind byte and exactly its payload, in little-endian order.
/// Kind 0 is Press with one u32 scene node. Kind 1 is Back with no payload.
pub fn session_post_input(session: &mut Session, bytes: &[u8]) -> Result<Sequence, String> {
    let state = session.open()?;
    let input = match bytes {
        [0, a, b, c, d] => {
            if state.awaiting_whole {
                return Err("acknowledge the recovery whole before pressing a node".into());
            }
            let node = u32::from_le_bytes([*a, *b, *c, *d]);
            let shown = state
                .snapshot
                .item(node)
                .ok_or("press a node in the applied revision")?;
            Event::Shown {
                revision: state.snapshot.header.revision,
                generation: shown.node.generation,
                input: Box::new(Event::Press { node }),
            }
        }
        [1] => Event::Back,
        [0 | 1, ..] => return Err("send Press with four node bytes or Back without payload".into()),
        _ => return Err("send input kind 0 (Press) or 1 (Back)".into()),
    };
    #[cfg(test)]
    tests::count(&mut state.work.posts);
    state.worker.post_reserving_slot(input).map_err(post_error)
}

fn post_error(verdict: Verdict) -> String {
    format!("{verdict:?}: {}", verdict.fix())
}

#[cfg(test)]
mod tests;
