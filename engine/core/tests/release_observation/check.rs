extern crate std;

use super::*;
use core::mem::size_of;

#[test]
fn release_sampler_storage_is_absent() {
    // These 64-bit release sizes include the owners and independently
    // allocated containers that embed the development samplers.
    let sizes = [
        ("CoreSession", size_of::<CoreSession>(), 1608),
        ("CompletionDoor", size_of::<CompletionDoor>(), 104),
        ("LayoutSeam", size_of::<layout_seam::LayoutSeam>(), 80),
        ("DemandGraph", size_of::<demand::DemandGraph>(), 48),
        ("Scene", size_of::<Scene>(), 376),
        ("KeyedCollection", size_of::<keyed::KeyedCollection>(), 160),
        ("KeyedIndex", size_of::<codec::KeyedIndex>(), 32),
        (
            "CountedOrderTree",
            size_of::<order_tree::CountedOrderTree>(),
            40,
        ),
    ];
    std::println!("{sizes:?}");
    for (name, actual, ceiling) in sizes {
        assert!(actual <= ceiling, "{name}: {actual} > {ceiling} bytes");
    }
    assert_eq!(size_of::<codec::BinaryCodec>(), 0);

    #[repr(C)]
    struct SessionWithRestoredSampler(CoreSession, CoreCounters);
    let (_, _, session_ceiling) = sizes[0];
    assert!(size_of::<SessionWithRestoredSampler>() > session_ceiling);
}
