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
use exact_engine_api::{StyledPlatform, Verdict, Viewport};
use exact_engine_interim::SelectedLinks;
use exact_engine_origin::{
    descriptor, Collecting, CollectionCapability, CollectionLinks, Origin, OriginSource,
};
use exact_origin_start::{Collection, Launched, ProductLinks, StartRefused, Starting, Why};
use exact_partition_writer::ProjectedOrigin;
use exact_plan::collection::{Admission, CollectionPlan};
use exact_runner::runner::Draws;
use exact_store_file_host::{collection_partition, NativeDirectory};
use std::{ffi::c_void, path::PathBuf, time::Duration};

type OriginRegistry = Registry<OriginSource>;

#[repr(C)]
struct OriginProduct {
    registry: OriginRegistry,
    read: fn(&[u8], Admission) -> Result<CollectionPlan, exact_plan::collection::Error>,
    links: ProductLinks<CollectionLinks>,
}

impl OriginProduct {
    fn new(registry: OriginRegistry) -> Self {
        Self {
            registry,
            read: CollectionPlan::decode_flat,
            links: ProductLinks {
                collection: CollectionLinks::FLAT,
                writer: None,
            },
        }
    }

    fn into_raw(self) -> *mut c_void {
        Box::into_raw(Box::new(self)).cast()
    }

    /// The generated registry transfers ownership of the product once.
    unsafe fn take(raw: *mut c_void) -> Self {
        *Box::from_raw(raw.cast())
    }
}

extern "C" {
    fn exact_apple_origin_product_links() -> *mut c_void;
}

/// # Safety
/// The result transfers once to the owner of this product's startup.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_create() -> *mut c_void {
    OriginProduct::new(OriginRegistry::core()).into_raw()
}

/// # Safety
/// The product links must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_projected(links: *mut c_void) {
    let product = &mut *links.cast::<OriginProduct>();
    product.read = CollectionPlan::decode;
    product.links = ProductLinks {
        collection: CollectionLinks::FLAT.with_projected_order(),
        writer: ProjectedOrigin::LINKS,
    };
}

/// Select the account envelope around an ascending-key origin.
///
/// The flat account entry links its reader independently of projected order.
///
/// ```
/// # #[cfg(unix)]
/// # {
/// let entry = std::hint::black_box(exact_apple_origin::exact_origin_links_account as unsafe extern "C" fn(*mut std::ffi::c_void));
/// std::hint::black_box(entry);
/// let output = std::process::Command::new("nm")
///     .arg("-p")
///     .arg(std::env::current_exe().unwrap())
///     .output().unwrap();
/// assert!(output.status.success());
/// let symbols = String::from_utf8(output.stdout).unwrap();
/// assert!(symbols.lines().any(|line| line.contains("14CollectionPlan") && line.contains("11decode_flat")));
/// for name in ["11OriginOrder11read_fields", "14CollectionPlan6decode", "14CollectionPlan15decode_extended"] {
///     assert!(!symbols.lines().any(|line| line.contains(name)), "{name}");
/// }
/// # }
/// ```
///
/// # Safety
/// The product links must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_account(links: *mut c_void) {
    let product = &mut *links.cast::<OriginProduct>();
    product.read = |bytes, admission| {
        CollectionPlan::decode_account(bytes, admission, CollectionPlan::decode_flat)
            .map(|(plan, _)| plan)
    };
}

/// Select the account envelope around a projected origin.
///
/// # Safety
/// The product links must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_account_projected(links: *mut c_void) {
    let product = &mut *links.cast::<OriginProduct>();
    product.read = |bytes, admission| {
        CollectionPlan::decode_account(bytes, admission, CollectionPlan::decode)
            .map(|(plan, _)| plan)
    };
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

/// Select requests with account classification, for a plan that needs it.
///
/// # Safety
/// The registry must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_requests_account(links: *mut c_void) {
    (*links.cast::<OriginRegistry>()).select_account_requests();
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
        || unsafe { OriginProduct::take(exact_apple_origin_product_links()) },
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
    product: impl FnOnce() -> OriginProduct,
    #[cfg(feature = "startup-probe")] probe: std::sync::Arc<probe::Probe>,
) -> Result<Starting<OriginEngine>, StartRefused> {
    #[cfg(feature = "startup-probe")]
    probe.begin();
    let OriginProduct {
        registry,
        read,
        links: product_links,
    } = product();
    let plan =
        read(&envelope, Admission::Open).map_err(|error| StartRefused::envelope(&path, error))?;
    let links = registry.selected();
    links.check(&plan).map_err(|reason| StartRefused {
        name: plan.declaration().name.clone(),
        path: path.clone(),
        why: Why::Engine(reason),
    })?;
    let partition = collection_partition(&plan.plan().app_id, &plan.declaration().name);
    exact_origin_start::start_admitted(
        plan,
        product_links,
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
        move |launched, selection| {
            open_styled(selection, session, platform, viewport, links, launched)
        },
    )
}

#[inline(never)]
fn open_styled(
    selection: exact_engine_origin::SelectedCollection,
    session: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    links: SelectedLinks<OriginSource>,
    launched: Launched,
) -> Result<OriginEngine, String> {
    let origin = Origin {
        app_id: launched.app_id,
        epoch: launched.epoch,
        draws: Draws::Live(Box::new(|| {
            let mut key = [0; 16];
            #[cfg(not(all(test, target_os = "linux")))]
            {
                let status =
                    unsafe { SecRandomCopyBytes(kSecRandomDefault, key.len(), key.as_mut_ptr()) };
                assert_eq!(status, 0, "the secure source refused an origin key");
            }
            #[cfg(all(test, target_os = "linux"))]
            startup_tests::draw_key(&mut key);
            key
        })),
    };
    Collecting::from_styled_selection::<true>(selection, session, platform, viewport, links, origin)
        .map(OriginEngine)
}

#[cfg(not(all(test, target_os = "linux")))]
#[cfg_attr(target_vendor = "apple", link(name = "Security", kind = "framework"))]
extern "C" {
    static kSecRandomDefault: *const c_void;
    fn SecRandomCopyBytes(random: *const c_void, count: usize, bytes: *mut u8) -> i32;
}

#[cfg(test)]
mod startup_tests;
