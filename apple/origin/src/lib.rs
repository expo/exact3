//! Store startup for the selected Apple product (LLP 1172.026.006 §6, §8).

extern crate exact_apple_shown;

mod attempt;
mod clock;
mod directory;
mod presentation;
#[cfg(feature = "startup-probe")]
#[path = "../tests/support/thread_probe.rs"]
mod probe;

use directory::Directory;

use exact_apple_session::links::FixedRegistry;
use exact_collection_door::{CollectionReply, CollectionWork, Collections};
use exact_engine_api::{StyledPlatform, Verdict, Viewport};
use exact_engine_origin::{
    descriptor, ClockEntries, Collecting, CollectionCapability, CollectionLinks, Origin,
};
use exact_origin_start::{Collection, Launched, ProductLinks, StartRefused, Starting, Why};
use exact_origin_state::Draws;
use exact_partition_writer::ProjectedOrigin;
use exact_plan::collection::{Admission, CollectionPlan};
use exact_store_file_host::{collection_partition, NativeDirectory};
use std::{ffi::c_void, path::PathBuf, time::Duration};

type OriginRegistry = FixedRegistry;

extern "C" {
    fn exact_apple_origin_product_links() -> *mut c_void;
}

#[cfg_attr(
    all(feature = "projected-order", not(feature = "notebook-write-stamps")),
    export_name = "exact_origin_links_create_projected"
)]
#[cfg_attr(
    feature = "notebook-write-stamps",
    export_name = "exact_origin_links_create_notebook"
)]
#[cfg_attr(
    not(feature = "projected-order"),
    export_name = "exact_origin_links_create_flat"
)]
pub extern "C" fn create_links(clock: u8) -> *mut c_void {
    Product::selected(
        OriginRegistry::core(),
        ClockEntries::from_bits(clock),
        cfg!(feature = "timer"),
    )
    .into_raw()
}

/// # Safety
/// The product links must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_projected(links: *mut c_void) {
    let product = &mut *links.cast::<Product>();
    product.read = CollectionPlan::decode;
    product.product_links = ProductLinks {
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
    let product = &mut *links.cast::<Product>();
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
    let product = &mut *links.cast::<Product>();
    product.read = |bytes, admission| {
        CollectionPlan::decode_account(bytes, admission, CollectionPlan::decode)
            .map(|(plan, _)| plan)
    };
}

/// # Safety
/// The product's selection must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_lists(links: *mut c_void) {
    (*links.cast::<Product>()).links.select_lists();
}

/// # Safety
/// The product's selection must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_list_seek(links: *mut c_void) {
    (*links.cast::<Product>()).links.select_seek();
}

/// # Safety
/// The product's selection must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_requests(links: *mut c_void) {
    (*links.cast::<Product>()).links.select_requests();
}

/// What the generated product selected: its typed links, the clock entries it binds and
/// whether this archive compiles the wake entries. The generated registry passes this
/// pointer to the shared `exact_links_*` entries, which read it as the `#[repr(C)]`
/// registry, so `links` stays the first field.
#[repr(C)]
pub(crate) struct Product {
    links: OriginRegistry,
    clock: ClockEntries,
    wakes: bool,
    read: fn(&[u8], Admission) -> Result<CollectionPlan, exact_plan::collection::Error>,
    product_links: ProductLinks<CollectionLinks>,
}

const _: () = assert!(std::mem::offset_of!(Product, links) == 0);

impl Product {
    fn selected(links: OriginRegistry, clock: ClockEntries, wakes: bool) -> Self {
        #[cfg(not(feature = "projected-order"))]
        let (read, product_links): (
            fn(&[u8], Admission) -> Result<CollectionPlan, exact_plan::collection::Error>,
            ProductLinks<CollectionLinks>,
        ) = (
            CollectionPlan::decode_flat,
            ProductLinks {
                collection: CollectionLinks::FLAT,
                writer: None,
            },
        );
        #[cfg(all(feature = "projected-order", not(feature = "notebook-write-stamps")))]
        let (read, product_links): (
            fn(&[u8], Admission) -> Result<CollectionPlan, exact_plan::collection::Error>,
            ProductLinks<CollectionLinks>,
        ) = (
            CollectionPlan::decode,
            ProductLinks {
                collection: CollectionLinks::FLAT.with_projected_order(),
                writer: ProjectedOrigin::LINKS,
            },
        );
        #[cfg(feature = "notebook-write-stamps")]
        let (read, product_links): (
            fn(&[u8], Admission) -> Result<CollectionPlan, exact_plan::collection::Error>,
            ProductLinks<CollectionLinks>,
        ) = (
            CollectionPlan::decode,
            ProductLinks {
                collection: CollectionLinks::NOTEBOOK,
                writer: ProjectedOrigin::LINKS,
            },
        );
        Self {
            links,
            clock,
            wakes,
            read,
            product_links,
        }
    }

    /// A product with these typed links that binds `clock`, from an archive that wakes
    /// exactly when `clock` does, as a generated one would.
    #[cfg(test)]
    pub(crate) fn new(links: OriginRegistry, clock: ClockEntries) -> Self {
        Self::selected(links, clock, clock.wake)
    }

