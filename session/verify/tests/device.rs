//! The walk over the engine a device host builds (LLP 1172.025 A8): from the delivered plan,
//! with the links the Apple registry's exports select for it, as its generated registry calls
//! them. Each input must do there what it does in the development engine the session runs:
//! the same states, the same inputs refused by name, and no panic. So an input one refuses and
//! the other panics on, or accepts, is seen.
use exact_apple_inputs as _;
use exact_apple_session as _;
use exact_engine_api::{Metrics, Platform};
use exact_engine_interim::{
    checked_router, Interim, Linked, RouterSelection, SelectedRouter, DEFAULT_VIEWPORT,
};
use exact_session_verify::api::{Evidence, Fact, Outcome, Receipt};
use exact_session_verify::{verify, Built, Options};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use exact_apple_inputs::captured::ArchiveRegistry as Registry;

struct RegistryAllocation {
    raw: *mut u8,
    allocated: Layout,
    freed: Option<Layout>,
}

thread_local! {
    static REGISTRY_ALLOCATION: Cell<Option<RegistryAllocation>> = const { Cell::new(None) };
}

struct CheckRegistryLayout;

#[global_allocator]
static ALLOCATOR: CheckRegistryLayout = CheckRegistryLayout;

unsafe impl GlobalAlloc for CheckRegistryLayout {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, raw: *mut u8, layout: Layout) {
        let actual = REGISTRY_ALLOCATION.try_with(|record| {
            let allocation = record.take();
            let (actual, allocation) = match allocation {
                Some(mut item) if item.raw == raw && item.freed.is_none() => {
                    item.freed = Some(layout);
                    (item.allocated, Some(item))
                }
                other => (layout, other),
            };
            record.set(allocation);
            actual
        });
        // Forward the correct layout to System even when the regression is present.
        System.dealloc(raw, actual.unwrap_or(layout));
    }
}

include!("../../../apple/link_table.rs");
macro_rules! registry {
    ($($name:ident => $field:ident [$($selection:tt)*]),*) => {
        extern "C" {
            fn exact_links_create() -> *mut c_void;
            $(
                #[link_name = concat!("exact_links_", stringify!($name))]
                fn $name(raw: *mut c_void);
            )*
        }
        /// What the generated registry selects for `plan`: create, then one export for each
        /// link the plan requires.
        fn selected(plan: &[u8]) -> Result<Linked, String> {
            let required = Interim::required_links(plan)?;
            // The exports take the selection they create, once, before construction.
            unsafe {
                let raw = exact_links_create();
                $(if apple_links!(@required required, $field [$($selection)*]) { $name(raw) })*
                Ok(take_links(raw))
            }
        }
    };
}
apple_links!(registry);

unsafe fn take_links(raw: *mut c_void) -> Linked {
    Registry::take(raw).linked
}

#[test]
fn device_registry_is_freed_with_its_allocation_layout() {
    let allocated = Layout::new::<Registry>();
    let freed = REGISTRY_ALLOCATION.with(|record| unsafe {
        let raw = exact_links_create();
        record.set(Some(RegistryAllocation { raw: raw.cast(), allocated, freed: None }));
        take_links(raw);
        record.take().unwrap().freed
    });
    assert_eq!(freed, Some(allocated), "the device walk frees the captured registry");
}

/// Every character one half of the font size wide, on one line.
struct Fixed;
impl Platform for Fixed {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let w = text.chars().count() as f32 * size * 0.5;
        Metrics { width: w.min(width), height: size, baseline: size * 0.8 }
    }
}

fn built(plan: &[u8], session: u64, linked: Linked) -> Result<Interim, String> {
    let platform = Box::new(Fixed);
    match Interim::required_inputs(plan)? {
        true => {
            Interim::from_plan_inputs::<true>(plan, session, platform, DEFAULT_VIEWPORT, linked)
        }
        false => {
            Interim::from_plan_inputs::<false>(plan, session, platform, DEFAULT_VIEWPORT, linked)
        }
    }
}

/// The engine the Apple host builds, with its registry's selection.
fn device(plan: &[u8], session: u64) -> Result<Interim, String> {
    built(plan, session, selected(plan)?)
}

/// The seed: a host whose selection gives the runner its own router, unchecked.
fn unchecked(plan: &[u8], session: u64) -> Result<Interim, String> {
    // The checked selection's other parts, over the factory the runner links for itself.
    fn own(selection: &RouterSelection) -> SelectedRouter {
        let factory = exact_runner::RunnerLinks::ALL.router.expect("the runner links a router");
        SelectedRouter { factory, ..checked_router(selection) }
    }
    let mut linked = selected(plan)?;
    linked.0.router = linked.0.router.map(|_| own as _);
    built(plan, session, linked)
}

fn tree() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// What the walk did, as both engines must do it: its states, its inputs, how many inputs it
/// found refused by name and the first, and whether no input panicked.
fn walked(r: &Receipt) -> Result<(u64, u64, String), String> {
    let claim = r.claim(Fact::NoRuntimeError);
    let Outcome::Held { evidence } = claim.outcome() else {
        return Err(format!("no-runtime-error is not held: {claim}"));
    };
    let (Evidence::Exhaustive(walked) | Evidence::Tested(walked)) = evidence else {
        return Err(format!("no-runtime-error rests on {}", evidence.kind()));
    };
    let line = claim.to_string();
    let refused =
        line.split("; ").find(|p| p.contains("refused by name")).unwrap_or("none refused");
    let refused = refused.split(':').next().unwrap_or_default().to_string();
    Ok((walked.states, walked.events, refused))
}

/// The receipt the session's engine gives and the one `build` gives agree.
fn agrees(
    app: &Path,
    depth: u32,
    build: fn(&[u8], u64) -> Result<Interim, String>,
) -> Result<(), String> {
    let receipt = |built| {
        let options = Options { depth, built, ..Options::default() };
        verify(app, &options, exact_session::built_carrier(), None).map_err(|e| format!("{e:?}"))
    };
    let development = walked(&receipt(Built::Development)?)?;
    let host = walked(&receipt(Built::Host(build))?)?;
    match development == host {
        true => Ok(()),
        false => Err(format!("development {development:?}, device host {host:?}")),
    }
}

#[test]
fn the_device_hosts_engine_walks_the_routed_fixture_as_the_sessions_does() {
    let routed = tree().join("apps/web-fixture/routes");
    agrees(&routed, 2, device).unwrap();
}

#[test]
fn the_device_hosts_engine_walks_hello_and_notes_as_the_sessions_does() {
    for app in ["apps/hello", "apps/notes"] {
        agrees(&tree().join(app), exact_session_verify::DEPTH, device).unwrap();
    }
}

#[test]
fn the_device_hosts_engine_walks_a_list_whose_edge_action_removes_it() {
    let edge = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/apps/edge");
    agrees(&edge, exact_session_verify::DEPTH, device).unwrap();
}

#[test]
fn seeded_a_device_host_with_the_runners_own_router_is_refused() {
    let routed = tree().join("apps/web-fixture/routes");
    let refused = agrees(&routed, 2, unchecked).unwrap_err();
    assert!(refused.contains("device host"), "{refused}");
}

#[test]
#[ignore = "hourly: the routed fixture's walk to depth 12 on both engines"]
fn hourly_the_device_hosts_engine_walks_the_routed_fixture_to_depth_12() {
    agrees(&tree().join("apps/web-fixture/routes"), 12, device).unwrap();
}
