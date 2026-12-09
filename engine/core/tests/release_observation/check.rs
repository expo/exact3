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
    // layout seam holds the named styles behind one pointer, their link and the boxes one
    // started, empty where the session's links select none, and the session's index of
    // text bindings by node is 8 bytes; the defects the unit tests seed are not in a
    // release session. The layout seam keeps the styles its rows last shared, a 24-byte
    // list, two places in it and the 8-byte pool they are entries of; the journal keeps
    // the preimages of the layout rows that stood before a turn, a 24-byte list; and the
    // keyed collections keep the one style program a declared tree's rows start from, 16
    // bytes.
    // The paged draft-text index adds 24 bytes to the session; Wave 4A2 safe-area insets
    // add one 8-byte optional pointer on `LayoutSeam`, and bounded layout retirement and
    // keyed-order bookkeeping account for the remaining net +16 bytes (with `Scene` down
    // from 248 to 232 bytes). Every ceiling matches its exact release size so restoring
    // `CoreCounters` (80 bytes) or any other sampler field fails immediately.
    let sizes = [
        (
            "CoreSession",
            size_of::<CoreSession>() - size_of::<Seeds>(),
            1512,
        ),
        ("CompletionDoor", size_of::<CompletionDoor>(), 104),
        ("LayoutSeam", size_of::<layout_seam::LayoutSeam>(), 96),
        ("DemandGraph", size_of::<demand::DemandGraph>(), 48),
        ("Scene", size_of::<Scene>(), 232),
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
    assert!(size_of::<SessionWithRestoredSampler>() - size_of::<Seeds>() > session_ceiling);
}
