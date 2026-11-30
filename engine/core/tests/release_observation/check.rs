extern crate std;

use super::*;
use core::mem::size_of;

#[test]
fn release_sampler_storage_is_absent() {
    // These 64-bit release sizes include the owners and independently
    // allocated containers that embed the development samplers. The session's last
    // eight bytes point to its plan's static placement links: every session carries the
    // pointer so that only a product whose plan has an absolute box or a button box links
    // their code.
    // The scene carries one 32-byte root for the originals of pending updates and an 8-byte
    // root for the border paint and scroll bounds of the nodes that have either. The
    // session counts its named styles to the slot limit, past a 16-bit field, and its index
    // of text bindings by node is 8 bytes; the defects the unit tests seed are not in a
    // release session.
    let sizes = [
        (
            "CoreSession",
            size_of::<CoreSession>() - size_of::<Seeds>(),
            1400,
        ),
        ("CompletionDoor", size_of::<CompletionDoor>(), 104),
        ("LayoutSeam", size_of::<layout_seam::LayoutSeam>(), 64),
        ("DemandGraph", size_of::<demand::DemandGraph>(), 48),
        ("Scene", size_of::<Scene>(), 248),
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
