//! Store startup for the selected Apple product (LLP 1172.026.006 §6, §8).

extern crate exact_apple_shown;

mod attempt;
mod directory;
mod presentation;
#[cfg(feature = "startup-probe")]
#[path = "../tests/support/thread_probe.rs"]
mod probe;

use directory::Directory;

use exact_apple_session::links::Registry;
use exact_collection_door::{CollectionReply, CollectionWork, Collections};
use exact_core_origin::{
    descriptor, Collecting, CollectionCapability, CollectionLinks, Draws, Origin,
    SelectedCollection,
};
use exact_engine_api::{StyledPlatform, Verdict, Viewport};
use exact_origin_start::{Collection, Launched, StartRefused, Starting, Why};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_store_file_host::{collection_partition, NativeDirectory};
use std::{ffi::c_void, path::PathBuf, time::Duration};

type OriginRegistry = Registry;

extern "C" {
    fn exact_apple_origin_product_links() -> *mut c_void;
}

/// # Safety
/// The result transfers once to the owner of this product's startup.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_create() -> *mut c_void {
    OriginRegistry::core().into_raw()
}

/// # Safety
/// The registry must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_lists(links: *mut c_void) {
    (*links.cast::<OriginRegistry>()).select_lists();
}

/// # Safety
/// The registry must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_list_seek(links: *mut c_void) {
    (*links.cast::<OriginRegistry>()).select_seek();
}

/// # Safety
/// The registry must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_requests(links: *mut c_void) {
    (*links.cast::<OriginRegistry>()).select_requests();
}

pub struct OriginEngine(pub Collecting);

impl Collection for OriginEngine {
    type Capability = CollectionCapability;

    fn opening(&mut self) -> Option<CollectionWork<Self::Capability>> {
        self.0.opening()
    }

    fn take_collection_work(&mut self) -> Vec<CollectionWork<Self::Capability>> {
        self.0.take_collection_work()
    }

    fn deliver_collection(
        &mut self,
        capability: &Self::Capability,
        reply: CollectionReply,
    ) -> Verdict {
        self.0.deliver_collection(capability, reply)
    }

    fn close_served(&mut self) {
        self.0.close_served();
    }

    fn unsaved(&self) -> usize {
        self.0.unsaved()
    }

    fn unconfirmed(&self) -> usize {
        self.0.unconfirmed()
    }

    fn rollbacks_owed(&self) -> usize {
        self.0.rollbacks_owed()
    }

    fn unstored_replies(&self) -> usize {
        self.0.unstored_replies()
    }

    fn unshown_refusals(&self) -> usize {
        self.0.unshown_refusals()
    }
}

/// Start on the writer's directory, then construct the engine on the owner that pumps it.
#[no_mangle]
pub fn exact_apple_origin_start(
    envelope: Vec<u8>,
    path: PathBuf,
    session: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    silent: Duration,
    wake: Box<dyn Fn() + Send + Sync>,
    #[cfg(feature = "startup-probe")] probe: std::sync::Arc<probe::Probe>,
) -> Result<Starting<OriginEngine>, StartRefused> {
    start_with_registry(
        envelope,
        path,
        session,
        platform,
        viewport,
        silent,
        wake,
        // The generated registry transfers its product's typed links to this owner.
        || unsafe { OriginRegistry::take(exact_apple_origin_product_links()) },
        #[cfg(feature = "startup-probe")]
        probe,
    )
}

#[allow(clippy::too_many_arguments)]
fn start_with_registry(
    envelope: Vec<u8>,
    path: PathBuf,
    session: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    silent: Duration,
    wake: Box<dyn Fn() + Send + Sync>,
    registry: impl FnOnce() -> OriginRegistry,
    #[cfg(feature = "startup-probe")] probe: std::sync::Arc<probe::Probe>,
) -> Result<Starting<OriginEngine>, StartRefused> {
    #[cfg(feature = "startup-probe")]
    probe.begin();
    let plan = CollectionPlan::decode_flat(&envelope, Admission::Open)
        .map_err(|error| StartRefused::envelope(&path, error))?;
    let links = registry();
    if !links.lists
        && plan
            .plan()
            .nodes
            .iter()
            .any(|n| n.node_type == exact_scene::NodeType::List as u8)
    {
        return Err(StartRefused {
            name: plan.declaration().name.clone(),
            path: path.clone(),
            why: Why::Engine("plan requires lists".into()),
        });
    }
    let partition = collection_partition(&plan.plan().app_id, &plan.declaration().name);
    exact_origin_start::start(
        CollectionLinks::FLAT,
        &envelope,
        path,
        move || {
            let native = NativeDirectory::new(partition, Default::default());
            #[cfg(feature = "startup-probe")]
            let native = probe::MeasuredDirectory(native, probe);
            Directory(native)
        },
        descriptor,
        silent,
        wake,
        move |launched, selection| open_styled(selection, session, platform, viewport, launched),
    )
}

#[inline(never)]
fn open_styled(
    selection: SelectedCollection,
    session: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    launched: Launched,
) -> Result<OriginEngine, String> {
    let origin = Origin {
        app_id: launched.app_id,
        epoch: launched.epoch,
        draws: Draws::Live(Box::new(|| {
            let mut key = [0; 16];
            // https://developer.apple.com/documentation/security/secrandomcopybytes(_:_:_:)
            let status =
                unsafe { SecRandomCopyBytes(kSecRandomDefault, key.len(), key.as_mut_ptr()) };
            assert_eq!(status, 0, "the secure source refused an origin key");
            key
        })),
    };
    Collecting::from_styled_selection::<true>(selection, session, platform, viewport, origin)
        .map(OriginEngine)
}

#[cfg_attr(target_vendor = "apple", link(name = "Security", kind = "framework"))]
extern "C" {
    static kSecRandomDefault: *const c_void;
    fn SecRandomCopyBytes(random: *const c_void, count: usize, bytes: *mut u8) -> i32;
}

#[cfg(test)]
mod startup_tests;
