//! Every failure the kernel can report, as typed values.
//!
//! There is one convention: a fallible operation returns a `Result` whose error
//! names the exact condition. There are no status integers, no `-1`, and no
//! silent fallbacks — an unknown byte on the wire is a [`DecodeError`], an
//! invalid mutation is an [`ApplyError`] that leaves the tree untouched, and a
//! layout request against a missing root is a [`LayoutError`].

use std::fmt;

use crate::StyleId;
use exact_scene_schema::dom::id::ViewId;
use exact_scene_schema::{OpCode, PropId, PropKind};

/// A masked style contains a value outside the schema's declared domain.
///
/// Structured mutation, EXWF decoding, and EXNODE export all use this one
/// vocabulary so their accepted style state cannot diverge.
#[allow(missing_docs)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleDomainError {
    InvalidLineHeight,
    NonFinite(StyleId),
    AutoNotAdmitted(StyleId),
    PercentNotAdmitted(StyleId),
    TooManyTracks { style: StyleId, count: usize },
    InvalidGridTrack(StyleId),
    InvalidGridSpan(StyleId),
    InvalidTransition(exact_motion::TransitionError),
    InvalidAnimation(exact_motion::AnimationError),
}

/// A frame or payload could not be decoded. Nothing was applied.
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// An incoming patch carried an invalid retained relative length.
    InvalidRelativeLength,
    /// Invalid line-height tag, negative length or ratio.
    InvalidLineHeight,
    /// Fewer bytes remained than the field needs.
    Truncated { needed: usize, available: usize },
    /// A colour row's tag byte named neither a fixed colour nor a
    /// `light-dark()` pair (LLP 1034 D1).
    BadColorValue(u8),
    /// An auto-integer tag was neither auto (0) nor an integer (1).
    BadAutoI32(u8),
    /// The frame does not start with the EXWF magic.
    BadMagic,
    /// Invalid or unsupported CSS clipping path.
    BadClipPath,
    /// Invalid CSS shape-outside value.
    BadShapeOutside,
    /// Invalid CSS `aspect-ratio` value.
    BadAspectRatio,
    /// Invalid or unsupported CSS `background-image` value (LLP 1066).
    BadBackgroundImage,
    /// Invalid or unsupported CSS `box-shadow` (LLP 1077 D4).
    BadBoxShadow,
    /// Invalid or unsupported CSS `backdrop-filter` (LLP 1053.000 D1).
    BadBackdropFilter,
    /// Invalid CSS `rotate` axis (LLP 1077 D8).
    BadRotateAxis,
    /// Invalid `-exact-symbol-palette` (LLP 1077 D10).
    BadSymbolPalette,
    /// Invalid or unsupported CSS `text-shadow` (LLP 1077 D3).
    BadTextShadow,
    /// Invalid CSS `font-variation-settings`, or more than eight axes (LLP 1019 D9).
    BadFontVariations,
    /// Invalid CSS `font-feature-settings`, or more than sixteen features.
    BadFontFeatures,
    /// Invalid or unsupported CSS `mask-image` (LLP 1077 D2).
    BadMaskImage,
    /// Invalid CSS `corner-shape` (LLP 1077 D1).
    BadCornerShape,
    /// Invalid `-exact-drag-timeline` (LLP 1057.003).
    BadDragTimeline,
    /// Invalid `animation-timeline` (LLP 1057.003).
    BadAnimationTimeline,
    /// Invalid `animation-range` (LLP 1057.003).
    BadAnimationRange,
    /// Invalid `timeline-scope` (LLP 1057.003 D4).
    BadTimelineScope,
    /// Invalid `scroll-timeline-name` or `view-timeline-name` (LLP 1057.003 D5).
    BadTimelineName,
    /// Invalid `view-timeline-inset` (LLP 1057.003 D5).
    BadViewTimelineInset,
    /// Invalid invoker-popover flip fallback list.
    BadPositionTryFallbacks,
    /// Invalid SVG paint (LLP 1055 D2).
    BadPaint,
    /// Invalid SVG `stroke-dasharray` (LLP 1055 D2).
    BadDashArray,
    /// Invalid CSS `transform` list (LLP 1055.000 D5).
    BadTransform,
    /// Invalid CSS `transform-origin` (LLP 1055.000 D5).
    BadTransformOrigin,
    /// Invalid SVG `paint-order` (LLP 1055.000 D7).
    BadPaintOrder,
    /// Invalid SVG `marker-start`/`-mid`/`-end` (LLP 1055.000 D9).
    BadMarker,
    /// Invalid CSS `filter` (LLP 1055.000 D14).
    BadFilter,
    /// An `animation` row carried more entries or keyframes than the wire
    /// admits, or a direction/fill byte outside the table (LLP 1055 D5).
    BadAnimation,
    /// An `animation` row decoded but failed the sampler's validation.
    InvalidAnimation(exact_motion::AnimationError),
    /// The frame revision is not one this kernel reads.
    UnsupportedRevision(u16),
    /// The producer was generated from a different schema than this kernel.
    SchemaDigestMismatch { expected: u64, actual: u64 },
    /// The header length is invalid for this format revision.
    BadHeaderLength(u16),
    /// The declared frame length disagrees with the bytes supplied.
    FrameLengthMismatch { declared: u32, actual: usize },
    /// The frame length is not a multiple of 8.
    FrameNotAligned(u32),
    /// Reserved header or op flags were nonzero.
    ReservedFlags,
    /// A padding byte was nonzero; `offset` is its position in the envelope.
    NonZeroPadding { offset: usize },
    /// The opcode is not in the closed list.
    UnknownOpcode(u16),
    /// The node type is not in the closed list.
    UnknownNodeType(u8),
    /// The prop id is not in the table.
    UnknownProp(u16),
    /// The prop value kind byte is not in the closed list.
    UnknownPropKind(u8),
    /// The wire carried a value of a kind other than the prop's declared kind.
    PropKindMismatch {
        prop: PropId,
        expected: PropKind,
        actual: PropKind,
    },
    /// An enum byte is outside its vocabulary.
    UnknownEnumValue { style: StyleId, value: u8 },
    /// `auto` was encoded on a row whose grammar does not admit it.
    AutoNotAdmitted { style: StyleId },
    /// A percentage, alone or in a calculation, was encoded on a row CSS
    /// gives none.
    PercentNotAdmitted { style: StyleId },
    /// A dimension kind byte is not auto/points/percent.
    UnknownDimensionKind(u8),
    /// A `min()`/`max()`/`clamp()` length's tree is malformed: an unknown
    /// tag, a wrong count, too deep or too large.
    InvalidComparison,
    /// A grid track kind byte is outside the closed grammar.
    UnknownTrackKind(u8),
    /// More grid tracks than the closed grammar allows.
    TooManyTracks(usize),
    /// A grid track carried a negative breadth, which CSS cannot express.
    InvalidGridTrack,
    /// A grid placement kind byte is outside the closed grammar.
    UnknownPlacementKind(u8),
    /// A grid line or span was zero; CSS requires nonzero lines and positive spans.
    InvalidGridSpan,
    /// A `transition` row carried more declarations than the wire admits.
    TooManyTransitions(u8),
    /// A `transition` row named a property discriminant the table lacks.
    UnknownTransitionProperty(u8),
    /// A `transition` row named an easing discriminant the table lacks.
    UnknownEasing(u8),
    /// A `steps()` easing named a step-position discriminant the table lacks.
    UnknownStepPosition(u8),
    /// A `linear()` easing carried more stops than the wire admits.
    TooManyEasingStops(u8),
    /// A `transition` row decoded but failed the evaluator's validation.
    InvalidTransition(exact_motion::TransitionError),
    /// A style mask set bits above the last row.
    ReservedMaskBits,
    /// A child list exceeds the bound.
    TooManyChildren(u32),
    /// A `SetLooks` carried more than one look a state.
    TooManyLooks(u8),
    /// A look's state is unknown, repeated or out of order.
    LookState(u8),
    /// A string field is not UTF-8.
    InvalidUtf8,
    /// A string field exceeds the bound.
    StringTooLong(u32),
    /// An op payload had bytes left over after its fields were read.
    TrailingPayload { opcode: OpCode, remaining: usize },
    /// An op's declared payload length runs past the frame.
    PayloadOverrun { opcode: OpCode, declared: u32 },
    /// A number that must be finite was not.
    NonFinite(StyleId),
    /// A section directory or row count claims more than the envelope holds.
    SectionOverrun { declared: u32 },
    /// A section's checksum does not match its bytes.
    ChecksumMismatch { section: u32 },
    /// A required section is missing from the directory.
    MissingSection { section: u32 },
    /// An EXNODE envelope did not declare exactly its three sections.
    UnexpectedSectionCount(u32),
    /// An EXNODE directory entry was not the canonical section for its index.
    UnexpectedSection {
        index: u32,
        expected: u32,
        actual: u32,
    },
    /// An EXNODE section did not immediately follow the directory/previous section.
    InvalidSectionLayout { section: u32 },
    /// A decoded EXNODE section had bytes beyond its canonical zero padding.
    TrailingSection { section: u32, remaining: usize },
    /// An EXNODE row set flags outside the declared three bits.
    UnknownRowFlags { row: u32, flags: u8 },
    /// An EXNODE row repeated a wire id.
    DuplicateNode { row: u32, id: ViewId },
    /// An EXNODE row carried a non-finite frame coordinate.
    NonFiniteFrame { row: u32 },
    /// An EXNODE row's parent/depth/root relation disagreed with preorder.
    InvalidTopology { row: u32 },
    /// A wire boolean used a byte other than canonical zero or one.
    NonCanonicalBool(u8),
    /// An EXNODE row repeated one prop id.
    DuplicateProp { row: u32, prop: PropId },
    /// An EXNODE float prop was infinite or NaN.
    NonFiniteProp { row: u32, prop: PropId },
}

