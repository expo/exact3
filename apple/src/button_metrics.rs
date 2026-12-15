//! The UI lends no control to layout. Ownership of one immutable Core Text snapshot
//! moves through the worker mailbox, then to the leaves of a single session.
use super::{c_void, CoreEngine, Metrics, SessionState, Verdict};
use exact_core::layout_seam::ButtonMetrics;

pub type Measure =
    unsafe extern "C" fn(*mut c_void, u32, u32, *const u8, usize, i32, i32, i32, *mut Metrics);

pub type Symbol = unsafe extern "C" fn(*mut c_void, *const u8, usize, *mut Metrics);

pub struct Snapshot {
    symbol: Option<Symbol>,
    generation: u64,
    context: *mut c_void,
    measure: Measure,
    release: unsafe extern "C" fn(*mut c_void),
}

// SAFETY: take requires immutable, worker-safe storage and callbacks. No UIKit
// object is retained by the context, including when a queued update is discarded.
unsafe impl Send for Snapshot {}

impl Drop for Snapshot {
    fn drop(&mut self) {
        unsafe { (self.release)(self.context) }
    }
}

impl Snapshot {
    /// # Safety
    /// context transfers once. Both callbacks must be safe on the receiving thread.
    pub unsafe fn take(
        generation: u64,
        context: *mut c_void,
        measure: Measure,
        symbol: Option<Symbol>,
        release: unsafe extern "C" fn(*mut c_void),
    ) -> Self {
        Self {
            generation,
            context,
            measure,
            symbol,
            release,
        }
    }

    pub fn install(self, engine: &mut CoreEngine) -> Verdict {
        let owner = std::rc::Rc::new(self);
        let symbols = owner.clone();
        engine.set_button_metrics(ButtonMetrics::with_symbols(
            owner.generation,
            move |request| {
                let [style, size] = request.configuration;
                let [width, height] = request.symbol;
                let mut answer = Metrics {
                    width: f32::NAN,
                    height: f32::NAN,
                    baseline: f32::NAN,
                };
                // The borrowed title and output are valid for this synchronous call only.
                unsafe {
                    (owner.measure)(
                        owner.context,
                        style,
                        size,
                        request.title.as_ptr(),
                        request.title.len(),
                        width,
                        height,
                        request.width.unwrap_or(-1),
                        &mut answer,
                    );
                }
                [answer.width, answer.height, answer.baseline]
            },
            move |role| {
                let symbol = symbols.symbol?;
                let mut answer = Metrics {
                    width: 0.,
                    height: 0.,
                    baseline: 0.,
                };
                unsafe {
                    symbol(symbols.context, role.as_ptr(), role.len(), &mut answer);
                }
                (answer.width > 0. && answer.height > 0.).then_some((answer.width, answer.height))
            },
        ))
    }
}

/// # Safety
/// raw is an exclusive direct Core session. The context transfers as in Snapshot::take.
#[no_mangle]
pub unsafe extern "C" fn exact_session_button_metrics(
    raw: *mut c_void,
    generation: u64,
    context: *mut c_void,
    measure: Measure,
    symbol: Option<Symbol>,
    release: unsafe extern "C" fn(*mut c_void),
) -> bool {
    let snapshot = Snapshot::take(generation, context, measure, symbol, release);
    let session = &mut *raw.cast::<SessionState<CoreEngine>>();
    let settle = session.settler();
    let result = session
        .engine()
        .and_then(|loaded| match snapshot.install(&mut loaded.engine) {
            Verdict::Idle => Ok(()),
            Verdict::Accepted => {
                settle(loaded);
                Ok(())
            }
            verdict => Err(format!(
                "button measurements refused ({verdict:?}); recapture the session environment"
            )),
        });
    session.record(result)
}
