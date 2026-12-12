//! The collection entries the build selected from the product's plan (LLP 1172.026.006 §6).
//!
//! A default-order origin starts with the flat reader and entries
//! ([`super::start_with_registry`]). The build compiles this archive with `projected-order`
//! only for an origin whose declared order differs from ascending primary key: that start
//! reads the envelope with the projected reader and supplies the projected fold, window
//! checks and the writer's projected store entries. A product of the other selection links
//! none of them, and a plan that disagrees with the selection, or with the clock entries the
//! generated product binds, is refused before the lease.
pub(crate) use super::start_with_registry as start;

#[cfg(test)]
use {super::*, exact_origin_start::ProductLinks, exact_partition_writer::ProjectedOrigin};

/// The projected selection's entries, read and checked as the engine and writer read them.
#[cfg(test)]
pub(crate) const PROJECTED: CollectionLinks = CollectionLinks::FLAT.with_projected_order();

/// [`super::start_with_registry`] for a product whose plan declares a projected order.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn projected(
    selection: CollectionLinks,
    envelope: Vec<u8>,
    path: PathBuf,
    session: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    silent: Duration,
    wake: Box<dyn Fn() + Send + Sync>,
    registry: impl FnOnce() -> Product,
    #[cfg(feature = "startup-probe")] probe: std::sync::Arc<probe::Probe>,
) -> Result<Starting<OriginEngine>, StartRefused> {
    #[cfg(feature = "startup-probe")]
    probe.begin();
    let plan = selection
        .decode(&envelope, Admission::Open)
        .map_err(|error| StartRefused::envelope(&path, error))?;
    let name = plan.declaration().name.clone();
    let product = registry();
    let row_pairs = product.links.row_pairs;
    let selected = select_product(selection.select(plan), &name, &path, product)?;
    let partition = collection_partition(&selected.plan().plan().app_id, &name);
    exact_origin_start::start_reading(
        CollectionPlan::decode,
        |_| ProductLinks {
            collection: selection,
            writer: ProjectedOrigin::LINKS,
        },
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
        move |launched, selection| {
            open_styled(selection, session, platform, viewport, launched, row_pairs)
        },
    )
}
