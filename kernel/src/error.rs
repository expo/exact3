//! Every failure the kernel can report, as typed values.
//!
//! Style domain, value, and wire decode errors live in `exact-kernel-style` and
//! are re-exported here alongside kernel-specific apply and layout errors.

use std::fmt;

use crate::generated::{NodeType, PropId, PropKind, StyleId};
use crate::id::{NodeKey, ViewId};

pub use exact_kernel_style::error::{DecodeError, StyleDomainError, StyleValueError};

/// A batch was rejected. The tree, its derived state, and every receipt are
/// exactly as they were before the batch — except after [`ApplyError::Internal`],
/// which names a kernel bug, never a producer error (see its docs).
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    /// An authored line height was negative.
    InvalidLineHeight { op_index: usize },
    /// The op targets an id that is not live.
    UnknownView { op_index: usize, id: ViewId },
    /// `CreateView` on a live id of a different type.
    TypeMismatch {
        op_index: usize,
        id: ViewId,
        existing: NodeType,
        requested: NodeType,
    },
    /// The op targets an id destroyed earlier in the same batch.
    DestroyedInBatch { op_index: usize, id: ViewId },
    /// A child appears twice in one `SetChildren`.
    DuplicateChild {
        op_index: usize,
        parent: ViewId,
        child: ViewId,
    },
    /// A node was listed as its own child.
    SelfChild { op_index: usize, id: ViewId },
    /// Adopting the child would make the parent its own descendant.
    Cycle {
        op_index: usize,
        parent: ViewId,
        child: ViewId,
    },
    /// A root was listed as somebody's child.
    RootAsChild {
        op_index: usize,
        parent: ViewId,
        child: ViewId,
    },
    /// `AttachRoot` on a node that has a parent.
    RootHasParent { op_index: usize, id: ViewId },
    /// The value kind does not match the prop's declared kind.
    PropKindMismatch {
        op_index: usize,
        prop: PropId,
        expected: PropKind,
        actual: PropKind,
    },
    /// A `SetChildren` targets a node type that cannot hold children.
    LeafCannotHoldChildren {
        op_index: usize,
        id: ViewId,
        node_type: NodeType,
    },
    /// A `Text` was given a child that is neither a `Text` nor an `Image`. A
    /// text node's children are its inline runs and images (LLP 1011.002);
    /// anything else has no place in a measured leaf.
    InlineRunNotText {
        op_index: usize,
        parent: ViewId,
        child: ViewId,
        node_type: NodeType,
    },
    /// A style row carried an infinite or NaN number.
    NonFiniteStyle { op_index: usize, style: StyleId },
    /// A state look set a row no look may (LLP 1121 D8), or a look's
    /// state is unknown or repeated.
    LookRow { op_index: usize, state: u8 },
    /// `auto` was supplied for a dimension row whose grammar does not admit it.
    AutoNotAdmitted { op_index: usize, style: StyleId },
    /// A percentage, alone or in a calculation, was supplied for a row CSS
    /// gives none.
    PercentNotAdmitted { op_index: usize, style: StyleId },
    /// A grid template exceeded the closed grammar's track bound.
    TooManyTracks {
        op_index: usize,
        style: StyleId,
        count: usize,
    },
    /// A grid template carried a negative breadth, which CSS cannot express.
    InvalidGridTrack { op_index: usize, style: StyleId },
    /// A grid placement carried a zero line or span, which CSS cannot express.
    InvalidGridSpan { op_index: usize, style: StyleId },
    /// A `SetStyle` patch carried a `transition` row the evaluator refuses.
    InvalidTransition {
        op_index: usize,
        error: exact_motion::TransitionError,
    },
    /// A `SetStyle` patch carried an `animation` row the sampler refuses.
    InvalidAnimation {
        op_index: usize,
        error: exact_motion::AnimationError,
    },
    /// An SVG element's parent is not an `svg` or `g`, or an `svg` or `g`
    /// was given a child that is not an SVG element (LLP 1055 D3).
    SvgContent {
        op_index: usize,
        parent: ViewId,
        child: ViewId,
    },
    /// The batch would leave node `id` `depth` levels below the top of its
    /// tree, past [`MAX_DEPTH`](crate::MAX_DEPTH): layout recurses once per
    /// level and the host's stack is finite. `op_index` attached the subtree
    /// that holds it; nested inline runs count like any other level.
    TooDeep {
        op_index: usize,
        id: ViewId,
        depth: u32,
    },
    /// No representable slot index remains.
    SlotSpaceExhausted,
    /// Validation accepted an op the apply phase could not perform. This is a
    /// kernel defect: the batch stopped at `op_index`, earlier ops in it were
    /// applied, no receipt was published, and the host should `reset()` and
    /// re-snapshot rather than trust the tree.
    Internal { op_index: usize, what: &'static str },
}

