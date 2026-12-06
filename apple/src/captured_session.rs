//! Session storage shared by the selected UIKit entries and image companion.
use super::*;

#[path = "captured_drive.rs"]
mod drive;
#[cfg(exact_native)]
#[path = "captured_native.rs"]
mod native;
#[cfg(exact_native)]
#[path = "captured_viewport.rs"]
mod viewport;

pub struct Session<E: Engine> {
    engine: Option<SessionLoader<E>>,
    error: String,
    carried: BTreeMap<String, Exchange>,
    output: String,
    settle: fn(&mut SessionLoader<E>),
    turns: TurnRetention,
}

impl<E: Engine> Session<E> {
    pub fn prepared<const OPEN: bool>(engine: E) -> Result<Self, String> {
        Self::prepare(engine, OPEN)
    }

    #[doc(hidden)]
    pub fn prepare(engine: E, open: bool) -> Result<Self, String> {
        let mut engine: SessionLoader<E> =
            Loaded::with_turn_count(engine, Faults::default(), BODY_CEILING, |engine| {
                engine.next_turn_index() as usize
            });
        if open {
            engine.open("/").map_err(|e| format!("{e:?}"))?;
        }
        Ok(Self {
            engine: Some(engine),
            error: String::new(),
            carried: BTreeMap::new(),
            output: String::new(),
            settle: |_| {},
            turns: TurnRetention::Forgetting,
        })
    }
}

impl<E: Engine> Session<E> {
    /// Borrow the pending refusal for the companion bounds check.
    pub fn image_error(&mut self) -> &mut String {
        &mut self.error
    }

    /// A platform adapter lends its reply bytes until the next session output.
    pub fn output(&mut self, value: String) -> &[u8] {
        self.output = value;
        self.output.as_bytes()
    }

    #[doc(hidden)]
    pub fn failed(error: String) -> Self {
        Self {
            engine: None,
            error,
            carried: BTreeMap::new(),
            output: String::new(),
            settle: |_| {},
            turns: TurnRetention::Forgetting,
        }
    }

    #[doc(hidden)]
    pub fn settler(&self) -> impl FnOnce(&mut SessionLoader<E>) + use<E> {
        let (turns, hook) = (self.turns, self.settle);
        move |loaded| turns.settle(loaded, hook)
    }

    #[doc(hidden)]
    pub fn run(&mut self) -> bool {
        let settle = self.settler();
        let result = self.engine().and_then(|e| {
            let verdict = e.run();
            settle(e);
            match verdict {
                Verdict::Accepted | Verdict::Idle | Verdict::Dropped => Ok(()),
                v => Err(format!("turn {v:?}; inspect the engine record")),
            }
        });
        self.record(result)
    }

    pub fn open(&mut self, original: &str) -> bool {
        let settle = self.settler();
        let url = original.strip_prefix("exact3://").unwrap_or(original);
        let result = self.engine().and_then(|e| {
            e.open(url)
                .map_err(|e| format!("unknown location {original}: {e:?}; open exact3:///"))?;
            settle(e);
            Ok(())
        });
        self.record(result)
    }

    #[doc(hidden)]
    pub fn keep_turns(&mut self) {
        self.turns = TurnRetention::Keeping;
    }

    #[doc(hidden)]
    pub fn read_turns(&mut self) {
        if !matches!(self.turns, TurnRetention::Keeping) {
            self.turns = TurnRetention::Reading;
        }
    }

    #[doc(hidden)]
    pub fn finish_reading_turns(&mut self) {
        if matches!(self.turns, TurnRetention::Reading) {
            self.turns = TurnRetention::Forgetting;
        }
    }

    #[doc(hidden)]
    pub fn record_acknowledgement(&mut self, result: Result<(), String>) -> bool {
        if result.is_err() {
            self.finish_reading_turns();
        }
        self.record(result)
    }

    #[doc(hidden)]
    pub fn error_output(&mut self) -> &[u8] {
        self.output = std::mem::take(&mut self.error);
        self.output.as_bytes()
    }

    /// Borrow the session engine exclusively for one platform turn.
    pub fn engine(&mut self) -> Result<&mut SessionLoader<E>, String> {
        self.engine
            .as_mut()
            .ok_or("session did not boot; recreate it with a valid plan".into())
    }
    pub fn resize(&mut self, width: f32, height: f32, font: f32) -> Result<(), String> {
        let v = self.engine()?.resize(Viewport {
            width,
            height,
            font,
        });
        if v == Verdict::Accepted {
            Ok(())
        } else {
            Err(format!(
                "resize {v:?}; supply positive finite viewport and body font"
            ))
        }
    }
    pub fn record(&mut self, result: Result<(), String>) -> bool {
        let (accepted, error) = match result {
            Ok(()) => (true, String::new()),
            Err(error) => (false, error),
        };
        self.error = error;
        accepted
    }

    pub fn take(&mut self) -> Option<Revision> {
        match self.engine().and_then(Engine::take_revision) {
            Ok(r) => r,
            Err(e) => {
                self.error = e;
                None
            }
        }
    }
    pub fn post(&mut self, event: Event) -> bool {
        let result = self.engine().and_then(|e| {
            let v = e.post(event);
            if v == Verdict::Queued {
                Ok(())
            } else {
                Err(format!("post {v:?}; retry input when the queue has room"))
            }
        });
        self.record(result)
    }
}
#[doc(hidden)]
pub unsafe fn read<'a>(bytes: *const u8, len: usize) -> Result<&'a str, String> {
    super::read(bytes, len)
}

