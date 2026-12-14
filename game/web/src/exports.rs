/// Defines the plain shells from one declaration of their names and arguments.
#[doc(hidden)]
#[macro_export]
macro_rules! calls {
    ($($name:ident($s:ident $(, $arg:ident: $ty:ty)*) -> $result:ty = $body:expr;)*) => {$(
        #[doc = concat!("Session ", stringify!($name), "; poisoned calls refuse except diagnostic reads.")]
        #[cfg_attr(target_arch = "wasm32", no_mangle)]
        pub extern "C" fn $name($s: &mut $crate::Session, $($arg: $ty),*) -> $result { $body }
    )*};
}

/// Opt into background preparation of one producer's lazy pipelines on the web.
/// Supply its registered name and the vertex entry to start first.
#[macro_export]
macro_rules! export_pipeline_warmup {
    ($producer:literal, $first:literal) => {
        $crate::calls! {
            pipeline_hints(s) -> u32 = {
                let hints = s.shared().pipeline_hints($producer, $first);
                let done = hints.map(|frame| s.encode(frame, false));
                s.done(done)
            };
        }
    };
}

/// Exports one game's plain ABI. The host keeps session pointers live,
/// serializes calls, and borrows output unchanged until the terminal GPU reply.
/// `export!(Game, supplied)` exports a game that supplies content (LLP 1183.004
/// K19): `make` takes the content its history starts from before its arguments,
/// and `content` adds bytes to the world's source.
#[macro_export]
macro_rules! export {
    ($game:ty) => {
        $crate::export!(@ $game, make, load, adopt_staged, frame_default);
    };
    ($game:ty, supplied) => {
        $crate::export!(@ $game, make_supplied, load_supplied, adopt_staged_supplied, frame_default);
        $crate::calls! {
            content(s) -> u32 = s.supply();
        }
    };
    ($game:ty, custom_hooks) => {
        $crate::export!(@ $game, make, load, adopt_staged, frame_custom);
    };
    (@ $game:ty, $make:ident, $load:ident, $adopt:ident, $hooks:ident) => {
        use $crate::Session as WebSession;
        $crate::calls! {
            make(s) -> u32 = s.$make::<$game>();
            load(s) -> u32 = s.$load();
        }
        $crate::export!(@hooks $hooks);
        $crate::calls! {
            allocate(s, len: u32) -> *mut u8 = s.allocate(len);
            set_capabilities(s, bits: u32) -> () = s.set_capabilities(bits);
            attach(s, id: u32, width: f32, height: f32, scale: f32) -> u32 = s.attach(id, width, height, scale);
            resize(s, id: u32, width: f32, height: f32, scale: f32) -> u32 = s.resize(id, width, height, scale);
            detach(s, id: u32) -> u32 = s.detach(id);
            stamp(s, at: f64) -> () = s.stamp(at);
            input(s) -> u32 = s.input();
            advance(s, n: u64) -> u32 = s.advance(n);
            clock(s, how: u32) -> u32 = s.clock(how);
            report(s, id: u32, phase: f32) -> u32 = s.report(id, phase);
            hash(s) -> u32 = s.hash();
            save(s) -> u32 = s.save();
            state(s) -> u32 = s.state();
            next_tick(s) -> u64 = s.next_tick();
            panicked(s) -> bool = s.panicked();
            message(s) -> *const u8 = s.message_bytes().as_ptr();
            message_len(s) -> u32 = s.message_bytes().len() as u32;
            output(s) -> *const u8 = if s.panicked() { std::ptr::null() } else { s.output.as_ptr() };
            output_len(s) -> u32 = if s.panicked() { 0 } else { s.output.len() as u32 };
            output_arena_len(s) -> u32 = if s.panicked() { 0 } else { s.arena_len() };
            output_staged(s) -> u32 = if s.panicked() { 0 } else { s.staged() };
        }
        #[cfg(all(target_arch = "wasm32", debug_assertions))]
        $crate::calls! {
            adopt_staged(s, allow_restart: u32) -> u32 = s.$adopt::<$game>(allow_restart);
            probe_fork(s) -> u32 = s.probe_fork();
            forked_save(s) -> u32 = s.forked_save();
            commit_staged(s) -> u32 = s.commit_staged();
            save_with_content(s) -> u32 = s.save_with_content();
            reconcile_actions(s) -> u32 = s.reconcile_actions();
            holding_actions(s) -> u32 = s.holding_actions();
        }
        $crate::proof_exports!($game);
    };
    (@hooks frame_default) => {
        $crate::calls! {
            live(s, now: f64) -> u32 = s.live(now);
            frame(s, id: u32, phase: f32) -> u32 = s.frame(id, phase);
            rebuild(s, generation: u32) -> u32 = s.rebuild(generation);
        }
        /// Allocates an empty session; a second session in a wasm instance returns null.
        #[cfg_attr(target_arch = "wasm32", no_mangle)]
        pub extern "C" fn session_new(generation: u32, identity: u64) -> *mut WebSession {
            #[cfg(target_arch = "wasm32")]
            if !$crate::panic::claim() { return std::ptr::null_mut(); }
            Box::into_raw(Box::new(WebSession::new(generation, identity)))
        }
        /// Releases a healthy session; poisoned worlds are leaked.
        /// # Safety
        /// The pointer was returned by session_new and is released exactly once.
        #[cfg_attr(target_arch = "wasm32", no_mangle)]
        pub unsafe extern "C" fn session_free(s: *mut WebSession) {
            // The host owns this live Box exclusively; a poisoned world must never drop.
            if !unsafe { &*s }.panicked() { drop(unsafe { Box::from_raw(s) }); }
        }
    };
    (@hooks frame_custom) => {};
}

/// Exports look-part installation for the page build's description digest.
#[macro_export]
macro_rules! export_looks {
    ($authored:ty) => {
        #[cfg(all(target_arch = "wasm32", debug_assertions))]
        $crate::calls! { looks(s) -> u32 = s.looks::<$authored>(<$authored as $crate::core::authoring::Authored>::bake().expect("build the look rows before serving").description()); }
    };
}

/// The proof's exports (LLP 1183.009 O1): the game's hostless drive, which
/// `game/scripts/architectures` runs as wasm32. [`export!`] expands them last, in
/// the proof's build of a page's module (`--cfg exact_architecture`) and in no
/// other, so a game writes no hook and a delivery holds none. They stand after
/// everything a delivery links, so no line a delivery names moves.
#[cfg(exact_architecture)]
#[doc(hidden)]
#[macro_export]
macro_rules! proof_exports {
    ($game:ty) => {
        $crate::scenario::drive_exports!($game);
    };
}

/// Outside the proof's build a game exports no proof hook.
#[cfg(not(exact_architecture))]
#[doc(hidden)]
#[macro_export]
macro_rules! proof_exports {
    ($game:ty) => {};
}