/// A layout request could not run.
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    /// Explicit region registration/publication refused; no fake ready metrics.
    ContentRegion(&'static str),
    /// A host's containing block refused (LLP 1115.002 D8.2).
    HostBlock(&'static str),
    /// A definite available-space offer is infinite or NaN.
    InvalidOffer,
    /// The id is not live.
    UnknownView(ViewId),
    /// The id is live but not a root; layout runs per root.
    NotARoot(ViewId),
    /// An intrinsic size was reported for a node that is not an image.
    NotAnImage(ViewId),
    /// An intrinsic size that is not finite and positive on both axes.
    InvalidIntrinsicSize(ViewId),
    /// An environment with a non-finite inset or invalid control font size.
    InvalidEnv,
    /// A segment grid with a count that is not `cols × rows` (or any
    /// segment on a 1 × 1 grid), a zero count, or a non-finite rect
    /// (LLP 1078 D3).
    InvalidSegments,
    /// A root font size that is not finite and positive (LLP 1069.000 D3).
    InvalidRootFontSize,
    /// A display scale that is not finite and positive (LLP 1115.000 D10.3).
    InvalidDisplayScale,
    /// A host text callback returned a non-finite or negative metric.
    InvalidTextMetrics(ViewId),
    /// A host returned non-finite or negative field chrome.
    InvalidFieldChrome(ViewId),
    /// A host returned non-finite or negative native button geometry.
    InvalidButtonMeasure(ViewId),
    /// A sampled CSS height is non-finite or negative.
    InvalidPresentedHeight,
    /// More than one sample supplies the same generational node.
    DuplicatePresentedHeight(NodeKey),
    /// The sample was stamped before/after the current authored epoch.
    StalePresentedHeight { expected: u64, actual: u64 },
    /// The sampled allocation has been removed or its slot reused.
    UnknownPresentedNode(NodeKey),
    /// The sampled node is detached or belongs to a different root.
    PresentedHeightOutsideRoot(NodeKey),
    /// Height is neither nonnegative pixels nor border-box auto, or the node
    /// has no visible independent box (inline text or a display:none ancestor).
    UnsupportedPresentedHeight(NodeKey),
    /// Target measurement currently requires authored border-box sizing.
    UnsupportedHeightMeasurement(NodeKey),
    /// The layout engine reported an error (a kernel bug, never a producer error).
    Engine(String),
}

/// Any kernel failure.
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelError {
    /// Invalid document continuation state; no receipt was published.
    DocumentCommit(&'static str),
    /// Frame or payload decoding.
    Decode(DecodeError),
    /// Batch validation.
    Apply(ApplyError),
    /// Layout.
    Layout(LayoutError),
}

impl From<DecodeError> for KernelError {
    fn from(e: DecodeError) -> Self {
        KernelError::Decode(e)
    }
}

impl From<ApplyError> for KernelError {
    fn from(e: ApplyError) -> Self {
        KernelError::Apply(e)
    }
}

impl From<LayoutError> for KernelError {
    fn from(e: LayoutError) -> Self {
        KernelError::Layout(e)
    }
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "apply rejected: {self:?}")
    }
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "layout: {self:?}")
    }
}

impl fmt::Display for KernelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KernelError::DocumentCommit(what) => write!(f, "document commit: {what}"),
            KernelError::Decode(e) => e.fmt(f),
            KernelError::Apply(e) => e.fmt(f),
            KernelError::Layout(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ApplyError {}
impl std::error::Error for LayoutError {}
impl std::error::Error for KernelError {}
