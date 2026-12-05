//! The origin's selected entries feed the same revision applier as any other product.
use crate::attempt::Certified;
#[cfg(feature = "startup-probe")]
use crate::probe::{EditDoor, Probe};
#[cfg(feature = "startup-probe")]
use crate::OriginEngine;
use exact_apple_session::identifiers::{self, Cursor, Receive};
use exact_engine_api::{Engine, Event, Verdict, Viewport};
use exact_scene::{Acknowledgement, Observation, Observed, Phase, Target};
#[cfg(feature = "startup-probe")]
use std::sync::Arc;
use std::{ffi::c_void, ptr, slice};

pub(super) struct Presentation {
    #[cfg(not(feature = "startup-probe"))]
    started: Certified,
    #[cfg(feature = "startup-probe")]
    started: exact_origin_start::Started<OriginEngine, EditDoor>,
    error: String,
    output: String,
    #[cfg(feature = "startup-probe")]
    pub(crate) probe: Arc<Probe>,
}

impl Presentation {
    pub(super) fn new(
        started: Certified,
        #[cfg(feature = "startup-probe")] probe: Arc<Probe>,
    ) -> *mut c_void {
        #[cfg(feature = "startup-probe")]
        let started = started.with_door(EditDoor::new);
        Box::into_raw(Box::new(Self {
            started,
            error: String::new(),
            output: String::new(),
            #[cfg(feature = "startup-probe")]
            probe,
        }))
        .cast()
    }

    pub(super) fn pump(&mut self) {
        let _settled = self.started.pump();
        #[cfg(feature = "startup-probe")]
        self.probe.settle(_settled);
        self.prune();
    }

    pub(super) fn post_released(&mut self) {
        self.started.post_released();
    }

    fn input(&mut self, target: Target, input: Event) -> bool {
        self.verdict(
            "post input against its displayed target",
            |engine| {
                engine.post(Event::Shown {
                    revision: target.revision,
                    generation: target.generation,
                    input: Box::new(input),
                })
            },
            &[Verdict::Queued],
        )
    }

    #[cfg(feature = "startup-probe")]
    pub(crate) fn probe_engine(&self) -> &exact_core_origin::Collecting {
        &self.started.engine.0
    }

    #[cfg(feature = "startup-probe")]
    pub(crate) fn probe_door(&self) -> &EditDoor {
        self.started.door()
    }

    fn run(&mut self) -> bool {
        let ran = self.verdict(
            "inspect the engine record",
            Engine::run,
            &[Verdict::Accepted, Verdict::Idle, Verdict::Dropped],
        );
        self.prune();
        ran
    }

    fn prune(&mut self) {
        let engine = &mut self.started.engine.0;
        engine.forget_turns(engine.next_turn_index());
    }

    fn call<T>(
        &mut self,
        f: impl FnOnce(&mut exact_core_origin::Collecting) -> Result<T, String>,
    ) -> Option<T> {
        let result = f(&mut self.started.engine.0);
        self.post_released();
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.error = error;
                None
            }
        }
    }

    fn verdict(
        &mut self,
        remedy: &str,
        f: impl FnOnce(&mut exact_core_origin::Collecting) -> Verdict,
        accepted: &[Verdict],
    ) -> bool {
        self.call(|engine| {
            let verdict = f(engine);
            accepted
                .contains(&verdict)
                .then_some(())
                .ok_or_else(|| format!("{verdict:?}; {remedy}"))
        })
        .is_some()
    }
}

fn read<'a>(bytes: *const u8, len: usize) -> Result<&'a str, String> {
    let bytes = if len == 0 {
        &[]
    } else {
        // The applier lends this buffer for the duration of the entry.
        unsafe { slice::from_raw_parts(bytes, len) }
    };
    std::str::from_utf8(bytes).map_err(|e| format!("{e}; supply UTF-8"))
}

macro_rules! entry {
    ($name:ident($owner:ident $(, $argument:ident : $type:ty)*) -> $out:ty $body:block) => {
        // The applier calls on main with a live, exclusive session and readable inputs.
        #[no_mangle]
        unsafe extern "C" fn $name(raw: *mut c_void, $($argument: $type),*) -> $out {
            let $owner = &mut *raw.cast::<Presentation>();
            $body
        }
    };
}

entry!(exact_origin_view_open(s, url: *const u8, len: usize) -> bool {
    s.call(|engine| {
        let url = read(url, len)?;
        engine
            .open(url.strip_prefix("exact3://").unwrap_or(url))
            .map_err(|e| format!("unknown location {url}: {e:?}; open exact3:///"))
    })
    .is_some()
});

entry!(exact_origin_view_resize(s, width: f32, height: f32, font: f32) -> bool {
    s.verdict(
        "supply positive finite viewport and body font",
        |engine| engine.resize(Viewport { width, height, font }),
        &[Verdict::Accepted],
    )
});

entry!(exact_origin_view_run(s) -> bool { s.run() });

entry!(exact_origin_view_take(s) -> *mut c_void {
    s.call(Engine::take_revision)
        .flatten()
        .map_or(ptr::null_mut(), |revision| Box::into_raw(Box::new(revision)).cast())
});

entry!(exact_origin_view_identifiers(s, cursor: *mut Cursor, context: *mut c_void, receive: Receive) -> *mut Cursor {
    identifiers::read(s.started.engine.0.core(), cursor, context, receive)
});

entry!(exact_origin_view_error(s, len: *mut usize) -> *const u8 {
    s.output = std::mem::take(&mut s.error);
    *len = s.output.len();
    s.output.as_ptr()
});

entry!(exact_origin_view_acknowledge(s, ack: *const Acknowledgement) -> bool {
    s.verdict("acknowledge the revision presented", |engine| engine.acknowledge(*ack), &[Verdict::Accepted])
});

entry!(exact_origin_view_refuse(s, ack: *const Acknowledgement) -> bool {
    s.verdict("refuse the revision in flight", |engine| engine.refuse(*ack), &[Verdict::Accepted])
});

entry!(exact_origin_view_scrolled(s, session: u64, generation: u32, target: *const Target, offset: f64) -> bool {
    let target = *target;
    let value = offset.to_string().into_bytes();
    let record = Observation {
        session,
        revision: target.revision,
        generation,
        node: target.node,
        node_generation: target.generation,
        interaction: 0,
        kind: Observed::Scroll as u32,
        phase: Phase::Changed as u32,
        value_offset: 0,
        value_count: value.len() as u32,
    };
    let sent = s.verdict(
        "check the displayed scroll target",
        |engine| engine.post(Event::Observed { record, value }),
        &[Verdict::Queued],
    );
    sent && s.run()
});

entry!(exact_origin_view_press(s, target: *const Target) -> bool {
    let target = *target;
    s.input(target, Event::Press { node: target.node })
});

entry!(exact_origin_view_text(s, target: *const Target, bytes: *const u8, len: usize) -> bool {
    let target = *target;
    match read(bytes, len) {
        Ok(text) => s.input(target, Event::Text { node: target.node, text: text.into() }),
        Err(error) => {
            s.error = error;
            false
        }
    }
});

entry!(exact_origin_view_field_edit_queued(s, node: u32, generation: u32) -> bool {
    s.started.engine.0.core().field_edit_queued(Target::new(0, node, generation))
});

/// # Safety
/// The applier owns the session, transfers it once and performs no further calls.
#[no_mangle]
unsafe extern "C" fn exact_origin_view_free(raw: *mut c_void) {
    drop(Box::from_raw(raw.cast::<Presentation>()));
}

#[cfg(test)]
#[path = "../tests/support/identifiers.rs"]
mod identifier_tests;
