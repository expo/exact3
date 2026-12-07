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
    window_io: crate::window::WindowIo,
}

impl<E: Engine> Session<E> {
    pub fn prepared<const OPEN: bool>(engine: E) -> Result<Self, String> {
        Self::prepare(engine, OPEN)
    }

    #[doc(hidden)]
    pub fn prepare(engine: E, open: bool) -> Result<Self, String> {
        Self::prepare_with_url(engine, open.then_some("/"))
    }

    #[doc(hidden)]
    pub fn prepare_with_url(engine: E, open_url: Option<&str>) -> Result<Self, String> {
        let mut engine: SessionLoader<E> =
            Loaded::with_turn_count(engine, Faults::default(), BODY_CEILING, |engine| {
                engine.next_turn_index() as usize
            });
        if let Some(url) = open_url {
            engine.open(url).map_err(|e| format!("{e:?}"))?;
        }
        Ok(Self {
            engine: Some(engine),
            error: String::new(),
            carried: BTreeMap::new(),
            output: String::new(),
            settle: |_| {},
            turns: TurnRetention::Forgetting,
            window_io: crate::window::WindowIo::default(),
        })
    }

    #[doc(hidden)]
    pub fn window_io(&mut self) -> &mut crate::window::WindowIo {
        &mut self.window_io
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
            window_io: crate::window::WindowIo::default(),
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
        let fallback = if self.error.is_empty() {
            "session did not boot; recreate it with a valid plan".into()
        } else {
            self.error.clone()
        };
        self.engine.as_mut().ok_or(fallback)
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
            modal_root_visit: u64,
            count: u32,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            #[cfg(exact_core_product)]
            {
                let _ = count;
                s.post(Event::DismissModal { modal_root_visit })
            }
            #[cfg(not(exact_core_product))]
            {
                if count <= 1 {
                    return s.post(Event::DismissModal { modal_root_visit });
                }
                for _ in 0..count {
                    if !s.post(Event::Back) {
                        return false;
                    }
                }
                true
            }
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

/// Multi-window, split/fold geometry, auth-fence, and NavSnapshot C ABI exports for
/// captured-input Apple sessions (`LLP 1212.003` D1/D2).
#[macro_export]
macro_rules! window_entries {
    ($prefix:literal, $engine:ty) => {
        #[export_name = concat!($prefix, "set_webpage_origin")]
        pub unsafe extern "C" fn exact_session_set_webpage_origin(
            raw: *mut c_void,
            bytes: *const u8,
            len: usize,
        ) {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let origin = if bytes.is_null() || len == 0 {
                None
            } else {
                $crate::captured_session::read(bytes, len)
                    .ok()
                    .map(str::to_owned)
            };
            #[cfg(exact_core_product)]
            if let Ok(loaded) = s.engine() {
                loaded.engine.set_webpage_origin(origin);
            }
            #[cfg(not(exact_core_product))]
            let _ = (s, origin);
        }

        #[export_name = concat!($prefix, "set_dual_screen")]
        pub unsafe extern "C" fn exact_session_set_dual_screen(
            raw: *mut c_void,
            dual_screen: bool,
        ) {
            exact_session_set_fold_geometry(raw, dual_screen, 0, 0);
        }

        #[export_name = concat!($prefix, "set_fold_geometry")]
        pub unsafe extern "C" fn exact_session_set_fold_geometry(
            raw: *mut c_void,
            dual_screen: bool,
            hinge_x: u32,
            hinge_w: u32,
        ) {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            #[cfg(exact_core_product)]
            if let Ok(loaded) = s.engine() {
                loaded
                    .engine
                    .set_fold_geometry(dual_screen, hinge_x, hinge_w);
            }
            #[cfg(not(exact_core_product))]
            let _ = (s, dual_screen, hinge_x, hinge_w);
        }

        #[export_name = concat!($prefix, "target_id")]
        pub unsafe extern "C" fn exact_session_target_id(
            raw: *mut c_void,
            len: *mut usize,
        ) -> *const u8 {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            #[cfg(exact_core_product)]
            let target = s
                .engine()
                .ok()
                .and_then(|loaded| loaded.engine.target_content_identifier())
                .unwrap_or_default();
            #[cfg(not(exact_core_product))]
            let target = String::new();
            let bytes = s.output(target);
            *len = bytes.len();
            if bytes.is_empty() {
                ptr::null()
            } else {
                bytes.as_ptr()
            }
        }

        #[export_name = concat!($prefix, "sync_auth_fence")]
        pub unsafe extern "C" fn exact_session_sync_auth_fence(raw: *mut c_void) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            #[cfg(exact_core_product)]
            if let Ok(loaded) = s.engine() {
                return loaded.engine.sync_auth_fence();
            }
            #[cfg(not(exact_core_product))]
            let _ = s;
            false
        }

        #[cfg(exact_apple_world)]
        #[export_name = concat!($prefix, "set_surface_record")]
        pub unsafe extern "C" fn exact_session_set_surface_record(
            raw: *mut c_void,
            name: *const u8,
            name_len: usize,
            json: *const u8,
            json_len: usize,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            if name.is_null() && name_len > 0 {
                return false;
            }
            let Ok(name) = core::str::from_utf8(if name_len == 0 {
                &[]
            } else {
                slice::from_raw_parts(name, name_len)
            }) else {
                return false;
            };
            let json = if json.is_null() {
                None
            } else {
                let Ok(text) = core::str::from_utf8(if json_len == 0 {
                    &[]
                } else {
                    slice::from_raw_parts(json, json_len)
                }) else {
                    return false;
                };
                Some(text)
            };
            #[cfg(exact_core_product)]
            if let Ok(loaded) = s.engine() {
                return loaded.engine.set_surface_record(name, json)
                    == exact_engine_api::Verdict::Accepted;
            }
            #[cfg(not(exact_core_product))]
            let _ = (s, name, json);
            false
        }

        #[cfg(exact_apple_world)]
        #[export_name = concat!($prefix, "take_surface_message")]
        pub unsafe extern "C" fn exact_session_take_surface_message(
            raw: *mut c_void,
            target_out: *mut *const u8,
            target_len_out: *mut usize,
            text_out: *mut *const u8,
            text_len_out: *mut usize,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            if !target_out.is_null() {
                *target_out = ptr::null();
            }
            if !target_len_out.is_null() {
                *target_len_out = 0;
            }
            if !text_out.is_null() {
                *text_out = ptr::null();
            }
            if !text_len_out.is_null() {
                *text_len_out = 0;
            }
            #[cfg(exact_core_product)]
            if let Some(msg) = s
                .engine()
                .ok()
                .and_then(|loaded| loaded.engine.pop_surface_message())
            {
                let io = s.window_io();
                io.intent_target = msg.target;
                io.intent_url = msg.text;
                if !target_out.is_null() {
                    *target_out = io.intent_target.as_ptr();
                }
                if !target_len_out.is_null() {
                    *target_len_out = io.intent_target.len();
                }
                if !text_out.is_null() {
                    *text_out = io.intent_url.as_ptr();
                }
                if !text_len_out.is_null() {
                    *text_len_out = io.intent_url.len();
                }
                return true;
            }
            #[cfg(not(exact_core_product))]
            let _ = s;
            false
        }

        #[export_name = concat!($prefix, "take_window_intent")]
        pub unsafe extern "C" fn exact_session_take_window_intent(
            raw: *mut c_void,
            url_out: *mut *const u8,
            url_len_out: *mut usize,
            target_out: *mut *const u8,
            target_len_out: *mut usize,
            flag_out: *mut bool,
            epoch_out: *mut u64,
        ) -> u32 {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            if !url_out.is_null() {
                *url_out = ptr::null();
            }
            if !url_len_out.is_null() {
                *url_len_out = 0;
            }
            if !target_out.is_null() {
                *target_out = ptr::null();
            }
            if !target_len_out.is_null() {
                *target_len_out = 0;
            }
            if !flag_out.is_null() {
                *flag_out = false;
            }
            if !epoch_out.is_null() {
                *epoch_out = 0;
            }
            #[cfg(exact_core_product)]
            if let Some(intent) = s
                .engine()
                .ok()
                .and_then(|loaded| loaded.engine.pop_window_intent())
            {
                match intent {
                    exact_engine_api::WindowIntent::Open {
                        url,
                        target_id,
                        reuse,
                        issued_epoch,
                    } => {
                        let io = s.window_io();
                        io.intent_url = url;
                        io.intent_target = target_id.unwrap_or_default();
                        if !url_out.is_null() {
                            *url_out = io.intent_url.as_ptr();
                        }
                        if !url_len_out.is_null() {
                            *url_len_out = io.intent_url.len();
                        }
                        if !io.intent_target.is_empty() {
                            if !target_out.is_null() {
                                *target_out = io.intent_target.as_ptr();
                            }
                            if !target_len_out.is_null() {
                                *target_len_out = io.intent_target.len();
                            }
                        }
                        if !flag_out.is_null() {
                            *flag_out = reuse;
                        }
                        if !epoch_out.is_null() {
                            *epoch_out = issued_epoch;
                        }
                        return 1;
                    }
                    exact_engine_api::WindowIntent::Close {
                        force,
                        issued_epoch,
                    } => {
                        if !flag_out.is_null() {
                            *flag_out = force;
                        }
                        if !epoch_out.is_null() {
                            *epoch_out = issued_epoch;
                        }
                        return 2;
                    }
                }
            }
            #[cfg(not(exact_core_product))]
            let _ = s;
            0
        }

        #[export_name = concat!($prefix, "export_nav")]
        pub unsafe extern "C" fn exact_session_export_nav(
            raw: *mut c_void,
            len: *mut usize,
        ) -> *const u8 {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            *len = 0;
            #[cfg(exact_core_product)]
            if let Some(bytes) = s
                .engine()
                .ok()
                .and_then(|loaded| loaded.engine.export_nav_snapshot())
            {
                let io = s.window_io();
                io.nav_bytes = bytes;
                *len = io.nav_bytes.len();
                return io.nav_bytes.as_ptr();
            }
            #[cfg(not(exact_core_product))]
            let _ = s;
            ptr::null()
        }

        #[export_name = concat!($prefix, "restore_nav")]
        pub unsafe extern "C" fn exact_session_restore_nav(
            raw: *mut c_void,
            bytes: *const u8,
            len: usize,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            if bytes.is_null() || len == 0 {
                return false;
            }
            let raw_bytes = slice::from_raw_parts(bytes, len);
            #[cfg(exact_core_product)]
            {
                let result = s
                    .engine()
                    .and_then(|loaded| loaded.engine.restore_nav_snapshot(raw_bytes));
                return s.record(result);
            }
            #[cfg(not(exact_core_product))]
            {
                let _ = (s, raw_bytes);
                false
            }
        }
    };
}
