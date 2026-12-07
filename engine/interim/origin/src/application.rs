//! The application hooks composed with the collection's own transaction and window hooks.
use super::{Answering, Application, OriginSource};
use exact_plan::{Plan, Value};
use exact_runner::runner::OriginHooks;
use exact_runner::{
    exact_canvas as canvas,
    request::{Launch, Preload},
    Answer, BackgroundState, DataError, DataSource, Dispatch, DrawRequest, Drawn, InFlight,
    Interrupt, ModuleIdentity, Native, Outcome, Overlaid, Placement, Request, SharedSecrets,
    SnapshotModule, Store, Target, Write,
};
use std::{path::PathBuf, sync::Arc};

// Keep the signatures together so each hook shows exactly which source owns it.
macro_rules! forward_application {
    ($(fn $name:ident(& $receiver:ident $($self:ident)? $(, $arg:ident: $ty:ty)* $(,)?) $(-> $out:ty)?;)*) => {
        $(fn $name(& $receiver $($self)? $(, $arg: $ty)*) $(-> $out)? {
            forward_application!(@receiver $receiver $($self)?).application.$name($($arg),*)
        })*
    };
    (@receiver $self:ident) => { $self };
    (@receiver mut $self:ident) => { $self };
}

impl<A: Application> DataSource for OriginSource<A> {
    fn selects_timer_index() -> bool {
        A::selects_timer_index()
    }

    fn numbered_subscriptions() -> bool {
        A::numbered_subscriptions()
    }

    fn answers_accounts() -> bool {
        A::answers_accounts()
    }

    fn header_secret(&self, store: &Store, name: &str) -> Option<String> {
        self.application.header_secret(store, name)
    }