/// A batch was rejected. The tree, its derived state, and every receipt are
/// exactly as they were before the batch — except after [`ApplyError::Internal`],

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "decode: {self:?}")
    }
}

#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StyleValueError {
    /// The value's kind cannot fill this row's codec.
    WrongKind {
        style: StyleId,
        expected: &'static str,
    },
    /// The row is an enum and the text is not one of its values.
    UnknownEnumValue {
        style: StyleId,
    },
    /// `auto` on a row that does not admit it.
    AutoNotAdmitted {
        style: StyleId,
    },
    /// The number does not fit the row's integer codec.
    OutOfRange {
        style: StyleId,
    },
    /// A color text was not a CSS colour [`crate::Color::parse`] reads.
    BadColor {
        style: StyleId,
    },
    /// The row's codec has no dynamic form.
    Unsupported {
        style: StyleId,
    },
    /// Not a grid track list in the kernel's closed CSS grammar.
    BadGridTracks {
        style: StyleId,
    },
    /// Not a grid line placement in the kernel's closed CSS grammar.
    BadGridPlacement {
        style: StyleId,
    },
    /// An `env()` text that names one of the kernel's variables wrongly
    /// (LLP 1078 D10): refused by name, never silently zero.
    BadEnv {
        style: StyleId,
        refusal: crate::css::EnvRefusal,
    },
    /// A `min()`, `max()` or `clamp()` length the kernel does not hold
    /// (LLP 1001 §2); `reason` names what.
    BadComparison {
        style: StyleId,
        reason: &'static str,
    },
    /// A `transition` text was not CSS shorthand the evaluator accepts.
    BadTransition {
        style: StyleId,
    },
    BadShapeOutside {
        style: StyleId,
    },
    BadClipPath {
        style: StyleId,
    },
    /// Not CSS `aspect-ratio`: `auto`, a ratio, or both.
    BadAspectRatio {
        style: StyleId,
    },
    /// Not `none` or one gradient this kernel draws (LLP 1066).
    BadBackgroundImage {
        style: StyleId,
    },
    /// Not `none` or one text shadow (LLP 1077 D3).
    BadTextShadow {
        style: StyleId,
    },
    /// Not `normal` or up to eight `"tag" <number>` axes (LLP 1019 D9).
    BadFontVariations {
        style: StyleId,
    },
    /// Not `normal` or up to sixteen `"tag" [<integer> | on | off]` features.
    BadFontFeatures {
        style: StyleId,
    },
    /// Not `none` or one gradient mask (LLP 1077 D2).
    BadMaskImage {
        style: StyleId,
    },
    /// Not one to four corner shapes (LLP 1077 D1).
    BadCornerShape {
        style: StyleId,
    },
    /// Not `none` or a `<dashed-ident>` with an optional axis.
    BadDragTimeline {
        style: StyleId,
    },
    /// Not `auto` or a `<dashed-ident>`.
    BadAnimationTimeline {
        style: StyleId,
    },
    /// Not `normal` or two distinct lengths.
    BadAnimationRange {
        style: StyleId,
    },
    /// Not `none`, `all` or a list of `<dashed-ident>`s.
    BadTimelineScope {
        style: StyleId,
    },
    /// Not `none` or one `<dashed-ident>`.
    BadTimelineName {
        style: StyleId,
    },
    /// Not one or two of `auto` and a length or percentage.
    BadViewTimelineInset {
        style: StyleId,
    },
    /// Not none or a list of flip-block/flip-inline/flip-start combinations.
    BadPositionTryFallbacks {
        style: StyleId,
    },
    /// Not a CSS `rotate` (LLP 1077 D8).
    BadRotateAxis {
        style: StyleId,
    },
    /// Not `none` or one to three colours (LLP 1077 D10).
    BadSymbolPalette {
        style: StyleId,
    },
    /// Not `-webkit-text-stroke` (LLP 1077 D7); `reason` names what.
    BadTextStroke {
        style: StyleId,
        reason: &'static str,
    },
    /// Not `none` or a list of CSS `box-shadow`s exact2 draws (LLP 1077 D4);
    /// the compiler names the reason (`BoxShadows::check`).
    BadBoxShadow {
        style: StyleId,
    },
    /// Not CSS `backdrop-filter` as exact2 builds it; `reason` names what.
    BadBackdropFilter {
        style: StyleId,
        reason: &'static str,
    },
    /// Not SVG paint: `none`, `currentcolor`, or a colour.
    BadPaint {
        style: StyleId,
    },
    /// Not SVG `stroke-dasharray`: `none` or non-negative numbers.
    BadDashArray {
        style: StyleId,
    },
    /// Not a CSS or SVG transform list.
    BadTransform {
        style: StyleId,
    },
    /// Not CSS `transform-origin`.
    BadTransformOrigin {
        style: StyleId,
    },
    /// Not SVG `paint-order`.
    BadPaintOrder {
        style: StyleId,
    },
    /// Not `none` or `url(#id)`.
    BadMarker {
        style: StyleId,
    },
    /// Not `none`, `url(#id)` or filter functions.
    BadFilter {
        style: StyleId,
    },
    /// Not CSS `animation` shorthand.
    BadAnimation {
        style: StyleId,
    },
}

impl fmt::Display for StyleValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for StyleValueError {}
impl std::error::Error for DecodeError {}

impl From<StyleDomainError> for DecodeError {
    fn from(error: StyleDomainError) -> Self {
        match error {
            StyleDomainError::InvalidLineHeight => DecodeError::InvalidLineHeight,
            StyleDomainError::NonFinite(style) => DecodeError::NonFinite(style),
            StyleDomainError::AutoNotAdmitted(style) => DecodeError::AutoNotAdmitted { style },
            StyleDomainError::PercentNotAdmitted(style) => {
                DecodeError::PercentNotAdmitted { style }
            }
            StyleDomainError::TooManyTracks { count, .. } => DecodeError::TooManyTracks(count),
            StyleDomainError::InvalidGridTrack(_) => DecodeError::InvalidGridTrack,
            StyleDomainError::InvalidGridSpan(_) => DecodeError::InvalidGridSpan,
            StyleDomainError::InvalidTransition(error) => DecodeError::InvalidTransition(error),
            StyleDomainError::InvalidAnimation(error) => DecodeError::InvalidAnimation(error),
        }
    }
}
