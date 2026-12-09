//! The date and viewer place as host facts, layered over [`exact_origin_state::time`]
//! with runner-only cold-share fields (`shared`, `claims`).

pub use exact_origin_state::time::{
    agent_seed, launch_clock, launch_place, launch_rooted, launch_time, launch_window_name,
    posix_locales, reads_wall_clock, without_launch_time, Place, TimeError, WallTime, FIELDS,
    SEED_LIMIT, SOURCE,
};

#[derive(Debug, Clone, Default)]
struct ShareLaunch {
    shared: Vec<(String, crate::share_in::SharedFiles)>,
    claims: Option<crate::share_in::Claims>,
}

std::thread_local! {
    static LAUNCH: std::cell::RefCell<ShareLaunch> = const {
        std::cell::RefCell::new(ShareLaunch {
            shared: Vec::new(),
            claims: None,
        })
    };
}

/// What a host knows at launch, before the boot: the date, viewer place, live
/// clock, cold-share claims, and window launch facts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Launch {
    /// The date (`set_time`'s fact).
    pub time: Option<WallTime>,
    /// Where the viewer is (`set_place`'s fact, its seed included).
    pub place: Option<Place>,
    /// Where a live clock reads as the boot starts.
    pub clock: Option<f64>,
    /// A cold share's tokens and what each has so far (LLP 1133.024 D3).
    pub shared: Vec<(String, crate::share_in::SharedFiles)>,
    /// The claims that cold share drew from.
    pub claims: Option<crate::share_in::Claims>,
    /// The window's name (`main` when none is told).
    pub window_name: Option<String>,
    /// Whether the router launches rooted.
    pub rooted: bool,
}

impl Launch {
    /// Nothing known: the boot reads the defaults.
    pub const NONE: Launch = Launch {
        time: None,
        place: None,
        clock: None,
        shared: Vec::new(),
        claims: None,
        window_name: None,
        rooted: false,
    };
}

/// Boot under `time`, the date the host knows at launch.
pub fn launching<T>(time: Option<WallTime>, boot: impl FnOnce() -> T) -> T {
    launching_with(
        Launch {
            time,
            ..Launch::NONE
        },
        boot,
    )
}

/// Boot under what the host knows at launch ([`Launch`]).
pub fn launching_with<T>(launch: Launch, boot: impl FnOnce() -> T) -> T {
    struct Restore(Option<ShareLaunch>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(outer) = self.0.take() {
                LAUNCH.with(|l| *l.borrow_mut() = outer);
            }
        }
    }
    let core = exact_origin_state::time::Launch {
        time: launch.time,
        place: launch.place,
        clock: launch.clock,
        window_name: launch.window_name,
        rooted: launch.rooted,
    };
    let share = ShareLaunch {
        shared: launch.shared,
        claims: launch.claims,
    };
    let _restore = Restore(Some(LAUNCH.with(|l| l.replace(share))));
    exact_origin_state::time::launching_with(core, boot)
}

/// A cold share's tokens, when a boot under [`launching_with`] was told.
pub(crate) fn launch_shared() -> Vec<(String, crate::share_in::SharedFiles)> {
    LAUNCH.with(|l| l.borrow().shared.clone())
}

/// The claims a cold share drew from, when a boot under [`launching_with`] was told.
pub(crate) fn launch_claims() -> Option<crate::share_in::Claims> {
    LAUNCH.with(|l| l.borrow().claims.clone())
}

/// Add host facts to the current launch without discarding facts already supplied to it.
pub fn extending_launch<T>(
    update: impl FnOnce(&mut Launch) -> Result<(), String>,
    boot: impl FnOnce() -> T,
) -> Result<T, String> {
    let core = exact_origin_state::time::current_launch();
    let share = LAUNCH.with(|l| l.borrow().clone());
    let mut launch = Launch {
        time: core.time,
        place: core.place,
        clock: core.clock,
        shared: share.shared,
        claims: share.claims,
        window_name: core.window_name,
        rooted: core.rooted,
    };
    update(&mut launch)?;
    Ok(launching_with(launch, boot))
}
