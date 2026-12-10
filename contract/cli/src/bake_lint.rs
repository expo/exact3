//! Layout lint helpers for `bake_plan`.

use exact_kernel::{Dimension, Kernel};

/// Whether a node is in the split's own placeholder (LLP 1116.006 D2): no box
/// but where a wide window's split shows it, which this layout is not.
pub(crate) fn in_placeholder(kernel: &Kernel, node: exact_kernel::NodeRef<'_>) -> bool {
    let mut at = Some(node);
    while let Some(n) = at {
        if n.props.str(exact_kernel::PropId::NavigationSplit) == Some("placeholder") {
            return true;
        }
        at = n.parent.and_then(|p| kernel.node(p));
    }
    false
}

pub(crate) fn has_zero_dimension(node: exact_kernel::NodeRef<'_>) -> bool {
    let zero = |d: Dimension| matches!(d, Dimension::Points(p) if p == 0.0);
    zero(node.style.width.clone()) || zero(node.style.height.clone())
}

pub(crate) fn hidden(kernel: &Kernel, node: exact_kernel::NodeRef<'_>) -> bool {
    let mut at = Some(node);
    while let Some(n) = at {
        if matches!(n.style.display, exact_kernel::Display::None) {
            return true;
        }
        at = n.parent.and_then(|p| kernel.node(p));
    }
    false
}