    #[cfg(test)]
    pub(crate) fn for_plan(plan: &CollectionPlan, links: OriginRegistry) -> Self {
        let clock = ClockEntries::for_plan(plan);
        let collection = CollectionLinks::for_admitted_plan(plan);
        let projected = plan.projected_order().is_some();
        Self {
            links,
            clock,
            wakes: clock.wake,
            read: if projected {
                CollectionPlan::decode
            } else {
                CollectionPlan::decode_flat
            },
            product_links: ProductLinks {
                collection,
                writer: projected.then_some(ProjectedOrigin::LINKS).flatten(),
            },
        }
    }

    #[cfg(test)]
    pub(crate) fn as_flat(mut self) -> Self {
        self.read = CollectionPlan::decode_flat;
        self.product_links = ProductLinks {
            collection: CollectionLinks::FLAT,
            writer: None,
        };
        self
    }

    pub(crate) fn into_raw(self) -> *mut c_void {
        Box::into_raw(Box::new(self)).cast()
    }

    /// # Safety
    /// The pointer owns a live selection from [`create_links`] and transfers once.
    unsafe fn take(raw: *mut c_void) -> Self {
        *Box::from_raw(raw.cast())
    }
}

/// Refuse, before the lease, a product whose collection entries, clock entries or typed links
/// differ from what the admitted plan needs, or whose wake entry differs from the archive's.
#[cfg(test)]
fn select_product(
    selection: Result<exact_engine_origin::SelectedCollection, String>,
    name: &str,
    path: &std::path::Path,
    product: Product,
) -> Result<exact_engine_origin::SelectedCollection, StartRefused> {
    let refused = |why| StartRefused {
        name: name.into(),
        path: path.into(),
        why,
    };
    let selected = selection
        .ok()
        .filter(|selected| product.clock == ClockEntries::for_plan(selected.plan()))
        .filter(|_| product.clock.wake == product.wakes)
        .ok_or_else(|| refused(Why::product_links(name)))?;
    product
        .links
        .check_origin_plan(selected.plan().plan(), || {
            selected.plan().needs_account_classification()
        })
        .map_err(|reason| refused(Why::Engine(reason)))?;
    Ok(selected)
}

/// Select requests with account classification, for a plan that needs it.
///
/// # Safety
/// The registry must be live and exclusively borrowed.
#[no_mangle]
pub unsafe extern "C" fn exact_origin_links_requests_account(links: *mut c_void) {
    (*links.cast::<Product>()).links.select_account_requests();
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
    collection::start(
        envelope,
        path,
        session,
        platform,
        viewport,
        silent,
        wake,
        // The generated registry transfers its product's selection to this owner.
        || unsafe { Product::take(exact_apple_origin_product_links()) },
        #[cfg(feature = "startup-probe")]
        probe,
    )
}

#[allow(clippy::too_many_arguments, dead_code)]
fn start_with_registry(
    envelope: Vec<u8>,
    path: PathBuf,
    session: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    silent: Duration,
    wake: Box<dyn Fn() + Send + Sync>,
    product: impl FnOnce() -> Product,
    #[cfg(feature = "startup-probe")] probe: std::sync::Arc<probe::Probe>,
) -> Result<Starting<OriginEngine>, StartRefused> {
    #[cfg(feature = "startup-probe")]
    probe.begin();
    let Product {
        links: registry,
        clock,
        wakes,
        read,
        product_links,
    } = product();
    let plan =
        read(&envelope, Admission::Open).map_err(|error| StartRefused::envelope(&path, error))?;
    let name = plan.declaration().name.clone();
    if clock != ClockEntries::for_plan(&plan) || clock.wake != wakes {
        return Err(StartRefused {
            name: name.clone(),
            path,
            why: Why::product_links(&name),
        });
    }
    registry
        .check_origin_plan(plan.plan(), || plan.needs_account_classification())
        .map_err(|reason| StartRefused {
            name: name.clone(),
            path: path.clone(),
            why: Why::Engine(reason),
        })?;
    let partition = collection_partition(&plan.plan().app_id, &name);
    let row_pairs = registry.row_pairs;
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
            open_styled(selection, session, platform, viewport, launched, row_pairs)
        },
    )
}

#[inline(never)]
fn open_styled(
    selection: exact_engine_origin::SelectedCollection,
    session: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    launched: Launched,
    row_pairs: Option<exact_engine_origin::RowPairConfig>,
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
    let mut collecting =
        Collecting::from_styled_dynamic(selection, session, platform, viewport, origin)?;
    collecting.set_row_pairs(row_pairs);
    Ok(OriginEngine(collecting))
}

#[cfg(not(all(test, target_os = "linux")))]
#[cfg_attr(target_vendor = "apple", link(name = "Security", kind = "framework"))]
extern "C" {
    static kSecRandomDefault: *const c_void;
    fn SecRandomCopyBytes(random: *const c_void, count: usize, bytes: *mut u8) -> i32;
}

mod collection;
#[cfg(test)]
mod startup_tests;