#[doc(hidden)]
#[macro_export]
macro_rules! core_entries {
    ($prefix:literal, $engine:ty) => {
        /// # Safety
        /// All pointers belong to the current exclusive UIKit session turn.
        #[export_name = concat!($prefix, "identifiers")]
        pub unsafe extern "C" fn exact_session_identifiers(
            raw: *mut c_void,
            cursor: *mut $crate::identifiers::Cursor,
            context: *mut c_void,
            receive: $crate::identifiers::Receive,
        ) -> *mut $crate::identifiers::Cursor {
            let session = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            if let Ok(loaded) = session.engine() {
                return $crate::identifiers::read(&loaded.engine, cursor, context, receive);
            }
            cursor
        }

        /// # Safety
        /// Session is live and exclusive; URL is readable for len.
        #[export_name = concat!($prefix, "open")]
        pub unsafe extern "C" fn exact_session_open(
            raw: *mut c_void,
            url: *const u8,
            len: usize,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            match $crate::captured_session::read(url, len) {
                Ok(url) => s.open(url),
                Err(e) => s.record(Err(e)),
            }
        }
        /// # Safety
        /// Session is live and exclusive.
        #[export_name = concat!($prefix, "resize")]
        pub unsafe extern "C" fn exact_session_resize(
            raw: *mut c_void,
            width: f32,
            height: f32,
            font: f32,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let r = s.resize(width, height, font);
            s.record(r)
        }
        /// # Safety
        /// Session is live and exclusive. Called only after a completed platform pop.
        #[export_name = concat!($prefix, "back")]
        pub unsafe extern "C" fn exact_session_back(raw: *mut c_void) -> bool {
            (*raw.cast::<$crate::captured_session::Session<$engine>>()).post(Event::Back)
        }
        /// # Safety
        /// Session is live and exclusive. Called after UIKit dismisses a modal controller stack.
        #[export_name = concat!($prefix, "dismiss_modal")]
        pub unsafe extern "C" fn exact_session_dismiss_modal(
            raw: *mut c_void,
            _modal_root_visit: u64,
            count: u32,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            for _ in 0..count.max(1) {
                if !s.post(Event::Back) {
                    return false;
                }
            }
            true
        }
        /// # Safety
        /// Session is live and exclusive. The posted turn is separate from the control's action.
        #[export_name = concat!($prefix, "run")]
        pub unsafe extern "C" fn exact_session_run(raw: *mut c_void) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            s.run()
        }
        /// # Safety
        /// Session is live and exclusive. Call before the first development drive.
        #[export_name = concat!($prefix, "keep_turns")]
        pub unsafe extern "C" fn exact_session_keep_turns(raw: *mut c_void) {
            (*raw.cast::<$crate::captured_session::Session<$engine>>()).keep_turns();
        }
        /// # Safety
        /// Session and acknowledgement are live; session is exclusive.
        #[export_name = concat!($prefix, "acknowledge")]
        pub unsafe extern "C" fn exact_session_acknowledge(
            raw: *mut c_void,
            ack: *const Acknowledgement,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let r = s.engine().and_then(|e| match e.acknowledge(*ack) {
                Verdict::Accepted => Ok(()),
                v => Err(format!(
                    "acknowledgement {v:?}; acknowledge the revision presented"
                )),
            });
            s.record_acknowledgement(r)
        }
        /// # Safety
        /// Session is exclusive and len writable; drains the refusal, borrowed until the next output.
        #[export_name = concat!($prefix, "error")]
        pub unsafe extern "C" fn exact_session_error(
            raw: *mut c_void,
            len: *mut usize,
        ) -> *const u8 {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let bytes = s.error_output();
            *len = bytes.len();
            bytes.as_ptr()
        }
        /// # Safety
        /// Session is live and exclusive. Release each nonnull revision once.
        #[export_name = concat!($prefix, "take")]
        pub unsafe extern "C" fn exact_session_take(raw: *mut c_void) -> *mut c_void {
            (*raw.cast::<$crate::captured_session::Session<$engine>>())
                .take()
                .map_or(ptr::null_mut(), |r| Box::into_raw(Box::new(r)).cast())
        }
        /// # Safety
        /// Session is null or an unfreed pointer from create.
        #[export_name = concat!($prefix, "free")]
        pub unsafe extern "C" fn exact_session_free(raw: *mut c_void) {
            if !raw.is_null() {
                drop(Box::from_raw(
                    raw.cast::<$crate::captured_session::Session<$engine>>(),
                ));
            }
        }
        /// # Safety
        /// Session and acknowledgement are live; session is exclusive.
        #[export_name = concat!($prefix, "refuse")]
        pub unsafe extern "C" fn exact_session_refuse(
            raw: *mut c_void,
            ack: *const Acknowledgement,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let r = s.engine().and_then(|e| match e.refuse(*ack) {
                Verdict::Accepted => Ok(()),
                v => Err(format!("refusal {v:?}; refuse the revision in flight")),
            });
            s.record(r)
        }
    };
}

#[cfg(exact_native)]
pub use native::native_input;

#[cfg(not(exact_core_product))]
impl<S: exact_engine_interim::Answering> Session<exact_engine_interim::Calling<S>> {
    #[doc(hidden)]
    pub fn field_edit_queued(&self, target: Target) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|loaded| loaded.engine.field_edit_queued(target))
    }
}

#[cfg(exact_core_product)]
impl Session<crate::CoreEngine> {
    #[doc(hidden)]
    pub fn field_edit_queued(&self, target: Target) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|loaded| loaded.engine.field_edit_queued(target))
    }
}