    forward_application! {
        fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError>;
        fn prepare_snapshot(
            &mut self,
            module: Option<SnapshotModule<'_>>,
            deadline: std::time::Instant,
        ) -> Result<(), DataError>;
        fn take_storage_changed(&mut self) -> bool;
        fn note_storage_changed(&mut self);
        fn set_document_owner(&mut self, owner: u64);
        fn render_web(&mut self);
        fn configure_storage(
            &mut self,
            data: PathBuf,
            cache: PathBuf,
            temporary: PathBuf,
        ) -> Result<(), DataError>;
        fn configure_secrets(
            &mut self,
            secrets: Arc<dyn SharedSecrets>,
        ) -> Result<(), DataError>;
        fn continuation(&mut self, token: u64) -> Option<Box<dyn FnOnce() -> Outcome + Send>>;
        fn host_continuation(&self, token: u64) -> bool;
        fn placement(&self) -> Placement;
        fn dispatch(&mut self, token: u64, store: &Store) -> Dispatch;
        fn release(&mut self, store: &Store) -> Vec<(u64, Dispatch)>;
        fn discard(&mut self, token: u64);
        fn keeps_sent(&self, fetch: u64) -> bool;
        fn module_delivery(
            &mut self,
            store: &mut Store,
            token: u64,
            outcome: Outcome,
        ) -> Result<Option<Request>, DataError>;
        fn background(&mut self, store: &Store) -> Option<Request>;
        fn background_landed(
            &mut self,
            store: &Store,
            outcome: Outcome,
        ) -> Result<Option<Request>, DataError>;
        fn timer_before_reply(
            &mut self,
            store: &Store,
            in_flight: InFlight<'_>,
            fetch: Option<u64>,
        ) -> Option<(u64, Request)>;
        fn module_landed(
            &mut self,
            store: &mut Store,
            token: u64,
            outcome: Outcome,
        ) -> Result<(), DataError>;
        fn background_state(&self) -> Option<BackgroundState>;
        fn take_logs(&mut self) -> Vec<String>;
        fn take_aborted(&mut self) -> Vec<u64>;
        fn parse_tool(
            &mut self,
            fetch: Option<u64>,
            continuation: Option<u64>,
            store: &mut Store,
            source: &str,
            args: &[Value],
            outcome: Outcome,
        ) -> Result<Answer, DataError>;
        fn module_identity(&self, source: &str) -> Option<ModuleIdentity>;
        fn abort_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>);
        fn activate(&mut self) -> Result<(), DataError>;
        fn activate_for_validation(&mut self) -> Result<(), DataError>;
        fn preload(&self) -> Result<bool, DataError>;
        fn when_preloaded(&self, wake: Box<dyn FnOnce() + Send>);
        fn app_id(&self) -> &str;
        fn answer(
            &mut self,
            store: &mut Store,
            source: &str,
            args: &[Value],
        ) -> Result<Answer, DataError>;
        fn parse(
            &mut self,
            store: &mut Store,
            source: &str,
            args: &[Value],
            outcome: Outcome,
        ) -> Result<Answer, DataError>;
        fn answer_for(
            &mut self,
            target: Target,
            store: &mut Store,
            source: &str,
            args: &[Value],
        ) -> Result<Answer, DataError>;
        fn parse_for(
            &mut self,
            target: Target,
            store: &mut Store,
            source: &str,
            args: &[Value],
            outcome: Outcome,
        ) -> Result<Answer, DataError>;
        fn grants(&self) -> &str;
        fn launch(&self) -> Option<Launch>;
        fn preloads(&self) -> &[Preload];
        fn revision(&self) -> Option<&str>;
        fn bind(&mut self, plan: &Plan);
        fn adopt(&mut self, source: &str, args: &[Value], value: &Value);
        fn forgotten(&mut self, store: &Store, in_flight: &[InFlight<'_>]);
        fn overlay(
            &mut self,
            source: &str,
            args: &[Value],
            answer: &Value,
            writes: &[Write<'_>],
        ) -> Result<Option<Overlaid>, DataError>;
        fn interrupt(&self) -> Option<Interrupt>;
        fn native(&self) -> Option<Native>;
        fn ready(&self) -> bool;
        fn canvas_surfaces(&self) -> Vec<(String, usize)>;
        fn draw_2d(
            &mut self,
            surface: &str,
            args: &[Value],
            ctx: &canvas::Context2d,
            frame: &canvas::Frame,
        ) -> Result<bool, canvas::DrawError>;
        fn draw(
            &mut self,
            request: &DrawRequest<'_>,
            ctx: &canvas::Context2d,
        ) -> Drawn;
        fn canvases_retired(&mut self, retired: &[(u64, u32)]);
        fn more_for(&mut self, target: Target) -> Vec<Request>;
        fn parse_fetch_for(
            &mut self,
            target: Target,
            fetch: Option<u64>,
            store: &mut Store,
            source: &str,
            args: &[Value],
            outcome: Outcome,
        ) -> Result<Option<Answer>, DataError>;
    }

    fn replacement(&self, plan: &[u8], receipt: &str, module: Vec<u8>) -> Result<Self, DataError> {
        if self.state.is_some() {
            return Err(DataError::Unavailable(
                "a live origin collection cannot replace its app source. Restart the session."
                    .into(),
            ));
        }
        let application = self.application.replacement(plan, receipt, module)?;
        Ok(Self {
            application,
            ..Self::fresh()
        })
    }

    /// Every runner commit ends here: one that stood keeps its staged points for the
    /// public turn, a refused one drops them.
    fn keep_sent(
        &mut self,
        store: &Store,
        let_go: &[InFlight<'_>],
        refused: bool,
    ) -> Vec<Option<u64>> {
        if let Some(state) = self.state.as_deref_mut() {
            state.concluded(refused);
        }
        self.application.keep_sent(store, let_go, refused)
    }

    fn origin_hooks() -> Option<OriginHooks<Self>> {
        Some(OriginHooks::new(
            |source| source.capture,
            |source| source.state.as_deref(),
            |source| source.state.as_deref_mut(),
        ))
    }
}
